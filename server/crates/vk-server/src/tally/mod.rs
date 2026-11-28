//! The Tally connector inside the office server: keeps each business's local copy of its
//! Tally company up to date. Read only: nothing here writes to Tally.
//!
//! - First sync: every master, then vouchers a month at a time.
//! - Quick sync (every few minutes): only masters and vouchers whose alter ID rose since the
//!   last sync. If Tally's company-level alter IDs did not move, nothing is fetched at all.
//! - Full check (nightly): everything again, and anything Tally no longer has is marked
//!   "deleted in Tally" (quick syncs cannot see deletions).
//!
//! If Tally's alter IDs go backwards (the company was restored from an older backup or
//! rewritten), the next sync is treated as a first sync, followed by the deletion check.

pub mod mirror;

use std::collections::HashSet;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;
use vk_tally::request::MasterKind;
use vk_tally::{Company, Product, TallyClient, TallyError, parse};

use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Inner};

/// How long one Tally request may take. First syncs of big companies send month-sized pieces.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub workspace_id: String,
    pub host: String,
    pub port: u16,
    pub company_name: Option<String>,
    pub company_guid: Option<String>,
    pub product: Option<String>,
    pub books_from: Option<String>,
    pub enabled: bool,
    pub interval_s: i64,
    pub stale_after_s: i64,
    pub full_check_hour: i64,
    pub master_alter_id: i64,
    pub voucher_alter_id: i64,
    pub last_attempt_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_full_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
}

pub fn load_link(c: &Connection, ws: &str) -> rusqlite::Result<Option<Link>> {
    c.query_row(
        "SELECT workspace_id, host, port, company_name, company_guid, product, books_from, enabled, interval_s,
                stale_after_s, full_check_hour, master_alter_id, voucher_alter_id, last_attempt_at, last_success_at,
                last_full_at, last_error, last_error_code
         FROM tally_link WHERE workspace_id = ?1",
        [ws],
        |r| {
            Ok(Link {
                workspace_id: r.get(0)?,
                host: r.get(1)?,
                port: r.get::<_, i64>(2)? as u16,
                company_name: r.get(3)?,
                company_guid: r.get(4)?,
                product: r.get(5)?,
                books_from: r.get(6)?,
                enabled: r.get(7)?,
                interval_s: r.get(8)?,
                stale_after_s: r.get(9)?,
                full_check_hour: r.get(10)?,
                master_alter_id: r.get(11)?,
                voucher_alter_id: r.get(12)?,
                last_attempt_at: r.get(13)?,
                last_success_at: r.get(14)?,
                last_full_at: r.get(15)?,
                last_error: r.get(16)?,
                last_error_code: r.get(17)?,
            })
        },
    )
    .optional()
}

/// How fresh the local copy is, as every Tally screen shows it.
#[derive(Debug, Clone, Serialize)]
pub struct Freshness {
    /// "live", "cached", "stale" or "never".
    pub state: &'static str,
    pub last_success_at: Option<i64>,
    pub stale_after_s: i64,
    pub interval_s: i64,
}

pub fn freshness(link: Option<&Link>, now: i64) -> Freshness {
    let Some(l) = link else {
        return Freshness {
            state: "never",
            last_success_at: None,
            stale_after_s: 86400,
            interval_s: 300,
        };
    };
    let state = match l.last_success_at {
        None => "never",
        Some(t) if now - t <= 2 * l.interval_s * 1000 + 30_000 => "live",
        Some(t) if now - t <= l.stale_after_s * 1000 => "cached",
        Some(_) => "stale",
    };
    Freshness {
        state,
        last_success_at: l.last_success_at,
        stale_after_s: l.stale_after_s,
        interval_s: l.interval_s,
    }
}

/// Today's date and hour on the office PC's clock (India Standard Time when unknown).
pub fn local_now() -> (String, u8) {
    let offset = time::UtcOffset::current_local_offset()
        .unwrap_or_else(|_| time::UtcOffset::from_hms(5, 30, 0).expect("offset"));
    let t = time::OffsetDateTime::now_utc().to_offset(offset);
    (
        format!("{:04}-{:02}-{:02}", t.year(), u8::from(t.month()), t.day()),
        t.hour(),
    )
}

fn add_days(iso: &str, days: i64) -> String {
    let fmt = time::macros::format_description!("[year]-[month]-[day]");
    let d = time::Date::parse(iso, &fmt).unwrap_or(time::Date::MIN);
    (d + time::Duration::days(days))
        .format(&fmt)
        .unwrap_or_else(|_| iso.to_string())
}

