//! The online copy of each business's Tally company.
//!
//! The server never talks to Tally. The Tally connector on the Tally PC reads Tally and uploads
//! here (see `api::connector`); this module decides what the connector should do next and
//! applies what it sends. Nothing here writes to Tally.
//!
//! - First sync: every master, then vouchers a month at a time.
//! - Quick sync (every few minutes): only masters and vouchers whose alter ID rose since the
//!   last sync. If Tally's company-level alter IDs did not move, nothing is fetched at all.
//! - Full check (nightly): everything again, and anything Tally no longer has is marked
//!   "deleted in Tally" (quick syncs cannot see deletions).
//!
//! If Tally's alter IDs go backwards (the company was restored from an older backup or
//! rewritten), the connector treats the next sync as a first sync, with the deletion check.

pub mod mirror;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Value, json};
use vk_store::ids::new_id;
use vk_tally::wire::{ChosenCompany, Finish, Orders, Present, Rows, StartRun};

use crate::error::{ApiError, ApiResult};
use crate::state::Inner;

/// A run with no upload for this long is treated as abandoned (the PC was switched off).
pub const RUN_ABANDONED_MS: i64 = 10 * 60_000;
/// How long the connector's wait call may hang before it asks again.
pub const WAIT: Duration = Duration::from_secs(25);

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub workspace_id: String,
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
    pub sync_requested_at: Option<i64>,
    pub sync_full_requested: bool,
    /// New financial year: the company this business moved from by itself, and when.
    pub year_switched_from: Option<String>,
    pub year_switched_at: Option<i64>,
}

pub fn load_link(c: &Connection, ws: &str) -> rusqlite::Result<Option<Link>> {
    c.query_row(
        "SELECT workspace_id, company_name, company_guid, product, books_from, enabled, interval_s,
                stale_after_s, full_check_hour, master_alter_id, voucher_alter_id, last_attempt_at, last_success_at,
                last_full_at, last_error, last_error_code, sync_requested_at, sync_full_requested,
                year_switched_from, year_switched_at
         FROM tally_link WHERE workspace_id = ?1",
        [ws],
        |r| {
            Ok(Link {
                workspace_id: r.get(0)?,
                company_name: r.get(1)?,
                company_guid: r.get(2)?,
                product: r.get(3)?,
                books_from: r.get(4)?,
                enabled: r.get(5)?,
                interval_s: r.get(6)?,
                stale_after_s: r.get(7)?,
                full_check_hour: r.get(8)?,
                master_alter_id: r.get(9)?,
                voucher_alter_id: r.get(10)?,
                last_attempt_at: r.get(11)?,
                last_success_at: r.get(12)?,
                last_full_at: r.get(13)?,
                last_error: r.get(14)?,
                last_error_code: r.get(15)?,
                sync_requested_at: r.get(16)?,
                sync_full_requested: r.get(17)?,
                year_switched_from: r.get(18)?,
                year_switched_at: r.get(19)?,
            })
        },
    )
    .optional()
}

/// How fresh the online copy is, as every Tally screen shows it.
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

/// The hour of day in India (the nightly check runs at the business's chosen hour, IST).
pub fn india_hour(now_ms: i64) -> i64 {
    let ist_ms = now_ms + (5 * 3600 + 30 * 60) * 1000;
    (ist_ms / 3_600_000).rem_euclid(24)
}

/// The running sync of a business, if one is still alive.
pub fn running_run(c: &Connection, ws: &str, now: i64) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT id FROM tally_sync_run WHERE workspace_id = ?1 AND status = 'running'
           AND COALESCE(last_upload_at, started_at) > ?2 ORDER BY started_at DESC LIMIT 1",
        params![ws, now - RUN_ABANDONED_MS],
        |r| r.get(0),
    )
    .optional()
}

