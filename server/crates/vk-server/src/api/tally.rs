//! Tally settings, sync runs and the read-only online copy of Tally data.
//!
//! Permissions: viewing needs tally.view; choosing the company and linking the connector needs
//! tally.manage; "Sync now" needs tally.approve or tally.manage (Owner, Administrator,
//! Accountant by default). Nothing here writes to Tally; the Tally connector does the reading.

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::tally::{self, freshness, load_link};
use crate::ws::WsCtx;

fn status_json(c: &Connection, ws: &str) -> ApiResult<Value> {
    let link = load_link(c, ws)?;
    let now = now_ms();
    let last_run: Option<Value> = c
        .query_row(
            "SELECT id, kind, trigger, started_at, finished_at, status, counts, error_code, error
             FROM tally_sync_run WHERE workspace_id = ?1 ORDER BY started_at DESC LIMIT 1",
            [ws],
            run_row,
        )
        .optional()?;
    Ok(json!({
        "link": link,
        "freshness": freshness(link.as_ref(), now),
        "running": tally::running_run(c, ws, now)?.is_some(),
        "last_run": last_run,
        "connector": super::connector::connector_json(c, ws)?["connector"].clone(),
    }))
}

fn run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let counts: String = r.get(6)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "kind": r.get::<_, String>(1)?,
        "trigger": r.get::<_, String>(2)?,
        "started_at": r.get::<_, i64>(3)?,
        "finished_at": r.get::<_, Option<i64>>(4)?,
        "status": r.get::<_, String>(5)?,
        "counts": serde_json::from_str::<Value>(&counts).unwrap_or(Value::Null),
        "error_code": r.get::<_, Option<String>>(7)?,
        "error": r.get::<_, Option<String>>(8)?,
    }))
}

pub async fn get_status(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| Ok(Json(s.store.read(|c| status_json(c, &ws))?)))
        .await
}

#[derive(Deserialize)]
pub struct SettingsBody {
    company_name: String,
    company_guid: Option<String>,
    enabled: Option<bool>,
    interval_s: Option<i64>,
    stale_after_s: Option<i64>,
    full_check_hour: Option<i64>,
    /// Required to switch a business to a different Tally company: clears the online copy.
    #[serde(default)]
    replace_company: bool,
}

/// Choose the Tally company for this business (from the companies the connector sees open in
/// Tally) and how often to sync.
pub async fn put_settings(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<SettingsBody>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "manage")?;
    let name = b.company_name.trim().to_string();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::BadRequest(
            "choose the Tally company for this business".into(),
        ));
    }
    let interval = b.interval_s.unwrap_or(300);
    let stale = b.stale_after_s.unwrap_or(86400);
    let hour = b.full_check_hour.unwrap_or(2);
    if !(60..=86400).contains(&interval)
        || !(600..=2_592_000).contains(&stale)
        || !(0..=23).contains(&hour)
    {
        return Err(ApiError::BadRequest(
            "sync every 1 minute to 24 hours, stale after 10 minutes to 30 days, nightly check at hour 0 to 23".into(),
        ));
    }
    let ws = ctx.workspace_id.clone();
    let wake_ws = ws.clone();
    let out = state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                if tally::running_run(tx, &ws, now)?.is_some() {
                    return Err(ApiError::Conflict(
                        "wait for the running Tally sync to finish".into(),
                    ));
                }
                let old = load_link(tx, &ws)?;
                let guid = b.company_guid.clone().filter(|g| !g.trim().is_empty());
                let changes_company = old.as_ref().is_some_and(|o| {
                    o.last_success_at.is_some()
                        && (o.company_name.as_deref() != Some(name.as_str())
                            || (guid.is_some() && o.company_guid.is_some() && o.company_guid != guid))
                });
                if changes_company && !b.replace_company {
                    return Err(ApiError::Conflict(
                        "this business already holds data from another Tally company; confirm replacing it".into(),
                    ));
                }
                if changes_company {
                    tally::mirror::clear(tx, &ws)?;
                    rebuild_outstanding(tx, &ws)?;
                }
                let reset = old.is_none() || changes_company;
                tx.execute(
                    "INSERT INTO tally_link (workspace_id, company_name, company_guid, enabled, interval_s, stale_after_s,
                        full_check_hour, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                     ON CONFLICT (workspace_id) DO UPDATE SET
                        company_name = excluded.company_name,
                        company_guid = CASE WHEN ?9 THEN excluded.company_guid ELSE COALESCE(tally_link.company_guid, excluded.company_guid) END,
                        enabled = excluded.enabled, interval_s = excluded.interval_s, stale_after_s = excluded.stale_after_s,
                        full_check_hour = excluded.full_check_hour, updated_at = excluded.updated_at, version = version + 1,
                        master_alter_id = CASE WHEN ?9 THEN 0 ELSE master_alter_id END,
                        voucher_alter_id = CASE WHEN ?9 THEN 0 ELSE voucher_alter_id END,
                        last_success_at = CASE WHEN ?9 THEN NULL ELSE last_success_at END,
                        last_full_at = CASE WHEN ?9 THEN NULL ELSE last_full_at END",
                    params![ws, name, guid, b.enabled.unwrap_or(true), interval, stale, hour, now, reset],
                )?;
                ctx.audit(
                    tx,
                    "tally.settings_changed",
                    "tally_link",
                    Some(&ws),
                    json!({ "company": name, "replaced_company": changes_company, "interval_s": interval }),
                )?;
                Ok::<_, ApiError>(())
            })?;
            Ok(Json(s.store.read(|c| status_json(c, &ws))?))
        })
        .await?;
    tally::wake(&state.0, &wake_ws);
    Ok(out)
}

