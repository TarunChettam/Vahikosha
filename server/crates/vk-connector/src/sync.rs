//! One sync: read Tally on this PC and upload what changed to the Vahikosha server.
//!
//! - First sync: every master, then vouchers a month at a time.
//! - Quick sync: only masters and vouchers whose alter ID rose since the server's last sync.
//!   If Tally's company-level alter IDs did not move, nothing is read at all.
//! - Full check (nightly, or when asked): everything again, plus the list of what still exists,
//!   so the server can mark what Tally deleted.
//!
//! Uploads are keyed by Tally's GUIDs, so a sync cut off half way can simply run again.

use std::time::Duration;

use serde_json::Value;
use vk_tally::request::MasterKind;
use vk_tally::wire::{Finish, MAX_ROWS, Orders, Present, Rows, RunKind, StartRun};
use vk_tally::{Company, Product, TallyClient, TallyError, parse};

use crate::server::{Server, ServerError};

/// How long one Tally request may take. First syncs of big companies send month-sized pieces.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Tally(#[from] TallyError),
    #[error(transparent)]
    Server(#[from] ServerError),
    #[error("choose the Tally company for this business in Vahikosha first")]
    NoCompany,
    #[error(
        "the company open in Tally is a different company from the one linked to this business (same name, different identity)"
    )]
    CompanyChanged,
}

impl SyncError {
    pub fn code(&self) -> String {
        match self {
            SyncError::Tally(e) => e.code().to_string(),
            SyncError::Server(e) => e.code().to_string(),
            SyncError::NoCompany => "tally_not_configured".into(),
            SyncError::CompanyChanged => "tally_company_changed".into(),
        }
    }
}

/// What a finished sync did, for the status page.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Outcome {
    pub kind: RunKind,
    pub run_id: String,
    pub masters: usize,
    pub vouchers: usize,
    pub marked_deleted: usize,
    /// Rows of stock by godown and batch sent in this run.
    pub godown_rows: usize,
}

/// Today's date on this PC ("YYYY-MM-DD"); India Standard Time if the PC's offset is unknown.
pub fn today() -> String {
    let offset = time::UtcOffset::current_local_offset()
        .unwrap_or_else(|_| time::UtcOffset::from_hms(5, 30, 0).expect("offset"));
    let t = time::OffsetDateTime::now_utc().to_offset(offset);
    format!("{:04}-{:02}-{:02}", t.year(), u8::from(t.month()), t.day())
}