/// What the connector should do now for its business.
pub fn orders(c: &Connection, ws: &str, now: i64, pushes_waiting: bool) -> ApiResult<Orders> {
    let link = load_link(c, ws)?;
    let mut o = Orders {
        poll_s: 60,
        pushes_waiting,
        ..Default::default()
    };
    let Some(l) = link else { return Ok(o) };
    let Some(name) = l.company_name.clone() else {
        return Ok(o);
    };
    o.company = Some(ChosenCompany {
        name,
        guid: l.company_guid.clone(),
    });
    o.master_alter_id = l.master_alter_id;
    o.voucher_alter_id = l.voucher_alter_id;
    o.never_synced = l.last_success_at.is_none();
    if running_run(c, ws, now)?.is_some() {
        return Ok(o);
    }
    let requested = l.sync_requested_at.is_some();
    let quick = l.enabled
        && l.last_attempt_at
            .is_none_or(|t| now - t >= l.interval_s * 1000);
    let nightly = l.enabled
        && india_hour(now) == l.full_check_hour
        && l.last_full_at.is_none_or(|t| now - t > 20 * 3600 * 1000);
    o.sync_due = requested || quick || nightly || (l.enabled && o.never_synced);
    o.full_due = (requested && l.sync_full_requested) || nightly || o.never_synced;
    o.poll_s = l.interval_s.clamp(60, 900) as u64;
    Ok(o)
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("choose the Tally company for this business in Vahikosha first")]
    NoCompany,
    #[error(
        "the company open in Tally is a different company from the one linked to this business (same name, different identity)"
    )]
    CompanyChanged,
    #[error("the company \"{0}\" is not the one chosen for this business")]
    WrongCompany(String),
    #[error("a Tally sync for this business is already running")]
    AlreadyRunning,
    #[error("this sync is no longer running; start a new one")]
    NotRunning,
}

impl From<RunError> for ApiError {
    fn from(e: RunError) -> Self {
        let code = match e {
            RunError::NoCompany => "tally_not_configured",
            RunError::CompanyChanged => "tally_company_changed",
            RunError::WrongCompany(_) => "tally_wrong_company",
            RunError::AlreadyRunning => "tally_sync_running",
            RunError::NotRunning => "tally_run_not_running",
        };
        ApiError::Denied(code, e.to_string())
    }
}

/// Start a sync run for the connector. Checks the company is the one chosen for the business.
pub fn start_run(
    tx: &Transaction<'_>,
    ws: &str,
    connector_id: &str,
    req: &StartRun,
    now: i64,
) -> ApiResult<String> {
    let link = load_link(tx, ws)?;
    let Some(l) = link.filter(|l| l.company_name.is_some()) else {
        return Err(RunError::NoCompany.into());
    };
    match l.company_guid.as_deref().filter(|g| !g.is_empty()) {
        Some(g) if g != req.company.guid => {
            if l.company_name.as_deref() == Some(req.company.name.as_str()) {
                return Err(RunError::CompanyChanged.into());
            }
            return Err(RunError::WrongCompany(req.company.name.clone()).into());
        }
        Some(_) => {}
        None if l.company_name.as_deref() != Some(req.company.name.as_str()) => {
            return Err(RunError::WrongCompany(req.company.name.clone()).into());
        }
        None => {}
    }
    if running_run(tx, ws, now)?.is_some() {
        return Err(RunError::AlreadyRunning.into());
    }
    // Runs left behind by a PC that went off are closed as failed.
    tx.execute(
        "UPDATE tally_sync_run SET status = 'failed', finished_at = ?2, error_code = 'interrupted',
            error = 'the Tally PC stopped sending before the sync finished'
         WHERE workspace_id = ?1 AND status = 'running'",
        params![ws, now],
    )?;
    let manual = l.sync_requested_at.is_some();
    let by: Option<String> = if manual {
        tx.query_row(
            "SELECT sync_requested_by FROM tally_link WHERE workspace_id = ?1",
            [ws],
            |r| r.get(0),
        )?
    } else {
        None
    };
    let mut counts = serde_json::Map::new();
    if req.restarted {
        counts.insert(
            "restarted".into(),
            json!("Tally's change counters went back, so everything was read again"),
        );
    }
    let id = new_id();
    tx.execute(
        "INSERT INTO tally_sync_run (id, workspace_id, connector_id, kind, trigger, started_by, started_at, last_upload_at, status, counts)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 'running', ?8)",
        params![
            id,
            ws,
            connector_id,
            req.kind.code(),
            if manual { "manual" } else { "schedule" },
            by,
            now,
            Value::Object(counts).to_string()
        ],
    )?;
    tx.execute(
        "UPDATE tally_link SET last_attempt_at = ?2, sync_requested_at = NULL, sync_full_requested = 0,
            sync_requested_by = NULL, product = ?3, company_guid = COALESCE(company_guid, ?4),
            books_from = COALESCE(?5, books_from), updated_at = ?2
         WHERE workspace_id = ?1",
        params![
            ws,
            now,
            req.product,
            req.company.guid,
            req.company.books_from
        ],
    )?;
    Ok(id)
}