#[derive(Deserialize, Default)]
pub struct SyncBody {
    #[serde(default)]
    full: bool,
}

/// "Sync now": the connector starts at once if its PC is on, or as soon as it comes back.
pub async fn sync_now(
    State(state): State<AppState>,
    ctx: WsCtx,
    body: Option<Json<SyncBody>>,
) -> ApiResult<Json<Value>> {
    if ctx.require("tally", "approve").is_err() {
        ctx.require("tally", "manage")?;
    }
    let full = body.map(|b| b.full).unwrap_or(false);
    let ws = ctx.workspace_id.clone();
    let wake_ws = ws.clone();
    let out = state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                let link = load_link(tx, &ws)?;
                tally::ensure_configured(link.as_ref())?;
                if tally::running_run(tx, &ws, now)?.is_some() {
                    return Err(ApiError::Denied(
                        "tally_sync_running",
                        "a Tally sync for this business is already running".into(),
                    ));
                }
                tx.execute(
                    "UPDATE tally_link SET sync_requested_at = ?2, sync_requested_by = ?3,
                        sync_full_requested = MAX(sync_full_requested, ?4) WHERE workspace_id = ?1",
                    params![ws, now, ctx.auth.user_id, full],
                )?;
                let online: bool = match super::connector::connector_of(tx, &ws)? {
                    Some(cid) => tx.query_row(
                        "SELECT IFNULL(last_seen_at, 0) > ?2 FROM tally_connector WHERE id = ?1",
                        params![cid, now - 90_000],
                        |r| r.get(0),
                    )?,
                    None => false,
                };
                ctx.audit(tx, "tally.sync_requested", "tally_link", Some(&ws), json!({ "full": full }))?;
                Ok(Json(json!({ "requested": true, "connector_online": online })))
            })
        })
        .await?;
    tally::wake(&state.0, &wake_ws);
    Ok(out)
}

#[derive(Deserialize)]
pub struct Page {
    q: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
    group: Option<String>,
    from: Option<String>,
    to: Option<String>,
    #[serde(rename = "type")]
    vtype: Option<String>,
    party: Option<String>,
    ledger: Option<String>,
    /// Outstanding: "receivable" or "payable" (both when absent).
    side: Option<String>,
}

impl Page {
    fn limit(&self) -> i64 {
        self.limit.unwrap_or(100).clamp(1, 500)
    }
    fn offset(&self) -> i64 {
        self.offset.unwrap_or(0).max(0)
    }
    fn like(&self) -> String {
        format!(
            "%{}%",
            self.q
                .as_deref()
                .unwrap_or("")
                .trim()
                .replace(['%', '_'], "")
        )
    }
}