/// Month-sized pieces of `from..=to`, for first syncs of large companies.
pub fn month_ranges(from: &str, to: &str) -> Vec<(String, String)> {
    let fmt = time::macros::format_description!("[year]-[month]-[day]");
    let (Ok(mut a), Ok(end)) = (time::Date::parse(from, &fmt), time::Date::parse(to, &fmt)) else {
        return vec![(from.to_string(), to.to_string())];
    };
    let mut out = Vec::new();
    while a <= end {
        let next = time::Date::from_calendar_date(
            if a.month() == time::Month::December {
                a.year() + 1
            } else {
                a.year()
            },
            a.month().next(),
            1,
        )
        .expect("date");
        let b = (next - time::Duration::days(1)).min(end);
        out.push((a.format(&fmt).expect("fmt"), b.format(&fmt).expect("fmt")));
        a = next;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Schedule,
    Manual,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("a Tally sync for this business is already running")]
    AlreadyRunning,
    #[error("Tally is not set up for this business yet")]
    NotConfigured,
    #[error(
        "the company open in Tally is a different company from the one linked to this business (same name, different identity)"
    )]
    CompanyChanged,
    #[error(transparent)]
    Tally(#[from] TallyError),
    #[error("{0}")]
    Internal(String),
}

impl SyncError {
    pub fn code(&self) -> &'static str {
        match self {
            SyncError::AlreadyRunning => "tally_sync_running",
            SyncError::NotConfigured => "tally_not_configured",
            SyncError::CompanyChanged => "tally_company_changed",
            SyncError::Tally(e) => e.code(),
            SyncError::Internal(_) => "internal",
        }
    }
}

impl From<ApiError> for SyncError {
    fn from(e: ApiError) -> Self {
        SyncError::Internal(format!("{e:?}"))
    }
}
impl From<rusqlite::Error> for SyncError {
    fn from(e: rusqlite::Error) -> Self {
        SyncError::Internal(e.to_string())
    }
}
impl From<vk_store::Error> for SyncError {
    fn from(e: vk_store::Error) -> Self {
        SyncError::Internal(e.to_string())
    }
}

/// Releases the per-business "sync running" flag however the sync ends.
struct RunGuard {
    state: AppState,
    ws: String,
}
impl Drop for RunGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.state.0.tally_running.lock() {
            set.remove(&self.ws);
        }
    }
}

pub fn is_running(s: &Inner, ws: &str) -> bool {
    s.tally_running
        .lock()
        .map(|g| g.contains(ws))
        .unwrap_or(false)
}

/// Claim the sync slot for a business and record a run. Returns the run ID; the sync itself
/// runs in `run_claimed` so the caller can answer the request straight away.
pub async fn start(
    state: &AppState,
    ws: &str,
    trigger: Trigger,
    by: Option<String>,
    full: bool,
) -> Result<String, SyncError> {
    {
        let mut set = state
            .0
            .tally_running
            .lock()
            .map_err(|_| SyncError::Internal("lock".into()))?;
        if !set.insert(ws.to_string()) {
            return Err(SyncError::AlreadyRunning);
        }
    }
    let guard = RunGuard {
        state: state.clone(),
        ws: ws.to_string(),
    };
    let ws_ = ws.to_string();
    let link = state
        .db(move |s| Ok(s.store.read(|c| load_link(c, &ws_))?))
        .await?;
    let Some(link) = link.filter(|l| l.company_name.is_some()) else {
        return Err(SyncError::NotConfigured);
    };
    let kind = if link.last_success_at.is_none() {
        "first"
    } else if full {
        "full"
    } else {
        "quick"
    };
    let run_id = new_id();
    let (rid, ws_, k, by_) = (run_id.clone(), ws.to_string(), kind.to_string(), by.clone());
    let trig = if trigger == Trigger::Manual {
        "manual"
    } else {
        "schedule"
    };
    state
        .db(move |s| {
            s.store.write(|tx| {
                tx.execute(
                    "INSERT INTO tally_sync_run (id, workspace_id, kind, trigger, started_by, started_at, status) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'running')",
                    params![rid, ws_, k, trig, by_, now_ms()],
                )?;
                tx.execute("UPDATE tally_link SET last_attempt_at = ?2 WHERE workspace_id = ?1", params![ws_, now_ms()])?;
                Ok::<_, ApiError>(())
            })
        })
        .await?;
    let st = state.clone();
    let rid = run_id.clone();
    tokio::spawn(async move {
        let _guard = guard;
        run_claimed(&st, link, &rid, full).await;
    });
    Ok(run_id)
}