struct Run {
    kind: String,
    counts: serde_json::Map<String, Value>,
}

fn running(tx: &Transaction<'_>, ws: &str, run_id: &str) -> ApiResult<Run> {
    let row: Option<(String, String, String)> = tx
        .query_row(
            "SELECT kind, status, counts FROM tally_sync_run WHERE id = ?1 AND workspace_id = ?2",
            params![run_id, ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        Some((kind, status, counts)) if status == "running" => Ok(Run {
            kind,
            counts: serde_json::from_str::<Value>(&counts)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default(),
        }),
        _ => Err(RunError::NotRunning.into()),
    }
}

fn save_counts(
    tx: &Transaction<'_>,
    run_id: &str,
    counts: serde_json::Map<String, Value>,
    now: i64,
) -> ApiResult<()> {
    tx.execute(
        "UPDATE tally_sync_run SET counts = ?2, last_upload_at = ?3 WHERE id = ?1",
        params![run_id, Value::Object(counts).to_string(), now],
    )?;
    Ok(())
}

fn add(counts: &mut serde_json::Map<String, Value>, key: &str, n: usize) {
    let old = counts.get(key).and_then(Value::as_i64).unwrap_or(0);
    counts.insert(key.into(), json!(old + n as i64));
}

/// Apply one upload of masters or vouchers to the online copy.
pub fn apply_rows(
    tx: &Transaction<'_>,
    ws: &str,
    run_id: &str,
    rows: &Rows,
    now: i64,
) -> ApiResult<usize> {
    let mut run = running(tx, ws, run_id)?;
    let n = match rows {
        Rows::Groups(v) => mirror::upsert_groups(tx, ws, v, now)?,
        Rows::Ledgers(v) => mirror::upsert_ledgers(tx, ws, v, now)?,
        Rows::Units(v) => mirror::upsert_units(tx, ws, v, now)?,
        Rows::StockItems(v) => mirror::upsert_stock_items(tx, ws, v, now)?,
        Rows::Plain(kind, v) => mirror::upsert_plain(tx, ws, *kind, v, now)?,
        Rows::Vouchers(v) => mirror::upsert_vouchers(tx, ws, v, now)?,
        Rows::GodownStock(v) => mirror::upsert_godown_stock(tx, ws, run_id, v, now)?,
    };
    add(&mut run.counts, rows.count_key(), n);
    save_counts(tx, run_id, run.counts, now)?;
    Ok(n)
}

/// The deletion check: mark what Tally no longer has. Only a full run may do this.
pub fn apply_present(
    tx: &Transaction<'_>,
    ws: &str,
    run_id: &str,
    p: Present,
    now: i64,
) -> ApiResult<usize> {
    let mut run = running(tx, ws, run_id)?;
    // Godown stock is read whenever anything changed, in quick runs too.
    if let Present::GodownStock { error } = &p {
        mirror::finish_godown_stock(tx, ws, run_id, error.as_deref(), now)?;
        add(&mut run.counts, "godown_reads", 1);
        save_counts(tx, run_id, run.counts, now)?;
        return Ok(0);
    }
    if run.kind == "quick" {
        return Err(ApiError::BadRequest(
            "the deletion check belongs to a full sync".into(),
        ));
    }
    let n = match p {
        Present::Masters { kind, guids } => {
            let set: HashSet<String> = guids.into_iter().collect();
            mirror::mark_missing_masters(tx, ws, kind, &set)?
        }
        Present::Vouchers { from, to, guids } => {
            if from.len() != 10 || to.len() != 10 || from > to {
                return Err(ApiError::BadRequest("dates must be YYYY-MM-DD".into()));
            }
            let set: HashSet<String> = guids.into_iter().collect();
            mirror::mark_missing_vouchers(tx, ws, &from, &to, &set)?
        }
        Present::GodownStock { .. } => 0,
    };
    add(&mut run.counts, "marked_deleted", n);
    save_counts(tx, run_id, run.counts, now)?;
    Ok(n)
}

/// Close a run: on success the copy moves to Tally's new counters and the derived tables are
/// rebuilt; on failure the error is shown on the Tally screen.
pub fn finish_run(
    tx: &Transaction<'_>,
    ws: &str,
    run_id: &str,
    f: &Finish,
    now: i64,
) -> ApiResult<()> {
    let run = running(tx, ws, run_id)?;
    match f {
        Finish::Ok {
            master_alter_id,
            voucher_alter_id,
        } => {
            let was_full = run.kind != "quick";
            tx.execute(
                "UPDATE tally_sync_run SET status = 'ok', finished_at = ?2 WHERE id = ?1",
                params![run_id, now],
            )?;
            tx.execute(
                "UPDATE tally_link SET master_alter_id = ?2, voucher_alter_id = ?3, last_success_at = ?4,
                    last_full_at = CASE WHEN ?5 THEN ?4 ELSE last_full_at END, last_error = NULL, last_error_code = NULL,
                    updated_at = ?4
                 WHERE workspace_id = ?1",
                params![ws, master_alter_id, voucher_alter_id, now, was_full],
            )?;
            // Pending bills change only when vouchers or ledgers did.
            let changed = ["vouchers", "ledgers", "marked_deleted"]
                .iter()
                .any(|k| run.counts.get(*k).and_then(Value::as_i64).unwrap_or(0) > 0);
            if changed || was_full {
                crate::api::tally::rebuild_outstanding(tx, ws)?;
            }
            // Parties follow the ledgers: new debtors and creditors get a party, names follow Tally.
            if run.counts.get("ledgers").and_then(Value::as_i64).unwrap_or(0) > 0 || was_full {
                crate::api::parties::refresh_from_tally(tx, ws, now)?;
            }
            // Products follow the stock items: new items get a product, names follow Tally.
            if run.counts.get("stock_items").and_then(Value::as_i64).unwrap_or(0) > 0 || was_full {
                crate::api::products::refresh_from_tally(tx, ws, now)?;
            }
            // Keep the query planner's statistics current as the copy grows.
            let _ = tx.execute_batch("PRAGMA optimize;");
        }
        Finish::Failed { code, error } => {
            let code: String = code.chars().take(64).collect();
            let error: String = error.chars().take(500).collect();
            tx.execute(
                "UPDATE tally_sync_run SET status = 'failed', finished_at = ?2, error_code = ?3, error = ?4 WHERE id = ?1",
                params![run_id, now, code, error],
            )?;
            tx.execute(
                "UPDATE tally_link SET last_error = ?2, last_error_code = ?3, updated_at = ?4 WHERE workspace_id = ?1",
                params![ws, error, code, now],
            )?;
        }
    }
    Ok(())
}

/// Wake the connector of a business now (someone pressed "Sync now", or changed settings).
pub fn wake(s: &Inner, ws: &str) {
    if let Ok(map) = s.tally_wake.lock()
        && let Some(n) = map.get(ws)
    {
        n.notify_waiters();
    }
}

/// The notifier the connector of a business waits on.
pub fn waiter(s: &Inner, ws: &str) -> Arc<tokio::sync::Notify> {
    let mut map = s.tally_wake.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(ws.to_string()).or_default().clone()
}

pub fn ensure_configured(link: Option<&Link>) -> ApiResult<&Link> {
    link.filter(|l| l.company_name.is_some())
        .ok_or_else(|| ApiError::BadRequest(RunError::NoCompany.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn india_hour_is_utc_plus_five_thirty() {
        // 2026-12-01 20:30 UTC = 02:00 IST on 2 Dec.
        let t = 1_796_157_000_000i64;
        assert_eq!(india_hour(t), 2);
        assert_eq!(india_hour(t - 3_600_000), 1);
    }

    #[test]
    fn freshness_labels() {
        let mut l = Link {
            workspace_id: "w".into(),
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
            sync_requested_at: None,
            sync_full_requested: false,
            year_switched_from: None,
            year_switched_at: None,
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