pub async fn list_runs(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(p): Query<Page>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            let runs = s.store.read(|c| {
                c.prepare(
                    "SELECT id, kind, trigger, started_at, finished_at, status, counts, error_code, error
                     FROM tally_sync_run WHERE workspace_id = ?1 ORDER BY started_at DESC LIMIT ?2 OFFSET ?3",
                )?
                .query_map(params![ws, p.limit(), p.offset()], run_row)?
                .collect::<rusqlite::Result<Vec<_>>>()
            })?;
            Ok(Json(json!({ "runs": runs })))
        })
        .await
}

fn with_freshness(c: &Connection, ws: &str, mut body: Value) -> ApiResult<Value> {
    let link = load_link(c, ws)?;
    body["freshness"] = serde_json::to_value(freshness(link.as_ref(), now_ms()))?;
    Ok(body)
}

pub async fn list_ledgers(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(p): Query<Page>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let group = p.group.clone().unwrap_or_default();
                let rows = c
                    .prepare(
                        "SELECT guid, name, parent, gstin, state, phone, mobile, email, opening_paise, closing_paise, is_billwise, synced_at
                         FROM tally_ledger
                         WHERE workspace_id = ?1 AND deleted_in_tally = 0 AND (name LIKE ?2 OR IFNULL(gstin, '') LIKE ?2)
                           AND (?3 = '' OR parent = ?3)
                         ORDER BY name COLLATE NOCASE LIMIT ?4 OFFSET ?5",
                    )?
                    .query_map(params![ws, p.like(), group, p.limit(), p.offset()], |r| {
                        Ok(json!({
                            "guid": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "parent": r.get::<_, Option<String>>(2)?,
                            "gstin": r.get::<_, Option<String>>(3)?, "state": r.get::<_, Option<String>>(4)?,
                            "phone": r.get::<_, Option<String>>(5)?, "mobile": r.get::<_, Option<String>>(6)?,
                            "email": r.get::<_, Option<String>>(7)?, "opening_paise": r.get::<_, i64>(8)?,
                            "closing_paise": r.get::<_, i64>(9)?, "is_billwise": r.get::<_, bool>(10)?, "synced_at": r.get::<_, i64>(11)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let total: i64 = c.query_row(
                    "SELECT COUNT(*) FROM tally_ledger WHERE workspace_id = ?1 AND deleted_in_tally = 0 AND (name LIKE ?2 OR IFNULL(gstin, '') LIKE ?2) AND (?3 = '' OR parent = ?3)",
                    params![ws, p.like(), group],
                    |r| r.get(0),
                )?;
                with_freshness(c, &ws, json!({ "ledgers": rows, "total": total }))
            })?))
        })
        .await
}

pub async fn list_stock_items(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(p): Query<Page>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let rows = c
                    .prepare(
                        "SELECT guid, name, parent, unit, hsn, gst_rate_bp, closing_qty, closing_paise, synced_at
                         FROM tally_stock_item WHERE workspace_id = ?1 AND deleted_in_tally = 0 AND (name LIKE ?2 OR IFNULL(hsn, '') LIKE ?2)
                         ORDER BY name COLLATE NOCASE LIMIT ?3 OFFSET ?4",
                    )?
                    .query_map(params![ws, p.like(), p.limit(), p.offset()], |r| {
                        Ok(json!({
                            "guid": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "parent": r.get::<_, Option<String>>(2)?,
                            "unit": r.get::<_, Option<String>>(3)?, "hsn": r.get::<_, Option<String>>(4)?,
                            "gst_rate_bp": r.get::<_, Option<i64>>(5)?, "closing_qty": r.get::<_, i64>(6)?,
                            "closing_paise": r.get::<_, i64>(7)?, "synced_at": r.get::<_, i64>(8)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let total: i64 = c.query_row(
                    "SELECT COUNT(*) FROM tally_stock_item WHERE workspace_id = ?1 AND deleted_in_tally = 0 AND (name LIKE ?2 OR IFNULL(hsn, '') LIKE ?2)",
                    params![ws, p.like()],
                    |r| r.get(0),
                )?;
                with_freshness(c, &ws, json!({ "stock_items": rows, "total": total }))
            })?))
        })
        .await
}