/// Run a sync to the end, recording success or failure on the run and the link.
pub async fn run_claimed(state: &AppState, link: Link, run_id: &str, full: bool) {
    let ws = link.workspace_id.clone();
    let result = sync(state, &link, run_id, full).await;
    let (rid, ws_) = (run_id.to_string(), ws.clone());
    let res = state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                match &result {
                    Ok(out) => {
                        tx.execute(
                            "UPDATE tally_sync_run SET status = 'ok', finished_at = ?2, kind = ?3, counts = ?4 WHERE id = ?1",
                            params![rid, now, out.kind, out.counts.to_string()],
                        )?;
                        tx.execute(
                            "UPDATE tally_link SET master_alter_id = ?2, voucher_alter_id = ?3, last_success_at = ?4,
                                last_full_at = CASE WHEN ?5 THEN ?4 ELSE last_full_at END, last_error = NULL, last_error_code = NULL,
                                product = ?6, books_from = COALESCE(?7, books_from), company_guid = ?8, updated_at = ?4
                             WHERE workspace_id = ?1",
                            params![ws_, out.master_alter_id, out.voucher_alter_id, now, out.was_full, out.product, out.books_from, out.company_guid],
                        )?;
                        // Phones see parties and stock items from this sync on their next pull.
                        crate::sync::publish_tally(tx, &ws_, now)?;
                        // Pending bills change only when vouchers or ledgers did.
                        let changed = ["vouchers", "ledgers", "marked_deleted"]
                            .iter()
                            .any(|k| out.counts[*k].as_i64().unwrap_or(0) > 0);
                        if changed || out.kind == "first" || out.was_full {
                            crate::api::tally::rebuild_outstanding(tx, &ws_)?;
                        }
                        // Keep the query planner's statistics current as the copy grows.
                        let _ = tx.execute_batch("PRAGMA optimize;");
                    }
                    Err(e) => {
                        tx.execute(
                            "UPDATE tally_sync_run SET status = 'failed', finished_at = ?2, error_code = ?3, error = ?4 WHERE id = ?1",
                            params![rid, now, e.code(), e.to_string()],
                        )?;
                        tx.execute(
                            "UPDATE tally_link SET last_error = ?2, last_error_code = ?3, updated_at = ?4 WHERE workspace_id = ?1",
                            params![ws_, e.to_string(), e.code(), now],
                        )?;
                    }
                }
                Ok::<_, ApiError>(())
            })
        })
        .await;
    if let Err(e) = res {
        tracing::error!(error = ?e, "could not record the Tally sync result");
    }
}

struct Outcome {
    kind: &'static str,
    was_full: bool,
    counts: Value,
    master_alter_id: i64,
    voucher_alter_id: i64,
    product: String,
    books_from: Option<String>,
    company_guid: String,
}