pub fn add_days(iso: &str, days: i64) -> String {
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

/// Financial-year-sized pieces for the light "which vouchers exist" check.
pub fn year_ranges(from: &str, to: &str) -> Vec<(String, String)> {
    month_ranges(from, to)
        .chunks(12)
        .map(|c| (c[0].0.clone(), c[c.len() - 1].1.clone()))
        .collect()
}

/// Find the business's company among those open in Tally.
pub fn pick_company(open: &[Company], orders: &Orders) -> Result<Company, SyncError> {
    let chosen = orders.company.as_ref().ok_or(SyncError::NoCompany)?;
    match chosen.guid.as_deref().filter(|g| !g.is_empty()) {
        Some(g) => match open.iter().find(|c| c.guid == g) {
            Some(c) => Ok(c.clone()),
            // Same name, different identity: the server refuses it and shows why on the Tally
            // screen, so it is handed over rather than silently skipped.
            None => match open.iter().find(|c| c.name == chosen.name) {
                Some(c) => Ok(c.clone()),
                None => Err(TallyError::CompanyNotLoaded(chosen.name.clone()).into()),
            },
        },
        None => open
            .iter()
            .find(|c| c.name == chosen.name)
            .cloned()
            .ok_or_else(|| TallyError::CompanyNotLoaded(chosen.name.clone()).into()),
    }
}

async fn upload(server: &Server, run: &str, rows: Rows) -> Result<usize, SyncError> {
    if rows.is_empty() {
        return Ok(0);
    }
    let v: Value = server.rows(run, &rows).await?;
    Ok(v["applied"].as_u64().unwrap_or(0) as usize)
}

macro_rules! chunked {
    ($server:expr, $run:expr, $list:expr, $wrap:expr) => {{
        let mut n = 0usize;
        let list = $list;
        for part in list.chunks(MAX_ROWS) {
            n += upload($server, $run, $wrap(part.to_vec())).await?;
        }
        n
    }};
}

/// Run one sync for the business. Failures after the run started are reported to the server,
/// so they show on the Tally screen in the web app.
pub async fn run(
    tally: &TallyClient,
    server: &Server,
    orders: &Orders,
) -> Result<Outcome, SyncError> {
    let product = tally.ping().await?;
    let open = tally.companies().await?;
    let company = pick_company(&open, orders)?;
    let restarted = !orders.never_synced
        && (company.alter_master_id < orders.master_alter_id
            || company.alter_voucher_id < orders.voucher_alter_id);
    let kind = if orders.never_synced || restarted {
        RunKind::First
    } else if orders.full_due {
        RunKind::Full
    } else {
        RunKind::Quick
    };
    let started = server
        .start_run(&StartRun {
            kind,
            company: company.clone(),
            product: product.code().to_string(),
            restarted,
        })
        .await?;
    let run_id = started.run_id;
    match body(tally, server, &run_id, kind, product, &company, orders).await {
        Ok(mut out) => {
            server
                .finish(
                    &run_id,
                    &Finish::Ok {
                        master_alter_id: company.alter_master_id,
                        voucher_alter_id: company.alter_voucher_id,
                    },
                )
                .await?;
            out.run_id = run_id;
            Ok(out)
        }
        Err(e) => {
            let _ = server
                .finish(
                    &run_id,
                    &Finish::Failed {
                        code: e.code(),
                        error: e.to_string(),
                    },
                )
                .await;
            Err(e)
        }
    }
}

async fn body(
    tally: &TallyClient,
    server: &Server,
    run: &str,
    kind: RunKind,
    product: Product,
    company: &Company,
    orders: &Orders,
) -> Result<Outcome, SyncError> {
    let full = kind != RunKind::Quick;
    let name = company.name.as_str();
    let mut out = Outcome {
        kind,
        run_id: String::new(),
        masters: 0,
        vouchers: 0,
        marked_deleted: 0,
        godown_rows: 0,
    };

    // Masters, in an order where parents arrive before children.
    if full || company.alter_master_id > orders.master_alter_id {
        let after = if full {
            None
        } else {
            Some(orders.master_alter_id)
        };
        for mk in MasterKind::ALL {
            let root = tally.masters_raw(mk, product, name, after).await?;
            out.masters += match mk {
                MasterKind::Group => chunked!(server, run, parse::groups(&root), Rows::Groups),
                MasterKind::Ledger => chunked!(server, run, parse::ledgers(&root), Rows::Ledgers),
                MasterKind::Unit => chunked!(server, run, parse::units(&root), Rows::Units),
                MasterKind::StockItem => {
                    chunked!(server, run, parse::stock_items(&root), Rows::StockItems)
                }
                MasterKind::StockGroup | MasterKind::Godown | MasterKind::VoucherType => {
                    let list = parse::heads(&root, &mk.tally_type().to_ascii_uppercase());
                    chunked!(server, run, list, |v| Rows::Plain(mk, v))
                }
            };
        }
    }

    // Vouchers.
    let today = today();
    let from = company
        .books_from
        .clone()
        .or(company.starting_from.clone())
        .unwrap_or_else(|| "2000-04-01".into());
    let last = company
        .last_voucher_date
        .clone()
        .unwrap_or_else(|| today.clone())
        .max(today.clone());
    let to = add_days(&last, 400);
    if full {
        for (a, b) in month_ranges(&from, &to) {
            let list = tally.vouchers(name, &a, &b, None).await?;
            out.vouchers += chunked!(server, run, list, Rows::Vouchers);
        }
    } else if company.alter_voucher_id > orders.voucher_alter_id {
        let list = tally
            .vouchers(name, &from, &to, Some(orders.voucher_alter_id))
            .await?;
        out.vouchers += chunked!(server, run, list, Rows::Vouchers);
    }

    // Stock by godown and batch, when anything may have changed it. Tally works the figures
    // out; a company whose Tally cannot give them keeps its earlier figures and says why.
    if full
        || company.alter_master_id > orders.master_alter_id
        || company.alter_voucher_id > orders.voucher_alter_id
    {
        out.godown_rows = godown_stock(tally, server, run, name).await?;
    }

    // Deletions: only a full read can see them.
    if full {
        for mk in MasterKind::ALL {
            let guids = tally.master_guids(mk, name).await?;
            let v = server
                .present(run, &Present::Masters { kind: mk, guids })
                .await?;
            out.marked_deleted += v["marked_deleted"].as_u64().unwrap_or(0) as usize;
        }
        for (a, b) in year_ranges(&from, &to) {
            let guids = tally
                .voucher_ids(name, &a, &b)
                .await?
                .into_iter()
                .map(|v| v.guid)
                .collect();
            let v = server
                .present(
                    run,
                    &Present::Vouchers {
                        from: a,
                        to: b,
                        guids,
                    },
                )
                .await?;
            out.marked_deleted += v["marked_deleted"].as_u64().unwrap_or(0) as usize;
        }
    }
    Ok(out)
}

/// Read every godown's batches and send them. Errors from Tally are reported to the server
/// (and the sync carries on); errors talking to the server stop the sync as usual.
async fn godown_stock(
    tally: &TallyClient,
    server: &Server,
    run: &str,
    company: &str,
) -> Result<usize, SyncError> {
    let mut rows = Vec::new();
    let read = async {
        for g in tally.master_heads(MasterKind::Godown, company).await? {
            rows.extend(tally.godown_batches(company, &g.name).await?);
        }
        Ok::<_, TallyError>(())
    }
    .await;
    match read {
        Ok(()) => {
            let n = chunked!(server, run, rows, Rows::GodownStock);
            server
                .present(run, &Present::GodownStock { error: None })
                .await?;
            Ok(n)
        }
        // Tally itself is gone: the whole sync fails as it would anywhere else.
        Err(e @ (TallyError::NotRunning(_) | TallyError::CompanyNotLoaded(_))) => {
            Err(e.into())
        }
        Err(e) => {
            server
                .present(
                    run,
                    &Present::GodownStock {
                        error: Some(e.to_string()),
                    },
                )
                .await?;
            Ok(0)
        }
    }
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
}