pub async fn list_vouchers(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(p): Query<Page>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let from = p.from.clone().unwrap_or_else(|| "0000-00-00".into());
                let to = p.to.clone().unwrap_or_else(|| "9999-99-99".into());
                let vtype = p.vtype.clone().unwrap_or_default();
                let party = p.party.clone().unwrap_or_default();
                let filter = "workspace_id = ?1 AND deleted_in_tally = 0 AND vdate BETWEEN ?2 AND ?3 AND (?4 = '' OR voucher_type = ?4)
                    AND (?5 = '' OR party = ?5) AND (IFNULL(number, '') LIKE ?6 OR IFNULL(party, '') LIKE ?6 OR IFNULL(narration, '') LIKE ?6)";
                let rows = c
                    .prepare(&format!(
                        "SELECT guid, vdate, voucher_type, number, party, amount_paise, is_cancelled, is_optional, narration
                         FROM tally_voucher WHERE {filter} ORDER BY vdate DESC, master_id DESC LIMIT ?7 OFFSET ?8"
                    ))?
                    .query_map(params![ws, from, to, vtype, party, p.like(), p.limit(), p.offset()], |r| {
                        Ok(json!({
                            "guid": r.get::<_, String>(0)?, "date": r.get::<_, String>(1)?, "voucher_type": r.get::<_, String>(2)?,
                            "number": r.get::<_, Option<String>>(3)?, "party": r.get::<_, Option<String>>(4)?,
                            "amount_paise": r.get::<_, i64>(5)?, "is_cancelled": r.get::<_, bool>(6)?,
                            "is_optional": r.get::<_, bool>(7)?, "narration": r.get::<_, Option<String>>(8)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let total: i64 = c.query_row(
                    &format!("SELECT COUNT(*) FROM tally_voucher WHERE {filter}"),
                    params![ws, from, to, vtype, party, p.like()],
                    |r| r.get(0),
                )?;
                let types: Vec<String> = c
                    .prepare("SELECT DISTINCT voucher_type FROM tally_voucher WHERE workspace_id = ?1 ORDER BY 1")?
                    .query_map([&ws], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                with_freshness(c, &ws, json!({ "vouchers": rows, "total": total, "voucher_types": types }))
            })?))
        })
        .await
}