async fn write<F>(state: &AppState, f: F) -> Result<usize, SyncError>
where
    F: FnOnce(&rusqlite::Transaction<'_>, i64) -> rusqlite::Result<usize> + Send + 'static,
{
    Ok(state
        .db(move |s| s.store.write(|tx| f(tx, now_ms()).map_err(ApiError::from)))
        .await?)
}

async fn sync(
    state: &AppState,
    link: &Link,
    run_id: &str,
    full: bool,
) -> Result<Outcome, SyncError> {
    let ws = link.workspace_id.clone();
    let client = TallyClient::new(&link.host, link.port, REQUEST_TIMEOUT)?;
    let product = client.ping().await?;
    let name = link.company_name.clone().unwrap_or_default();
    let open = client.companies().await?;
    let guid = link.company_guid.as_deref().filter(|g| !g.is_empty());
    let company: Company = match guid {
        Some(g) => match open.iter().find(|c| c.guid == g) {
            Some(c) => c.clone(),
            // Same name, different identity: another company, never mixed into this copy.
            None if open.iter().any(|c| c.name == name) => return Err(SyncError::CompanyChanged),
            None => return Err(TallyError::CompanyNotLoaded(name).into()),
        },
        None => open
            .into_iter()
            .find(|c| c.name == name)
            .ok_or(TallyError::CompanyNotLoaded(name.clone()))?,
    };
    let went_back = company.alter_master_id < link.master_alter_id
        || company.alter_voucher_id < link.voucher_alter_id;
    let first = link.last_success_at.is_none() || went_back;
    let full = full || first;
    let kind = if first {
        "first"
    } else if full {
        "full"
    } else {
        "quick"
    };
    let mut counts = serde_json::Map::new();
    if went_back {
        counts.insert(
            "restarted".into(),
            json!("Tally's change counters went back, so everything was read again"),
        );
    }

    // Masters.
    let masters_changed = full || company.alter_master_id > link.master_alter_id;
    if masters_changed {
        let after = if full {
            None
        } else {
            Some(link.master_alter_id)
        };
        for kind in MasterKind::ALL {
            let root = client
                .masters_raw(kind, product, &company.name, after)
                .await?;
            let ws2 = ws.clone();
            let n = match kind {
                MasterKind::Group => {
                    let list = parse::groups(&root);
                    write(state, move |tx, now| {
                        mirror::upsert_groups(tx, &ws2, &list, now)
                    })
                    .await?
                }
                MasterKind::Ledger => {
                    let list = parse::ledgers(&root);
                    write(state, move |tx, now| {
                        mirror::upsert_ledgers(tx, &ws2, &list, now)
                    })
                    .await?
                }
                MasterKind::Unit => {
                    let list = parse::units(&root);
                    write(state, move |tx, now| {
                        mirror::upsert_units(tx, &ws2, &list, now)
                    })
                    .await?
                }
                MasterKind::StockItem => {
                    let list = parse::stock_items(&root);
                    write(state, move |tx, now| {
                        mirror::upsert_stock_items(tx, &ws2, &list, now)
                    })
                    .await?
                }
                MasterKind::StockGroup | MasterKind::Godown | MasterKind::VoucherType => {
                    let list = parse::heads(&root, &kind.tally_type().to_ascii_uppercase());
                    write(state, move |tx, now| {
                        mirror::upsert_plain(tx, &ws2, kind, &list, now)
                    })
                    .await?
                }
            };
            counts.insert(kind.key().into(), json!(n));
        }
    }

    // Vouchers.
    let (today, _) = local_now();
    let from = company
        .books_from
        .clone()
        .or(company.starting_from.clone())
        .or(link.books_from.clone())
        .unwrap_or_else(|| "2000-04-01".into());
    let last = company
        .last_voucher_date
        .clone()
        .unwrap_or_else(|| today.clone())
        .max(today.clone());
    let to = add_days(&last, 400);
    let mut vouchers = 0usize;
    if full {
        for (a, b) in month_ranges(&from, &to) {
            let list = client.vouchers(&company.name, &a, &b, None).await?;
            let ws2 = ws.clone();
            vouchers += write(state, move |tx, now| {
                mirror::upsert_vouchers(tx, &ws2, &list, now)
            })
            .await?;
            progress(state, run_id, &counts, vouchers).await;
        }
    } else if company.alter_voucher_id > link.voucher_alter_id {
        let list = client
            .vouchers(&company.name, &from, &to, Some(link.voucher_alter_id))
            .await?;
        let ws2 = ws.clone();
        vouchers = write(state, move |tx, now| {
            mirror::upsert_vouchers(tx, &ws2, &list, now)
        })
        .await?;
    }
    counts.insert("vouchers".into(), json!(vouchers));

    // Deletions: only a full read can see them.
    if full {
        let mut deleted = 0usize;
        for kind in MasterKind::ALL {
            let present: HashSet<String> = client
                .master_guids(kind, &company.name)
                .await?
                .into_iter()
                .collect();
            let ws2 = ws.clone();
            deleted += write(state, move |tx, _| {
                mirror::mark_missing_masters(tx, &ws2, kind, &present)
            })
            .await?;
        }
        let mut present = HashSet::new();
        for (a, b) in year_ranges(&from, &to) {
            present.extend(
                client
                    .voucher_ids(&company.name, &a, &b)
                    .await?
                    .into_iter()
                    .map(|v| v.guid),
            );
        }
        let (ws2, f2, t2) = (ws.clone(), from.clone(), to.clone());
        deleted += write(state, move |tx, _| {
            mirror::mark_missing_vouchers(tx, &ws2, &f2, &t2, &present)
        })
        .await?;
        counts.insert("marked_deleted".into(), json!(deleted));
    }

    Ok(Outcome {
        kind,
        was_full: full,
        counts: Value::Object(counts),
        master_alter_id: company.alter_master_id,
        voucher_alter_id: company.alter_voucher_id,
        product: product.code().to_string(),
        books_from: company.books_from.clone(),
        company_guid: company.guid.clone(),
    })
}

/// Financial-year-sized pieces for the light "which vouchers exist" check.
fn year_ranges(from: &str, to: &str) -> Vec<(String, String)> {
    let months = month_ranges(from, to);
    months
        .chunks(12)
        .map(|c| (c[0].0.clone(), c[c.len() - 1].1.clone()))
        .collect()
}

/// Show progress on a long first sync.
async fn progress(
    state: &AppState,
    run_id: &str,
    counts: &serde_json::Map<String, Value>,
    vouchers: usize,
) {
    let mut c = counts.clone();
    c.insert("vouchers".into(), json!(vouchers));
    let (rid, text) = (run_id.to_string(), Value::Object(c).to_string());
    let _ = state
        .db(move |s| {
            s.store.write(|tx| {
                tx.execute(
                    "UPDATE tally_sync_run SET counts = ?2 WHERE id = ?1",
                    params![rid, text],
                )
                .map_err(ApiError::from)
            })
        })
        .await;
}

/// Every 30 seconds: start a quick sync for each business that is due, and the full check
/// once a night at the business's chosen hour.
pub async fn scheduler(state: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    loop {
        tick.tick().await;
        let due = state
            .db(|s| {
                Ok(s.store.read(|c| {
                    let mut st = c.prepare(
                        "SELECT workspace_id, interval_s, full_check_hour, last_attempt_at, last_full_at
                         FROM tally_link WHERE enabled = 1 AND company_name IS NOT NULL",
                    )?;
                    st.query_map([], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, Option<i64>>(4)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })?)
            })
            .await;
        let Ok(due) = due else { continue };
        let now = now_ms();
        let (_, hour) = local_now();
        for (ws, interval, full_hour, last_attempt, last_full) in due {
            let full =
                hour as i64 == full_hour && last_full.is_none_or(|t| now - t > 20 * 3600 * 1000);
            let quick = last_attempt.is_none_or(|t| now - t >= interval * 1000);
            if (quick || full) && !is_running(&state.0, &ws) {
                match start(&state, &ws, Trigger::Schedule, None, full).await {
                    Ok(_) | Err(SyncError::AlreadyRunning) | Err(SyncError::NotConfigured) => {}
                    Err(e) => {
                        tracing::warn!(error = %e, workspace = %ws, "could not start a Tally sync")
                    }
                }
            }
        }
    }
}

/// Test a Tally address: which product answers, and which companies are open.
pub async fn probe(host: &str, port: u16) -> Result<(Product, Vec<Company>), TallyError> {
    let c = TallyClient::new(host, port, Duration::from_secs(30))?;
    let p = c.ping().await?;
    let list = c.companies().await?;
    Ok((p, list))
}

pub fn api_err(e: SyncError) -> ApiError {
    match e {
        SyncError::AlreadyRunning | SyncError::CompanyChanged => ApiError::Conflict(e.to_string()),
        SyncError::NotConfigured => ApiError::BadRequest(e.to_string()),
        SyncError::Tally(t) => ApiError::Denied(t.code(), t.to_string()),
        SyncError::Internal(m) => ApiError::Internal(m),
    }
}

/// For checks and screens: the result if the API code is needed without a sync.
pub fn ensure_configured(link: Option<&Link>) -> ApiResult<&Link> {
    link.filter(|l| l.company_name.is_some())
        .ok_or_else(|| ApiError::BadRequest(SyncError::NotConfigured.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_ranges_cover_the_period_exactly() {
        let r = month_ranges("2024-04-01", "2024-06-15");
        assert_eq!(
            r,
            vec![
                ("2024-04-01".into(), "2024-04-30".into()),
                ("2024-05-01".into(), "2024-05-31".into()),
                ("2024-06-01".into(), "2024-06-15".into()),
            ]
        );
        assert_eq!(month_ranges("2024-12-10", "2025-01-02").len(), 2);
        assert_eq!(year_ranges("2023-04-01", "2025-03-31").len(), 2);
        assert_eq!(add_days("2024-02-28", 2), "2024-03-01");
    }

    #[test]
    fn freshness_labels() {
        let mut l = Link {
            workspace_id: "w".into(),
            host: "h".into(),
            port: 9000,
            company_name: Some("c".into()),
            company_guid: None,
            product: None,
            books_from: None,
            enabled: true,
            interval_s: 300,
            stale_after_s: 86400,
            full_check_hour: 2,
            master_alter_id: 0,
            voucher_alter_id: 0,
            last_attempt_at: None,
            last_success_at: None,
            last_full_at: None,
            last_error: None,
            last_error_code: None,
        };
        let now = 10_000_000_000;
        assert_eq!(freshness(Some(&l), now).state, "never");
        l.last_success_at = Some(now - 60_000);
        assert_eq!(freshness(Some(&l), now).state, "live");
        l.last_success_at = Some(now - 3_600_000);
        assert_eq!(freshness(Some(&l), now).state, "cached");
        l.last_success_at = Some(now - 90_000_000);
        assert_eq!(freshness(Some(&l), now).state, "stale");
    }
}