pub async fn get_voucher(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, guid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let head = c
                    .query_row(
                        "SELECT guid, vdate, voucher_type, number, party, narration, reference, amount_paise, is_cancelled, is_optional, deleted_in_tally, synced_at
                         FROM tally_voucher WHERE workspace_id = ?1 AND guid = ?2",
                        params![ws, guid],
                        |r| {
                            Ok(json!({
                                "guid": r.get::<_, String>(0)?, "date": r.get::<_, String>(1)?, "voucher_type": r.get::<_, String>(2)?,
                                "number": r.get::<_, Option<String>>(3)?, "party": r.get::<_, Option<String>>(4)?,
                                "narration": r.get::<_, Option<String>>(5)?, "reference": r.get::<_, Option<String>>(6)?,
                                "amount_paise": r.get::<_, i64>(7)?, "is_cancelled": r.get::<_, bool>(8)?,
                                "is_optional": r.get::<_, bool>(9)?, "deleted_in_tally": r.get::<_, bool>(10)?, "synced_at": r.get::<_, i64>(11)?,
                            }))
                        },
                    )
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                let ledgers = c
                    .prepare("SELECT ledger, amount_paise FROM tally_voucher_ledger WHERE workspace_id = ?1 AND voucher_guid = ?2 ORDER BY line_no")?
                    .query_map(params![ws, guid], |r| Ok(json!({ "ledger": r.get::<_, String>(0)?, "amount_paise": r.get::<_, i64>(1)? })))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let items = c
                    .prepare(
                        "SELECT item, qty, unit, rate_paise, amount_paise, discount_bp, godown FROM tally_voucher_item
                         WHERE workspace_id = ?1 AND voucher_guid = ?2 ORDER BY line_no",
                    )?
                    .query_map(params![ws, guid], |r| {
                        Ok(json!({
                            "item": r.get::<_, String>(0)?, "qty": r.get::<_, i64>(1)?, "unit": r.get::<_, Option<String>>(2)?,
                            "rate_paise": r.get::<_, Option<i64>>(3)?, "amount_paise": r.get::<_, i64>(4)?,
                            "discount_bp": r.get::<_, Option<i64>>(5)?, "godown": r.get::<_, Option<String>>(6)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut out = head;
                out["ledger_lines"] = json!(ledgers);
                out["item_lines"] = json!(items);
                // Phase 5d: files kept in Vahikosha for this voucher (by its GUID), never in Tally.
                out["attachments_count"] = if ctx.perms.allows("attachments", "view") {
                    json!(super::attachments::count(c, &ws, "tally_voucher", &guid)?)
                } else {
                    Value::Null
                };
                Ok(Json(with_freshness(c, &ws, out)?))
            })
        })
        .await
}

/// Work out pending bills again from every bill reference in the local copy, into
/// tally_outstanding. Cancelled, optional and deleted vouchers do not count. Runs inside the
/// sync's transaction, so screens never see a half-built list.
pub fn rebuild_outstanding(c: &Connection, ws: &str) -> rusqlite::Result<usize> {
    c.execute(
        "DELETE FROM tally_outstanding WHERE workspace_id = ?1",
        [ws],
    )?;
    c.execute(
        "INSERT INTO tally_outstanding (workspace_id, ledger, bill_name, pending_paise, bill_date, credit_period, grp)
         SELECT b.workspace_id, b.ledger, b.bill_name, SUM(b.amount_paise) AS pending,
                MIN(CASE WHEN b.bill_type IN ('New Ref', 'Advance') OR b.source = 'opening' THEN b.bill_date END),
                MAX(b.credit_period), MAX(l.parent)
         FROM tally_bill b
         LEFT JOIN tally_voucher v ON b.source = 'voucher' AND v.workspace_id = b.workspace_id AND v.guid = b.source_guid
         LEFT JOIN tally_ledger l ON l.workspace_id = b.workspace_id AND l.name = b.ledger AND l.deleted_in_tally = 0
         WHERE b.workspace_id = ?1
           AND (b.source = 'opening' OR (v.deleted_in_tally = 0 AND v.is_cancelled = 0 AND v.is_optional = 0))
         GROUP BY b.workspace_id, b.ledger, b.bill_name
         HAVING pending <> 0",
        [ws],
    )
}

/// Pending bills, oldest first, plus the receivable and payable totals over all of them
/// (not only the page shown).
pub fn outstanding(
    c: &Connection,
    ws: &str,
    ledger: Option<&str>,
    side: Option<&str>,
    limit: i64,
    offset: i64,
) -> rusqlite::Result<(Vec<Value>, i64, i64, i64)> {
    let (receivable, payable): (i64, i64) = c.query_row(
        "SELECT IFNULL(SUM(CASE WHEN pending_paise < 0 THEN -pending_paise END), 0),
                IFNULL(SUM(CASE WHEN pending_paise > 0 THEN pending_paise END), 0)
         FROM tally_outstanding WHERE workspace_id = ?1 AND (?2 = '' OR ledger = ?2)",
        params![ws, ledger.unwrap_or("")],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let sign = match side {
        Some("receivable") => " AND pending_paise < 0",
        Some("payable") => " AND pending_paise > 0",
        _ => "",
    };
    let filter = format!("workspace_id = ?1 AND (?2 = '' OR ledger = ?2){sign}");
    let count: i64 = c.query_row(
        &format!("SELECT COUNT(*) FROM tally_outstanding WHERE {filter}"),
        params![ws, ledger.unwrap_or("")],
        |r| r.get(0),
    )?;
    let bills = c
        .prepare(&format!(
            "SELECT ledger, bill_name, pending_paise, bill_date, credit_period, grp FROM tally_outstanding
             WHERE {filter} ORDER BY bill_date, ledger, bill_name LIMIT ?3 OFFSET ?4"
        ))?
        .query_map(params![ws, ledger.unwrap_or(""), limit, offset], |r| {
            let bill_date: Option<String> = r.get(3)?;
            let period: Option<String> = r.get(4)?;
            Ok(json!({
                "ledger": r.get::<_, String>(0)?,
                "bill": r.get::<_, String>(1)?,
                "pending_paise": r.get::<_, i64>(2)?,
                "bill_date": bill_date,
                "credit_period": period,
                "due_date": due_date(bill_date.as_deref(), period.as_deref()),
                "group": r.get::<_, Option<String>>(5)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((bills, count, receivable, payable))
}

/// "30 Days" after the bill date. Other forms (a fixed date) are returned as written.
fn due_date(bill_date: Option<&str>, period: Option<&str>) -> Option<String> {
    let (d, p) = (bill_date?, period?.trim());
    let days: i64 = p.split_whitespace().next()?.parse().ok()?;
    let fmt = time::macros::format_description!("[year]-[month]-[day]");
    let base = time::Date::parse(d, &fmt).ok()?;
    (base + time::Duration::days(days)).format(&fmt).ok()
}

pub async fn list_outstanding(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(p): Query<Page>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                // Receivables are debit (negative in Tally's sign); payables credit.
                let limit = p.limit.unwrap_or(1000).clamp(1, 5000);
                let offset = p.offset.unwrap_or(0).max(0);
                let (bills, total, receivable, payable) = outstanding(c, &ws, p.ledger.as_deref(), p.side.as_deref(), limit, offset)?;
                with_freshness(c, &ws, json!({ "bills": bills, "total": total, "receivable_paise": receivable, "payable_paise": payable }))
            })?))
        })
        .await
}

/// Closing balance of every ledger under a primary group, through sub-groups at any depth.
/// The group is found by Tally's reserved name, so it still matches if the user renamed it.
fn under_group(reserved: &str) -> String {
    format!(
        "WITH RECURSIVE g(name) AS (
            SELECT name FROM tally_group WHERE workspace_id = ?1 AND deleted_in_tally = 0
              AND IFNULL(NULLIF(reserved_name, ''), name) = '{reserved}'
            UNION SELECT t.name FROM tally_group t JOIN g ON t.parent = g.name
             WHERE t.workspace_id = ?1 AND t.deleted_in_tally = 0)
         SELECT IFNULL(SUM(closing_paise), 0) FROM tally_ledger
          WHERE workspace_id = ?1 AND deleted_in_tally = 0 AND parent IN (SELECT name FROM g)"
    )
}

/// Totals to compare with Tally's own reports (Trial Balance, Stock Summary, Bills Receivable).
pub async fn summary(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let count = |sql: &str| -> rusqlite::Result<i64> { c.query_row(sql, [&ws], |r| r.get(0)) };
                let body = json!({
                    "ledgers": count("SELECT COUNT(*) FROM tally_ledger WHERE workspace_id = ?1 AND deleted_in_tally = 0")?,
                    "groups": count("SELECT COUNT(*) FROM tally_group WHERE workspace_id = ?1 AND deleted_in_tally = 0")?,
                    "stock_items": count("SELECT COUNT(*) FROM tally_stock_item WHERE workspace_id = ?1 AND deleted_in_tally = 0")?,
                    "vouchers": count("SELECT COUNT(*) FROM tally_voucher WHERE workspace_id = ?1 AND deleted_in_tally = 0")?,
                    "voucher_lines": (count("SELECT COUNT(*) FROM tally_voucher_ledger WHERE workspace_id = ?1")?
                        - count("SELECT COUNT(*) FROM tally_voucher_ledger l JOIN tally_voucher v ON v.workspace_id = l.workspace_id AND v.guid = l.voucher_guid WHERE v.workspace_id = ?1 AND v.deleted_in_tally = 1")?),
                    "deleted_in_tally": count("SELECT COUNT(*) FROM tally_voucher WHERE workspace_id = ?1 AND deleted_in_tally = 1")?,
                    "debtors_closing_paise": count(&under_group("Sundry Debtors"))?,
                    "creditors_closing_paise": count(&under_group("Sundry Creditors"))?,
                    "stock_value_paise": count("SELECT IFNULL(SUM(closing_paise), 0) FROM tally_stock_item WHERE workspace_id = ?1 AND deleted_in_tally = 0")?,
                });
                with_freshness(c, &ws, body)
            })?))
        })
        .await
}
