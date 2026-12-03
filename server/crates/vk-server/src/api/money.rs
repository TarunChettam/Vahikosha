//! Money entries: receipts (payment received), payments made and daily expenses, saved in
//! Vahikosha first. Cash a collector holds is tracked until it is handed over at the office.
//!
//! An entry goes draft -> submitted -> (checked, when the business wants a second person to look)
//! -> pushed. It is cancelled with a reason, never deleted. It reaches Tally only when the Owner
//! or an Accountant presses "Push to Tally" (tally.approve); that press is the approval. A party
//! made in Vahikosha gets its Tally ledger on the same press, pushed first.
//!
//! Permissions: receivables.create (receipts and expenses, own scope for collectors),
//! receivables.edit (payments made, other people's entries, cash handovers),
//! receivables.approve (the optional check), tally.approve (push).

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use base64::Engine;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;
use vk_tally::push::{DraftBill, DraftLine, LedgerDraft, VoucherDraft, explain_error, ledger_import, voucher_import};

use super::books::{self, PartyScope};
use super::followups::client_id;
use crate::error::{ApiError, ApiResult};
use crate::perms::Scope;
use crate::state::AppState;
use crate::tally::{self, load_link};
use crate::ws::WsCtx;

pub const KINDS: &[&str] = &["receipt", "payment", "expense"];
const MODES: &[&str] = &["cash", "cheque", "upi", "bank"];
pub const ENTRY_TYPE: &str = "money_entry";
pub const LEDGER_TYPE: &str = "party_ledger";
/// Groups whose ledgers can receive or pay money.
pub const CASH_BANK_GROUPS: &[&str] = &["Cash-in-Hand", "Bank Accounts", "Bank OD A/c", "Bank OCC A/c"];
pub const EXPENSE_GROUPS: &[&str] = &["Indirect Expenses", "Direct Expenses"];
const MAX_ATTACHMENT: usize = 5 * 1024 * 1024;

fn prefix(kind: &str) -> &'static str {
    match kind {
        "receipt" => "R",
        "payment" => "P",
        _ => "E",
    }
}

fn text(v: &Option<String>, max: usize) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.chars().count() > max => Err(ApiError::BadRequest(format!("keep it under {max} characters"))),
        Some(s) => Ok(Some(s.to_string())),
    }
}

// ---------- settings ----------

#[derive(Debug, Clone)]
pub struct Settings {
    pub receipt_voucher_type: String,
    pub payment_voucher_type: String,
    pub expense_voucher_type: String,
    pub default_cash_ledger: Option<String>,
    pub require_check: bool,
}

pub fn settings(c: &Connection, ws: &str) -> rusqlite::Result<Settings> {
    c.query_row(
        "SELECT receipt_voucher_type, payment_voucher_type, expense_voucher_type, default_cash_ledger, require_check
         FROM money_settings WHERE workspace_id = ?1",
        [ws],
        |r| {
            Ok(Settings {
                receipt_voucher_type: r.get(0)?,
                payment_voucher_type: r.get(1)?,
                expense_voucher_type: r.get(2)?,
                default_cash_ledger: r.get(3)?,
                require_check: r.get(4)?,
            })
        },
    )
    .optional()?
    .map_or_else(
        || {
            // Not set up yet: Tally makes a "Cash" ledger in every company, so cash goes there.
            let cash = ledgers_in(c, ws, &["Cash-in-Hand"])?.into_iter().find(|l| l == "Cash");
            Ok(Settings {
                receipt_voucher_type: "Receipt".into(),
                payment_voucher_type: "Payment".into(),
                expense_voucher_type: "Payment".into(),
                default_cash_ledger: cash,
                require_check: false,
            })
        },
        Ok,
    )
}

fn settings_json(s: &Settings) -> Value {
    json!({
        "receipt_voucher_type": s.receipt_voucher_type,
        "payment_voucher_type": s.payment_voucher_type,
        "expense_voucher_type": s.expense_voucher_type,
        "default_cash_ledger": s.default_cash_ledger,
        "require_check": s.require_check,
    })
}

/// Names of Tally ledgers under these groups (and their sub-groups), from the copy.
pub fn ledgers_in(c: &Connection, ws: &str, groups: &[&str]) -> rusqlite::Result<Vec<String>> {
    let sql = format!("{} ORDER BY name COLLATE NOCASE", books::ledgers_under(groups));
    c.prepare(&sql)?.query_map([ws], |r| r.get(0))?.collect()
}

fn voucher_types_of(c: &Connection, ws: &str, base: &str) -> rusqlite::Result<Vec<String>> {
    let mut v: Vec<String> = c
        .prepare(
            "SELECT name FROM tally_master WHERE workspace_id = ?1 AND kind = 'voucher_type' AND deleted_in_tally = 0
               AND (name = ?2 OR parent = ?2) ORDER BY name COLLATE NOCASE",
        )?
        .query_map(params![ws, base], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if !v.iter().any(|n| n == base) {
        v.insert(0, base.to_string());
    }
    Ok(v)
}

pub async fn get_settings(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("receivables", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                Ok(Json(json!({
                    "settings": settings_json(&settings(c, &ws)?),
                    "cash_bank_ledgers": ledgers_in(c, &ws, CASH_BANK_GROUPS)?,
                    "expense_ledgers": ledgers_in(c, &ws, EXPENSE_GROUPS)?,
                    "receipt_voucher_types": voucher_types_of(c, &ws, "Receipt")?,
                    "payment_voucher_types": voucher_types_of(c, &ws, "Payment")?,
                })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct SettingsInput {
    receipt_voucher_type: String,
    payment_voucher_type: String,
    expense_voucher_type: String,
    default_cash_ledger: Option<String>,
    require_check: bool,
}

/// Owner and Accountants (whoever pushes). Only the Owner can change the "checked first" rule.
pub async fn put_settings(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<SettingsInput>) -> ApiResult<Json<Value>> {
    ctx.require("tally", "approve")?;
    for v in [&b.receipt_voucher_type, &b.payment_voucher_type, &b.expense_voucher_type] {
        if v.trim().is_empty() || v.len() > 100 {
            return Err(ApiError::BadRequest("choose a voucher type".into()));
        }
    }
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let old = settings(tx, &ws)?;
                if old.require_check != b.require_check && ctx.role_code != "owner" {
                    return Err(ApiError::Denied("owner_only", "Only the Owner can change whether entries are checked before pushing".into()));
                }
                let cash = text(&b.default_cash_ledger, 200)?;
                if let Some(l) = &cash
                    && !ledgers_in(tx, &ws, CASH_BANK_GROUPS)?.contains(l)
                {
                    return Err(ApiError::BadRequest(format!("Tally has no cash or bank ledger named \"{l}\"")));
                }
                tx.execute(
                    "INSERT INTO money_settings (workspace_id, receipt_voucher_type, payment_voucher_type, expense_voucher_type,
                        default_cash_ledger, require_check, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT (workspace_id) DO UPDATE SET receipt_voucher_type = ?2, payment_voucher_type = ?3,
                        expense_voucher_type = ?4, default_cash_ledger = ?5, require_check = ?6, updated_at = ?7, updated_by = ?8",
                    params![
                        ws, b.receipt_voucher_type.trim(), b.payment_voucher_type.trim(), b.expense_voucher_type.trim(),
                        cash, b.require_check, now_ms(), ctx.auth.user_id
                    ],
                )?;
                ctx.audit(tx, "money.settings_changed", "money_settings", Some(&ws), json!({ "require_check": b.require_check }))?;
                Ok(Json(json!({ "settings": settings_json(&settings(tx, &ws)?) })))
            })
        })
        .await
}

// ---------- reading entries ----------

const ENTRY_COLS: &str = "e.id, e.kind, e.number, e.entry_date, e.party_id, p.name, e.amount_paise, e.mode, e.cash_bank_ledger,
    e.expense_ledger, e.reference, e.cheque_date, e.cheque_bank, e.narration, e.status, e.offline, e.review_note,
    e.collected_by, uc.display_name, e.handover_id, e.checked_by, uk.display_name, e.checked_at, e.cancel_reason,
    ux.display_name, e.cancelled_at, e.tally_voucher_number, e.pushed_at, e.created_at, e.created_by, ub.display_name,
    e.version, e.submitted_at, e.tally_master_id,
    (SELECT EXISTS (SELECT 1 FROM tally_voucher v WHERE v.workspace_id = e.workspace_id AND v.master_id = e.tally_master_id
        AND v.deleted_in_tally = 0))";

const ENTRY_FROM: &str = "FROM money_entry e
    LEFT JOIN party p ON p.id = e.party_id
    LEFT JOIN app_user uc ON uc.id = e.collected_by
    LEFT JOIN app_user uk ON uk.id = e.checked_by
    LEFT JOIN app_user ux ON ux.id = e.cancelled_by
    LEFT JOIN app_user ub ON ub.id = e.created_by";

fn entry_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let person = |id: Option<String>, name: Option<String>| id.map(|id| json!({ "id": id, "name": name }));
    let kind: String = r.get(1)?;
    let number: i64 = r.get(2)?;
    let master: Option<i64> = r.get(33)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "kind": kind,
        "number": number,
        "label": format!("{}-{number}", prefix(&kind)),
        "entry_date": r.get::<_, String>(3)?,
        "party": r.get::<_, Option<String>>(4)?.map(|id| json!({ "id": id, "name": r.get::<_, Option<String>>(5).ok().flatten() })),
        "amount_paise": r.get::<_, i64>(6)?,
        "mode": r.get::<_, String>(7)?,
        "cash_bank_ledger": r.get::<_, Option<String>>(8)?,
        "expense_ledger": r.get::<_, Option<String>>(9)?,
        "reference": r.get::<_, Option<String>>(10)?,
        "cheque_date": r.get::<_, Option<String>>(11)?,
        "cheque_bank": r.get::<_, Option<String>>(12)?,
        "narration": r.get::<_, Option<String>>(13)?,
        "status": r.get::<_, String>(14)?,
        "offline": r.get::<_, bool>(15)?,
        "review_note": r.get::<_, Option<String>>(16)?,
        "collected_by": person(r.get(17)?, r.get(18)?),
        "handover_id": r.get::<_, Option<String>>(19)?,
        "checked_by": person(r.get(20)?, r.get(21)?),
        "checked_at": r.get::<_, Option<i64>>(22)?,
        "cancel_reason": r.get::<_, Option<String>>(23)?,
        "cancelled_by": r.get::<_, Option<String>>(24)?,
        "cancelled_at": r.get::<_, Option<i64>>(25)?,
        "tally_voucher_number": r.get::<_, Option<String>>(26)?,
        "pushed_at": r.get::<_, Option<i64>>(27)?,
        "created_at": r.get::<_, i64>(28)?,
        "created_by": person(r.get(29)?, r.get(30)?),
        "version": r.get::<_, i64>(31)?,
        "submitted_at": r.get::<_, Option<i64>>(32)?,
        // Read back from Tally: is the pushed voucher in the copy yet?
        "in_tally_copy": master.map(|_| r.get::<_, bool>(34)).transpose()?,
    }))
}

/// Which entries a person may see: all with full scope; otherwise their own (made or collected)
/// and those of parties in their scope.
fn view_sql(scope: &PartyScope) -> String {
    if scope.is_all() {
        return "1".into();
    }
    let me = if scope.user_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') { scope.user_id.as_str() } else { "-" };
    format!("(e.created_by = '{me}' OR e.collected_by = '{me}' OR (e.party_id IS NOT NULL AND {}))", scope.sql())
}

fn push_json(c: &Connection, ws: &str, entry_id: &str) -> rusqlite::Result<Value> {
    Ok(c.query_row(
        "SELECT p.id, p.status, p.error, p.requested_at, u.display_name, p.result_at, p.depends_on,
                (SELECT d.status FROM tally_push d WHERE d.id = p.depends_on)
         FROM tally_push p LEFT JOIN app_user u ON u.id = p.requested_by
         WHERE p.workspace_id = ?1 AND p.entry_type = ?2 AND p.entry_id = ?3 ORDER BY p.requested_at DESC LIMIT 1",
        params![ws, ENTRY_TYPE, entry_id],
        |r| {
            let error: Option<String> = r.get(2)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "status": r.get::<_, String>(1)?,
                "error": error,
                "explained": error.as_deref().map(explain_error),
                "requested_at": r.get::<_, i64>(3)?,
                "requested_by": r.get::<_, Option<String>>(4)?,
                "result_at": r.get::<_, Option<i64>>(5)?,
                "waits_for_ledger": r.get::<_, Option<String>>(6)?.is_some() && r.get::<_, Option<String>>(7)?.as_deref() != Some("created"),
            }))
        },
    )
    .optional()?
    .unwrap_or(Value::Null))
}

fn full_entry(c: &Connection, ws: &str, id: &str, scope: &PartyScope) -> ApiResult<Value> {
    let mut v = c
        .query_row(&format!("SELECT {ENTRY_COLS} {ENTRY_FROM} WHERE e.workspace_id = ?1 AND e.id = ?2 AND {}", view_sql(scope)), params![ws, id], entry_row)
        .optional()?
        .ok_or(ApiError::NotFound)?;
    v["allocations"] = json!(c
        .prepare("SELECT bill_name, amount_paise FROM money_allocation WHERE entry_id = ?1 ORDER BY line_no")?
        .query_map([id], |r| Ok(json!({ "bill": r.get::<_, String>(0)?, "amount_paise": r.get::<_, i64>(1)? })))?
        .collect::<rusqlite::Result<Vec<_>>>()?);
    v["attachments"] = json!(c
        .prepare("SELECT id, file_name, mime, size_bytes, created_at FROM money_attachment WHERE entry_id = ?1 ORDER BY created_at")?
        .query_map([id], |r| Ok(json!({
            "id": r.get::<_, String>(0)?, "file_name": r.get::<_, String>(1)?, "mime": r.get::<_, String>(2)?,
            "size_bytes": r.get::<_, i64>(3)?, "created_at": r.get::<_, i64>(4)?,
        })))?
        .collect::<rusqlite::Result<Vec<_>>>()?);
    v["push"] = push_json(c, ws, id)?;
    Ok(v)
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    kind: Option<String>,
    /// draft | submitted | checked | pushed | cancelled | to_push | to_check | in_tally_queue | open
    status: Option<String>,
    party_id: Option<String>,
    #[serde(default)]
    mine: bool,
    q: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

pub async fn list_entries(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let st = settings(c, &ws)?;
                let ready = if st.require_check { "('checked')" } else { "('submitted', 'checked')" };
                let live = format!("EXISTS (SELECT 1 FROM tally_push t WHERE t.workspace_id = e.workspace_id AND t.entry_type = '{ENTRY_TYPE}'
                    AND t.entry_id = e.id AND t.status IN ('queued', 'sent'))");
                let mut cond = vec![format!("e.workspace_id = ?1 AND {}", view_sql(&scope))];
                let mut args: Vec<String> = vec![ws.clone()];
                let mut arg = |v: String, cond: &mut Vec<String>, sql: &str| {
                    args.push(v);
                    cond.push(sql.replace('?', &format!("?{}", args.len())));
                };
                if let Some(k) = q.kind.as_deref().filter(|k| KINDS.contains(k)) {
                    arg(k.into(), &mut cond, "e.kind = ?");
                }
                match q.status.as_deref().unwrap_or("") {
                    "" | "all" => {}
                    "to_push" => cond.push(format!("e.status IN {ready} AND NOT {live}")),
                    "to_check" => cond.push("e.status = 'submitted'".into()),
                    "in_tally_queue" => cond.push(live.clone()),
                    "open" => cond.push("e.status IN ('draft', 'submitted', 'checked')".into()),
                    s @ ("draft" | "submitted" | "checked" | "pushed" | "cancelled") => arg(s.into(), &mut cond, "e.status = ?"),
                    _ => return Err(ApiError::BadRequest("unknown status".into())),
                }
                if let Some(p) = q.party_id.clone().filter(|p| !p.is_empty()) {
                    arg(p, &mut cond, "e.party_id = ?");
                }
                if q.mine {
                    arg(me.clone(), &mut cond, "(e.created_by = ? OR e.collected_by = ?)");
                }
                for (d, sql) in [(&q.from, "e.entry_date >= ?"), (&q.to, "e.entry_date <= ?")] {
                    if let Some(d) = d.clone().filter(|d| books::valid_date(d)) {
                        arg(d, &mut cond, sql);
                    }
                }
                if let Some(t) = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    let t = t.replace(['%', '_'], "");
                    arg(format!("%{t}%"), &mut cond, "(p.name LIKE ? OR e.reference LIKE ? OR e.narration LIKE ? OR e.expense_ledger LIKE ?)");
                }
                let where_ = cond.join(" AND ");
                let (limit, offset) = (q.limit.unwrap_or(50).clamp(1, 500), q.offset.unwrap_or(0).max(0));
                let p = rusqlite::params_from_iter(args.iter());
                let total: i64 = c.query_row(&format!("SELECT COUNT(*) {ENTRY_FROM} WHERE {where_}"), p, |r| r.get(0))?;
                let sum: i64 = c.query_row(&format!("SELECT IFNULL(SUM(e.amount_paise), 0) {ENTRY_FROM} WHERE {where_}"), rusqlite::params_from_iter(args.iter()), |r| r.get(0))?;
                let mut rows = c
                    .prepare(&format!("SELECT {ENTRY_COLS} {ENTRY_FROM} WHERE {where_} ORDER BY e.entry_date DESC, e.created_at DESC LIMIT {limit} OFFSET {offset}"))?
                    .query_map(rusqlite::params_from_iter(args.iter()), entry_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for r in rows.iter_mut() {
                    let id = r["id"].as_str().unwrap_or_default().to_string();
                    r["push"] = push_json(c, &ws, &id)?;
                }
                let counts = c.query_row(
                    &format!(
                        "SELECT COUNT(*) FILTER (WHERE e.status IN {ready} AND NOT {live}),
                                COUNT(*) FILTER (WHERE e.status = 'submitted'),
                                COUNT(*) FILTER (WHERE {live}),
                                COUNT(*) FILTER (WHERE e.status = 'draft')
                         {ENTRY_FROM} WHERE e.workspace_id = ?1 AND {}",
                        view_sql(&scope)
                    ),
                    [&ws],
                    |r| Ok(json!({ "to_push": r.get::<_, i64>(0)?, "to_check": r.get::<_, i64>(1)?, "in_tally_queue": r.get::<_, i64>(2)?, "drafts": r.get::<_, i64>(3)? })),
                )?;
                Ok(Json(json!({ "entries": rows, "total": total, "total_paise": sum, "counts": counts, "require_check": st.require_check })))
            })
        })
        .await
}

pub async fn get_entry(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let ws = ctx.workspace_id.clone();
    state.db(move |s| s.store.read(|c| Ok(Json(full_entry(c, &ws, &id, &scope)?)))).await
}

// ---------- writing entries ----------

#[derive(Deserialize, Clone)]
pub struct Alloc {
    bill: String,
    amount_paise: i64,
}

#[derive(Deserialize)]
pub struct EntryInput {
    id: Option<String>,
    kind: Option<String>,
    entry_date: Option<String>,
    party_id: Option<String>,
    amount_paise: Option<i64>,
    mode: Option<String>,
    cash_bank_ledger: Option<String>,
    expense_ledger: Option<String>,
    reference: Option<String>,
    cheque_date: Option<String>,
    cheque_bank: Option<String>,
    narration: Option<String>,
    allocations: Option<Vec<Alloc>>,
    /// Save and send for pushing at once (otherwise a draft).
    #[serde(default)]
    submit: bool,
    /// Saved on a phone with no signal and sent later.
    #[serde(default)]
    offline: bool,
    version: Option<i64>,
}

/// The party's Tally ledger name, if Tally has it (linked, or a ledger with its exact name).
pub fn party_ledger_name(c: &Connection, ws: &str, party_id: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT COALESCE(
            (SELECT l.name FROM tally_ledger l WHERE l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid AND l.deleted_in_tally = 0),
            (SELECT l.name FROM tally_ledger l WHERE l.workspace_id = p.workspace_id AND l.name = p.name AND l.deleted_in_tally = 0 LIMIT 1))
         FROM party p WHERE p.workspace_id = ?1 AND p.id = ?2",
        params![ws, party_id],
        |r| r.get(0),
    )
    .optional()
    .map(Option::flatten)
}

/// Bills still pending on a party's side, less what other live Vahikosha entries already settle.
fn bills_left(c: &Connection, ws: &str, ledger: &str, receivable: bool, except: Option<&str>) -> ApiResult<HashMap<String, i64>> {
    let all = PartyScope { scope: Scope::Workspace, user_id: String::new(), branches: vec![] };
    let today = books::india_today(now_ms());
    let mut left: HashMap<String, i64> = books::open_bills(c, ws, &all, Some(receivable), Some(ledger), &today)?
        .into_iter()
        .map(|b| (b.bill, b.pending))
        .collect();
    let mut st = c.prepare(
        "SELECT a.bill_name, SUM(a.amount_paise) FROM money_allocation a JOIN money_entry e ON e.id = a.entry_id
         JOIN party p ON p.id = e.party_id
         WHERE e.workspace_id = ?1 AND e.id <> ?2 AND e.kind = ?3 AND e.status IN ('draft', 'submitted', 'checked')
           AND ?4 IN (p.name, (SELECT l.name FROM tally_ledger l WHERE l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid))
         GROUP BY a.bill_name",
    )?;
    let rows = st.query_map(params![ws, except.unwrap_or(""), if receivable { "receipt" } else { "payment" }, ledger], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    for row in rows {
        let (bill, amt) = row?;
        if let Some(v) = left.get_mut(&bill) {
            *v -= amt;
        }
    }
    Ok(left)
}

struct Clean {
    kind: String,
    entry_date: String,
    party_id: Option<String>,
    amount: i64,
    mode: String,
    cash_bank_ledger: Option<String>,
    expense_ledger: Option<String>,
    reference: Option<String>,
    cheque_date: Option<String>,
    cheque_bank: Option<String>,
    narration: Option<String>,
    allocations: Vec<Alloc>,
}

/// Check an entry against the books. Returns a note for the office when something changed since
/// an offline entry was written (it is then kept, not refused).
fn validate(c: &Connection, ws: &str, e: &Clean, except: Option<&str>, offline: bool) -> ApiResult<Option<String>> {
    if !KINDS.contains(&e.kind.as_str()) {
        return Err(ApiError::BadRequest("choose receipt, payment or expense".into()));
    }
    if !MODES.contains(&e.mode.as_str()) {
        return Err(ApiError::BadRequest("choose cash, cheque, UPI or bank".into()));
    }
    if !books::valid_date(&e.entry_date) || e.cheque_date.as_deref().is_some_and(|d| !books::valid_date(d)) {
        return Err(ApiError::BadRequest("dates must be YYYY-MM-DD".into()));
    }
    if e.amount <= 0 || e.amount > 100_000_000_000 {
        return Err(ApiError::BadRequest("enter an amount above zero".into()));
    }
    if e.kind == "expense" {
        if e.expense_ledger.is_none() {
            return Err(ApiError::BadRequest("choose what the expense was for (its Tally ledger)".into()));
        }
        if !e.allocations.is_empty() {
            return Err(ApiError::BadRequest("an expense does not settle bills".into()));
        }
    } else if e.party_id.is_none() {
        return Err(ApiError::BadRequest("choose the party".into()));
    }
    if let Some(l) = &e.expense_ledger {
        let known = ledgers_in(c, ws, EXPENSE_GROUPS)?;
        if !known.is_empty() && !known.contains(l) {
            return Err(ApiError::BadRequest(format!("Tally has no expense ledger named \"{l}\"")));
        }
    }
    if let Some(l) = &e.cash_bank_ledger {
        let known = ledgers_in(c, ws, CASH_BANK_GROUPS)?;
        if !known.is_empty() && !known.contains(l) {
            return Err(ApiError::BadRequest(format!("Tally has no cash or bank ledger named \"{l}\"")));
        }
    }
    let total: i64 = e.allocations.iter().map(|a| a.amount_paise).sum();
    if e.allocations.iter().any(|a| a.amount_paise <= 0 || a.bill.trim().is_empty()) {
        return Err(ApiError::BadRequest("every bill needs an amount above zero".into()));
    }
    if total > e.amount {
        return Err(ApiError::BadRequest("the bills add up to more than the amount".into()));
    }
    let mut seen = std::collections::HashSet::new();
    if !e.allocations.iter().all(|a| seen.insert(a.bill.trim())) {
        return Err(ApiError::BadRequest("a bill is listed twice".into()));
    }
    if e.allocations.is_empty() {
        return Ok(None);
    }
    let party = e.party_id.as_deref().unwrap_or_default();
    let Some(ledger) = party_ledger_name(c, ws, party)? else {
        return Err(ApiError::BadRequest("this party has no bills in Tally yet; leave the amount on account".into()));
    };
    let left = bills_left(c, ws, &ledger, e.kind == "receipt", except)?;
    let mut notes = Vec::new();
    for a in &e.allocations {
        let have = left.get(a.bill.trim()).copied().unwrap_or(0);
        if a.amount_paise > have {
            let msg = if have <= 0 {
                format!("bill {} has nothing pending now", a.bill.trim())
            } else {
                format!("bill {} has only ₹{} pending now", a.bill.trim(), rupees(have))
            };
            if !offline {
                return Err(ApiError::BadRequest(msg));
            }
            notes.push(msg);
        }
    }
    Ok((!notes.is_empty()).then(|| format!("Written offline. Since then: {}. Check the bills before pushing.", notes.join("; "))))
}

fn rupees(p: i64) -> String {
    format!("{}.{:02}", p / 100, p % 100)
}

/// May this person write entries of this kind, and for which parties?
fn writer(ctx: &WsCtx, kind: &str) -> ApiResult<Scope> {
    match kind {
        "payment" => ctx.require("receivables", "edit"),
        _ => ctx.require("receivables", "create"),
    }
}

fn write_allocations(tx: &Transaction<'_>, id: &str, allocs: &[Alloc]) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM money_allocation WHERE entry_id = ?1", [id])?;
    for (i, a) in allocs.iter().enumerate() {
        tx.execute(
            "INSERT INTO money_allocation (entry_id, line_no, bill_name, amount_paise) VALUES (?1, ?2, ?3, ?4)",
            params![id, i as i64 + 1, a.bill.trim(), a.amount_paise],
        )?;
    }
    Ok(())
}

pub async fn create_entry(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<EntryInput>) -> ApiResult<Json<Value>> {
    let kind = b.kind.clone().unwrap_or_default();
    if !KINDS.contains(&kind.as_str()) {
        return Err(ApiError::BadRequest("choose receipt, payment or expense".into()));
    }
    let scope = PartyScope::new(&ctx, writer(&ctx, &kind)?);
    let view = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let id = client_id(&b.id)?;
    let office = ctx.perms.allows("receivables", "edit");
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                // Sent again by a phone that did not hear the answer: the same entry, once.
                if let Some(owner) =
                    tx.query_row("SELECT created_by FROM money_entry WHERE id = ?1 AND workspace_id = ?2", params![id, ws], |r| r.get::<_, String>(0)).optional()?
                {
                    return if owner == me { Ok(()) } else { Err(ApiError::Conflict("this ID is already used".into())) };
                }
                let st = settings(tx, &ws)?;
                let mode = b.mode.clone().unwrap_or_else(|| "cash".into());
                let clean = Clean {
                    kind: kind.clone(),
                    entry_date: b.entry_date.clone().unwrap_or_else(|| books::india_today(now_ms())),
                    party_id: b.party_id.clone().filter(|p| !p.is_empty() && kind != "expense"),
                    amount: b.amount_paise.unwrap_or(0),
                    cash_bank_ledger: text(&b.cash_bank_ledger, 200)?.or_else(|| if mode == "cash" { st.default_cash_ledger.clone() } else { None }),
                    mode,
                    expense_ledger: text(&b.expense_ledger, 200)?.filter(|_| kind == "expense"),
                    reference: text(&b.reference, 100)?,
                    cheque_date: text(&b.cheque_date, 10)?,
                    cheque_bank: text(&b.cheque_bank, 100)?,
                    narration: text(&b.narration, 500)?,
                    allocations: b.allocations.clone().unwrap_or_default(),
                };
                if let Some(p) = &clean.party_id
                    && !scope.allows_party(tx, &ws, p)?
                {
                    return Err(ApiError::NotFound);
                }
                let review = validate(tx, &ws, &clean, None, b.offline)?;
                let number: i64 = tx.query_row(
                    "SELECT IFNULL(MAX(number), 0) + 1 FROM money_entry WHERE workspace_id = ?1 AND kind = ?2",
                    params![ws, kind],
                    |r| r.get(0),
                )?;
                let now = now_ms();
                let status = if b.submit { "submitted" } else { "draft" };
                // Cash is tracked with the field person who holds it until it is handed over.
                let collected_by = (!office && kind != "payment").then(|| me.clone());
                tx.execute(
                    "INSERT INTO money_entry (id, workspace_id, kind, number, entry_date, party_id, amount_paise, mode, cash_bank_ledger,
                        expense_ledger, reference, cheque_date, cheque_bank, narration, status, offline, review_note, collected_by,
                        created_at, created_by, submitted_at, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?19, ?20)",
                    params![
                        id, ws, kind, number, clean.entry_date, clean.party_id, clean.amount, clean.mode, clean.cash_bank_ledger,
                        clean.expense_ledger, clean.reference, clean.cheque_date, clean.cheque_bank, clean.narration, status,
                        b.offline, review, collected_by, now, me, b.submit.then_some(now)
                    ],
                )?;
                write_allocations(tx, &id, &clean.allocations)?;
                ctx.audit(tx, "money.entry_created", "money_entry", Some(&id),
                    json!({ "kind": kind, "number": number, "amount_paise": clean.amount, "party": clean.party_id, "status": status, "offline": b.offline }))?;
                Ok(())
            })?;
            s.store.read(|c| Ok(Json(full_entry(c, &ws, &id, &view)?)))
        })
        .await
}

struct Current {
    kind: String,
    status: String,
    created_by: String,
    version: i64,
    party_id: Option<String>,
}

fn current(c: &Connection, ws: &str, id: &str, view: &PartyScope) -> ApiResult<Current> {
    c.query_row(
        &format!("SELECT e.kind, e.status, e.created_by, e.version, e.party_id FROM money_entry e LEFT JOIN party p ON p.id = e.party_id
                  WHERE e.workspace_id = ?1 AND e.id = ?2 AND {}", view_sql(view)),
        params![ws, id],
        |r| Ok(Current { kind: r.get(0)?, status: r.get(1)?, created_by: r.get(2)?, version: r.get(3)?, party_id: r.get(4)? }),
    )
    .optional()?
    .ok_or(ApiError::NotFound)
}

fn live_push(c: &Connection, ws: &str, id: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM tally_push WHERE workspace_id = ?1 AND entry_type = ?2 AND entry_id = ?3 AND status IN ('queued', 'sent', 'created'))",
        params![ws, ENTRY_TYPE, id],
        |r| r.get(0),
    )
}

/// Can this person change this entry? The maker while it is a draft or waiting; the office
/// (receivables.edit) until it is pushed.
fn may_edit(ctx: &WsCtx, cur: &Current) -> ApiResult<()> {
    match cur.status.as_str() {
        "pushed" => Err(ApiError::Conflict("this entry is already in Tally. Change or cancel it in Tally.".into())),
        "cancelled" => Err(ApiError::Conflict("this entry is cancelled".into())),
        _ if ctx.perms.allows("receivables", "edit") => Ok(()),
        "draft" | "submitted" if cur.created_by == ctx.auth.user_id => Ok(()),
        _ => Err(ApiError::Denied("money_locked", "Only the office can change an entry once it is checked".into())),
    }
}

pub async fn update_entry(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<EntryInput>,
) -> ApiResult<Json<Value>> {
    let view = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let cur = current(tx, &ws, &id, &view)?;
                let scope = PartyScope::new(&ctx, writer(&ctx, &cur.kind)?);
                may_edit(&ctx, &cur)?;
                if b.version.is_some_and(|v| v != cur.version) {
                    return Err(ApiError::Conflict("someone else changed this entry. Open it again to see the latest.".into()));
                }
                if live_push(tx, &ws, &id)? {
                    return Err(ApiError::Conflict("this entry is on its way to Tally. Take the push back first.".into()));
                }
                let old = full_entry(tx, &ws, &id, &view)?;
                let s_ = |k: &str| old[k].as_str().map(str::to_string);
                let pick = |new: &Option<String>, k: &str| -> ApiResult<Option<String>> { if new.is_some() { text(new, 500) } else { Ok(s_(k)) } };
                let clean = Clean {
                    kind: cur.kind.clone(),
                    entry_date: b.entry_date.clone().unwrap_or_else(|| s_("entry_date").unwrap_or_default()),
                    party_id: if cur.kind == "expense" { None } else { b.party_id.clone().filter(|p| !p.is_empty()).or(cur.party_id.clone()) },
                    amount: b.amount_paise.unwrap_or_else(|| old["amount_paise"].as_i64().unwrap_or(0)),
                    mode: b.mode.clone().unwrap_or_else(|| s_("mode").unwrap_or_default()),
                    cash_bank_ledger: pick(&b.cash_bank_ledger, "cash_bank_ledger")?,
                    expense_ledger: if cur.kind == "expense" { pick(&b.expense_ledger, "expense_ledger")? } else { None },
                    reference: pick(&b.reference, "reference")?,
                    cheque_date: pick(&b.cheque_date, "cheque_date")?,
                    cheque_bank: pick(&b.cheque_bank, "cheque_bank")?,
                    narration: pick(&b.narration, "narration")?,
                    allocations: match &b.allocations {
                        Some(a) => a.clone(),
                        None => old["allocations"].as_array().map(|v| v.iter().map(|a| Alloc { bill: a["bill"].as_str().unwrap_or_default().into(), amount_paise: a["amount_paise"].as_i64().unwrap_or(0) }).collect()).unwrap_or_default(),
                    },
                };
                if let Some(p) = &clean.party_id
                    && !scope.allows_party(tx, &ws, p)?
                {
                    return Err(ApiError::NotFound);
                }
                validate(tx, &ws, &clean, Some(&id), false)?;
                // A checked entry that changes goes back to be checked again.
                let status = match (cur.status.as_str(), b.submit) {
                    ("draft", false) => "draft",
                    _ => "submitted",
                };
                let now = now_ms();
                tx.execute(
                    "UPDATE money_entry SET entry_date = ?3, party_id = ?4, amount_paise = ?5, mode = ?6, cash_bank_ledger = ?7, expense_ledger = ?8,
                        reference = ?9, cheque_date = ?10, cheque_bank = ?11, narration = ?12, status = ?13, review_note = NULL,
                        checked_by = NULL, checked_at = NULL, submitted_at = COALESCE(submitted_at, CASE WHEN ?13 = 'submitted' THEN ?14 END),
                        updated_at = ?14, updated_by = ?15, version = version + 1
                     WHERE id = ?1 AND workspace_id = ?2",
                    params![
                        id, ws, clean.entry_date, clean.party_id, clean.amount, clean.mode, clean.cash_bank_ledger, clean.expense_ledger,
                        clean.reference, clean.cheque_date, clean.cheque_bank, clean.narration, status, now, me
                    ],
                )?;
                write_allocations(tx, &id, &clean.allocations)?;
                ctx.audit(tx, "money.entry_changed", "money_entry", Some(&id),
                    json!({ "amount_paise": [old["amount_paise"], clean.amount], "status": [cur.status, status] }))?;
                Ok(Json(full_entry(tx, &ws, &id, &view)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct ActionInput {
    reason: Option<String>,
    version: Option<i64>,
}

/// submit | check | cancel
pub async fn entry_action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id, action)): Path<(String, String, String)>,
    body: Option<Json<ActionInput>>,
) -> ApiResult<Json<Value>> {
    let view = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let cur = current(tx, &ws, &id, &view)?;
                if b.version.is_some_and(|v| v != cur.version) {
                    return Err(ApiError::Conflict("someone else changed this entry. Open it again to see the latest.".into()));
                }
                let now = now_ms();
                match action.as_str() {
                    "submit" => {
                        may_edit(&ctx, &cur)?;
                        if cur.status != "draft" {
                            return Err(ApiError::Conflict("this entry is already sent".into()));
                        }
                        tx.execute(
                            "UPDATE money_entry SET status = 'submitted', submitted_at = ?3, updated_at = ?3, updated_by = ?4, version = version + 1
                             WHERE id = ?1 AND workspace_id = ?2",
                            params![id, ws, now, me],
                        )?;
                    }
                    "check" => {
                        ctx.require("receivables", "approve")?;
                        if cur.status != "submitted" {
                            return Err(ApiError::Conflict("only an entry waiting to be checked can be checked".into()));
                        }
                        if cur.created_by == me {
                            return Err(ApiError::Denied("money_second_person", "A second person checks an entry, not the person who wrote it".into()));
                        }
                        tx.execute(
                            "UPDATE money_entry SET status = 'checked', checked_by = ?4, checked_at = ?3, updated_at = ?3, updated_by = ?4, version = version + 1
                             WHERE id = ?1 AND workspace_id = ?2",
                            params![id, ws, now, me],
                        )?;
                    }
                    "cancel" => {
                        may_edit(&ctx, &cur)?;
                        if live_push(tx, &ws, &id)? {
                            return Err(ApiError::Conflict("this entry is on its way to Tally. Take the push back first.".into()));
                        }
                        let reason = text(&b.reason, 300)?.ok_or_else(|| ApiError::BadRequest("say why you are cancelling it".into()))?;
                        tx.execute(
                            "UPDATE money_entry SET status = 'cancelled', cancel_reason = ?3, cancelled_by = ?4, cancelled_at = ?5,
                                updated_at = ?5, updated_by = ?4, version = version + 1
                             WHERE id = ?1 AND workspace_id = ?2",
                            params![id, ws, reason, me, now],
                        )?;
                    }
                    _ => return Err(ApiError::NotFound),
                }
                ctx.audit(tx, &format!("money.entry_{action}"), "money_entry", Some(&id), json!({ "reason": b.reason }))?;
                Ok(Json(full_entry(tx, &ws, &id, &view)?))
            })
        })
        .await
}

// ---------- Push to Tally ----------

/// "Push to Tally" pressed for an entry: queue its voucher, and first its party's ledger if
/// Tally does not have it yet. The press is the approval.
pub async fn push_entry(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    ctx.require("tally", "approve")?;
    let view = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let ws = ctx.workspace_id.clone();
    let wake_ws = ws.clone();
    let out = state
        .db(move |s| {
            s.store.write(|tx| {
                let e = full_entry(tx, &ws, &id, &view)?;
                let st = settings(tx, &ws)?;
                match e["status"].as_str().unwrap_or_default() {
                    "checked" => {}
                    "submitted" if !st.require_check => {}
                    "submitted" => return Err(ApiError::Conflict("this entry has to be checked by a second person before pushing".into())),
                    "draft" => return Err(ApiError::Conflict("this entry is still a draft".into())),
                    "pushed" => return Err(ApiError::Conflict("this entry is already in Tally".into())),
                    _ => return Err(ApiError::Conflict("this entry is cancelled".into())),
                }
                let link = load_link(tx, &ws)?;
                let l = tally::ensure_configured(link.as_ref())?;
                let company = l.company_name.clone().unwrap_or_default();
                let enabled: bool = tx.query_row("SELECT push_enabled FROM tally_link WHERE workspace_id = ?1", [&ws], |r| r.get(0))?;
                if !enabled {
                    return Err(ApiError::Denied("tally_push_off", "Push to Tally is switched off for this business. The Owner can switch it on in Tally Integration.".into()));
                }
                let kind = e["kind"].as_str().unwrap_or_default().to_string();
                let amount = e["amount_paise"].as_i64().unwrap_or(0);
                let cash = e["cash_bank_ledger"].as_str().map(str::to_string).ok_or_else(|| {
                    ApiError::BadRequest("choose the cash or bank ledger the money went into (or came out of) before pushing".into())
                })?;
                if !ledgers_in(tx, &ws, CASH_BANK_GROUPS)?.contains(&cash) {
                    return Err(ApiError::BadRequest(format!("Tally has no cash or bank ledger named \"{cash}\". Choose another.")));
                }
                let now = now_ms();
                // The party's ledger: Tally's, or pushed first.
                let mut depends_on: Option<String> = None;
                let party_ledger = if kind == "expense" {
                    None
                } else {
                    let pid = e["party"]["id"].as_str().unwrap_or_default().to_string();
                    match party_ledger_name(tx, &ws, &pid)? {
                        Some(n) => Some(n),
                        None => {
                            let (name, parent, gstin, state_, address, pincode, phone, email, days): PartyForLedger =
                                tx.query_row(
                                    "SELECT name, tally_parent, gstin, state, address, pincode, phone, email, credit_days FROM party WHERE id = ?1 AND workspace_id = ?2",
                                    params![pid, ws],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
                                )?;
                            let earlier: Option<(String, String)> = tx
                                .query_row(
                                    "SELECT id, status FROM tally_push WHERE workspace_id = ?1 AND entry_type = ?2 AND entry_id = ?3
                                       AND status IN ('queued', 'sent', 'created') ORDER BY requested_at DESC LIMIT 1",
                                    params![ws, LEDGER_TYPE, pid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            match earlier {
                                Some((_, s)) if s == "created" => {}
                                Some((lid, _)) => depends_on = Some(lid),
                                None => {
                                    let lid = new_id();
                                    let draft = LedgerDraft {
                                        name: name.clone(),
                                        parent: parent.unwrap_or_else(|| if kind == "payment" { "Sundry Creditors".into() } else { "Sundry Debtors".into() }),
                                        gstin, state: state_, address, pincode, mobile: phone, email, credit_days: days,
                                    };
                                    tx.execute(
                                        "INSERT INTO tally_push (id, workspace_id, entry_type, entry_id, remote_id, xml, status, requested_by, requested_at, kind, lookup_name)
                                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued', ?7, ?8, 'ledger', ?9)",
                                        params![lid, ws, LEDGER_TYPE, pid, format!("vahikosha-ledger-{lid}"), ledger_import(&company, &draft), ctx.auth.user_id, now, name],
                                    )?;
                                    ctx.audit(tx, "tally.ledger_push_requested", "party", Some(&pid), json!({ "name": name, "parent": draft.parent }))?;
                                    depends_on = Some(lid);
                                }
                            }
                            Some(name)
                        }
                    }
                };
                let bills: Vec<(String, i64)> = e["allocations"]
                    .as_array()
                    .map(|v| v.iter().map(|a| (a["bill"].as_str().unwrap_or_default().to_string(), a["amount_paise"].as_i64().unwrap_or(0))).collect())
                    .unwrap_or_default();
                let label = e["label"].as_str().unwrap_or_default();
                let mut narration = format!("Vahikosha {label}");
                for (k, v) in [("", "narration"), (" Ref ", "reference"), (" Bank ", "cheque_bank"), (" Cheque date ", "cheque_date")] {
                    if let Some(t) = e[v].as_str() {
                        narration.push_str(if k.is_empty() { ". " } else { "." });
                        narration.push_str(k);
                        narration.push_str(t);
                    }
                }
                let line = |ledger: &str, amount: i64, bills: Vec<DraftBill>| DraftLine { ledger: ledger.to_string(), amount, bills };
                // Tally's sign: negative = debit.
                let (voucher_type, lines) = match kind.as_str() {
                    "receipt" => {
                        let p = party_ledger.clone().unwrap_or_default();
                        let b = bills.iter().map(|(n, a)| DraftBill { name: n.clone(), amount: *a }).collect::<Vec<_>>();
                        (st.receipt_voucher_type.clone(), vec![line(&cash, -amount, vec![]), line(&p, amount, b)])
                    }
                    "payment" => {
                        let p = party_ledger.clone().unwrap_or_default();
                        let b = bills.iter().map(|(n, a)| DraftBill { name: n.clone(), amount: -*a }).collect::<Vec<_>>();
                        (st.payment_voucher_type.clone(), vec![line(&p, -amount, b), line(&cash, amount, vec![])])
                    }
                    _ => {
                        let x = e["expense_ledger"].as_str().unwrap_or_default();
                        (st.expense_voucher_type.clone(), vec![line(x, -amount, vec![]), line(&cash, amount, vec![])])
                    }
                };
                let draft = VoucherDraft {
                    date: e["entry_date"].as_str().unwrap_or_default().to_string(),
                    voucher_type,
                    number: None,
                    narration: Some(narration),
                    party: party_ledger.clone(),
                    lines,
                };
                let pid = new_id();
                let remote_id = format!("vahikosha-{pid}");
                let xml = voucher_import(&company, &draft, &remote_id).map_err(|e| ApiError::BadRequest(e.to_string()))?;
                tx.execute(
                    "INSERT INTO tally_push (id, workspace_id, entry_type, entry_id, remote_id, xml, status, requested_by, requested_at, kind, depends_on)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued', ?7, ?8, 'voucher', ?9)",
                    params![pid, ws, ENTRY_TYPE, id, remote_id, xml, ctx.auth.user_id, now, depends_on],
                )
                .map_err(|e| match ApiError::from(e) {
                    ApiError::Conflict(_) => ApiError::Conflict("this entry is already pushed or on its way to Tally".into()),
                    other => other,
                })?;
                ctx.audit(tx, "tally.push_requested", "tally_push", Some(&pid), json!({ "entry_type": ENTRY_TYPE, "entry_id": id, "label": label, "new_ledger": depends_on.is_some() }))?;
                Ok(Json(full_entry(tx, &ws, &id, &view)?))
            })
        })
        .await?;
    tally::wake(&state.0, &wake_ws);
    Ok(out)
}

// ---------- attachments ----------

#[derive(Deserialize)]
pub struct AttachmentInput {
    file_name: String,
    mime: String,
    /// The file, base64.
    data: String,
}

pub async fn add_attachment(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<AttachmentInput>,
) -> ApiResult<Json<Value>> {
    let view = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    if !["image/jpeg", "image/png", "image/webp", "application/pdf"].contains(&b.mime.as_str()) {
        return Err(ApiError::BadRequest("attach a photo (JPEG, PNG or WebP) or a PDF".into()));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b.data.as_bytes())
        .map_err(|_| ApiError::BadRequest("the file could not be read".into()))?;
    if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT {
        return Err(ApiError::BadRequest("the file must be under 5 MB".into()));
    }
    let name: String = b.file_name.trim().chars().filter(|c| !c.is_control() && !"/\\".contains(*c)).take(120).collect();
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let cur = current(tx, &ws, &id, &view)?;
                may_edit(&ctx, &cur).or_else(|e| if cur.status == "pushed" { Ok(()) } else { Err(e) })?;
                let n: i64 = tx.query_row("SELECT COUNT(*) FROM money_attachment WHERE entry_id = ?1", [&id], |r| r.get(0))?;
                if n >= 5 {
                    return Err(ApiError::BadRequest("an entry can have up to 5 files".into()));
                }
                let aid = new_id();
                tx.execute(
                    "INSERT INTO money_attachment (id, workspace_id, entry_id, file_name, mime, size_bytes, sha256, bytes, created_at, created_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![aid, ws, id, if name.is_empty() { "file".into() } else { name }, b.mime, bytes.len() as i64, hex::encode(Sha256::digest(&bytes)), bytes, now_ms(), ctx.auth.user_id],
                )?;
                ctx.audit(tx, "money.attachment_added", "money_entry", Some(&id), json!({ "attachment": aid, "size": bytes.len() }))?;
                Ok(Json(full_entry(tx, &ws, &id, &view)?))
            })
        })
        .await
}

pub async fn get_attachment(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, aid)): Path<(String, String)>,
) -> ApiResult<impl IntoResponse> {
    let view = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let ws = ctx.workspace_id.clone();
    let (mime, name, bytes) = state
        .db(move |s| {
            s.store.read(|c| {
                c.query_row(
                    &format!("SELECT a.mime, a.file_name, a.bytes FROM money_attachment a JOIN money_entry e ON e.id = a.entry_id
                              LEFT JOIN party p ON p.id = e.party_id WHERE a.id = ?1 AND a.workspace_id = ?2 AND {}", view_sql(&view)),
                    params![aid, ws],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?)),
                )
                .optional()?
                .ok_or(ApiError::NotFound)
            })
        })
        .await?;
    let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || ".-_ ".contains(*c)).collect();
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_DISPOSITION, format!("inline; filename=\"{safe}\"")),
            (header::CACHE_CONTROL, "private, no-store".into()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        ],
        bytes,
    ))
}

// ---------- cash with collectors ----------

/// Cash each field person holds: cash receipts they collected, less cash expenses they paid,
/// not yet handed over (cancelled entries left out).
pub async fn cash_held(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    let scope = ctx.require("receivables", "view")?;
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let only = if scope == Scope::Workspace { None } else { Some(me.clone()) };
                let people = c
                    .prepare(
                        "SELECT e.collected_by, u.display_name,
                                SUM(CASE WHEN e.kind = 'receipt' THEN e.amount_paise ELSE -e.amount_paise END),
                                COUNT(*), MIN(e.entry_date)
                         FROM money_entry e JOIN app_user u ON u.id = e.collected_by
                         WHERE e.workspace_id = ?1 AND e.mode = 'cash' AND e.kind IN ('receipt', 'expense') AND e.status <> 'cancelled'
                           AND e.handover_id IS NULL AND (?2 IS NULL OR e.collected_by = ?2)
                         GROUP BY e.collected_by ORDER BY 3 DESC",
                    )?
                    .query_map(params![ws, only], |r| {
                        Ok(json!({
                            "user": { "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)? },
                            "held_paise": r.get::<_, i64>(2)?,
                            "entries": r.get::<_, i64>(3)?,
                            "since": r.get::<_, String>(4)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let handovers = c
                    .prepare(
                        "SELECT h.id, h.created_at, f.display_name, t.display_name, h.amount_paise, h.entries, h.note
                         FROM cash_handover h JOIN app_user f ON f.id = h.from_user JOIN app_user t ON t.id = h.to_user
                         WHERE h.workspace_id = ?1 AND (?2 IS NULL OR h.from_user = ?2) ORDER BY h.created_at DESC LIMIT 30",
                    )?
                    .query_map(params![ws, only], |r| {
                        Ok(json!({
                            "id": r.get::<_, String>(0)?, "at": r.get::<_, i64>(1)?, "from": r.get::<_, String>(2)?, "to": r.get::<_, String>(3)?,
                            "amount_paise": r.get::<_, i64>(4)?, "entries": r.get::<_, i64>(5)?, "note": r.get::<_, Option<String>>(6)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(Json(json!({ "people": people, "handovers": handovers })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct HandoverInput {
    from_user: String,
    /// Exactly the cash the office counted, as the sum of these entries.
    entry_ids: Vec<String>,
    note: Option<String>,
}

/// The office records cash handed over by a collector. The person receiving it presses this.
pub async fn create_handover(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<HandoverInput>) -> ApiResult<Json<Value>> {
    ctx.require("receivables", "edit")?;
    if b.entry_ids.is_empty() || b.entry_ids.len() > 500 {
        return Err(ApiError::BadRequest("choose the entries being handed over".into()));
    }
    if b.from_user == ctx.auth.user_id {
        return Err(ApiError::BadRequest("cash is handed over to someone else".into()));
    }
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let mut total = 0i64;
                for id in &b.entry_ids {
                    let row: Option<(String, i64)> = tx
                        .query_row(
                            "SELECT kind, amount_paise FROM money_entry WHERE id = ?1 AND workspace_id = ?2 AND collected_by = ?3 AND mode = 'cash'
                               AND kind IN ('receipt', 'expense') AND status <> 'cancelled' AND handover_id IS NULL",
                            params![id, ws, b.from_user],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((kind, amt)) = row else {
                        return Err(ApiError::Conflict("one of these entries is not cash held by this person any more. Refresh and try again.".into()));
                    };
                    total += if kind == "receipt" { amt } else { -amt };
                }
                if total <= 0 {
                    return Err(ApiError::BadRequest("the cash handed over must be above zero".into()));
                }
                let id = new_id();
                tx.execute(
                    "INSERT INTO cash_handover (id, workspace_id, from_user, to_user, amount_paise, entries, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![id, ws, b.from_user, ctx.auth.user_id, total, b.entry_ids.len() as i64, text(&b.note, 300)?, now_ms()],
                )?;
                for e in &b.entry_ids {
                    tx.execute("UPDATE money_entry SET handover_id = ?1 WHERE id = ?2 AND workspace_id = ?3", params![id, e, ws])?;
                }
                ctx.audit(tx, "money.cash_handed_over", "cash_handover", Some(&id), json!({ "from": b.from_user, "amount_paise": total, "entries": b.entry_ids.len() }))?;
                Ok(Json(json!({ "id": id, "amount_paise": total, "entries": b.entry_ids.len() })))
            })
        })
        .await
}

// ---------- on the outstanding screens ----------

/// Per party, and per (party, bill): paise received in Vahikosha and not yet in Tally.
pub type ReceivedNotInTally = (HashMap<String, i64>, HashMap<(String, String), i64>);

/// A party's details for its new Tally ledger: name, parent group, GSTIN, state, address,
/// pincode, phone, email, credit days.
type PartyForLedger = (String, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>);

/// Receipts saved in Vahikosha that Tally does not show yet (waiting, checked, on their way, or
/// pushed but not in the copy until the next sync): per party, and per party and bill.
pub fn received_not_in_tally(c: &Connection, ws: &str) -> rusqlite::Result<ReceivedNotInTally> {
    let pending = "e.workspace_id = ?1 AND e.kind = 'receipt' AND (e.status IN ('submitted', 'checked')
        OR (e.status = 'pushed' AND NOT EXISTS (SELECT 1 FROM tally_voucher v WHERE v.workspace_id = e.workspace_id
            AND v.master_id = e.tally_master_id AND v.deleted_in_tally = 0)))";
    let by_party = c
        .prepare(&format!("SELECT e.party_id, SUM(e.amount_paise) FROM money_entry e WHERE {pending} GROUP BY e.party_id"))?
        .query_map([ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let by_bill = c
        .prepare(&format!(
            "SELECT e.party_id, a.bill_name, SUM(a.amount_paise) FROM money_entry e JOIN money_allocation a ON a.entry_id = e.id
             WHERE {pending} GROUP BY e.party_id, a.bill_name"
        ))?
        .query_map([ws], |r| Ok(((r.get::<_, String>(0)?, r.get::<_, String>(1)?), r.get::<_, i64>(2)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok((by_party, by_bill))
}

/// Party list for a phone with no signal: the collector's parties with their pending bills,
/// so receipts can be written offline and checked when they reach the server.
pub async fn offline_pack(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    ctx.require("receivables", "create")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let today = books::india_today(now_ms());
                let bills = books::open_bills(c, &ws, &scope, Some(true), None, &today)?;
                // What is left on each bill after receipts already saved in Vahikosha, so the phone
                // does not offer to settle a bill twice.
                let (_, taken) = received_not_in_tally(c, &ws)?;
                let mut by: HashMap<String, Vec<Value>> = HashMap::new();
                for b in &bills {
                    if let Some(p) = &b.party {
                        let left = b.pending - taken.get(&(p.id.clone(), b.bill.clone())).copied().unwrap_or(0);
                        if left > 0 {
                            by.entry(p.id.clone()).or_default().push(json!({ "bill": b.bill, "pending_paise": left, "due_date": b.due_date, "overdue_days": b.overdue_days }));
                        }
                    }
                }
                let parties = c
                    .prepare(&format!(
                        "SELECT p.id, p.name, COALESCE(l.mobile, l.phone, p.phone) FROM party p
                         LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
                         WHERE p.workspace_id = ?1 AND p.archived_at IS NULL AND {} ORDER BY p.name COLLATE NOCASE LIMIT 2000",
                        scope.sql()
                    ))?
                    .query_map([&ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .collect::<Vec<_>>();
                // What the same party owes, or is owed, in the other companies (kept apart).
                let ids: HashSet<String> = parties.iter().map(|p| p.0.clone()).collect();
                let mut others = super::companies::other_companies(c, &ctx, &ids)?;
                let parties = parties
                    .into_iter()
                    .map(|(id, name, phone)| {
                        let b = by.remove(&id).unwrap_or_default();
                        let o = others.remove(&id).unwrap_or_default();
                        json!({ "id": id, "name": name, "phone": phone, "bills": b, "other_companies": o })
                    })
                    .collect::<Vec<_>>();
                let st = settings(c, &ws)?;
                Ok(Json(json!({
                    "made_at": now_ms(),
                    "today": today,
                    "parties": parties,
                    "cash_bank_ledgers": ledgers_in(c, &ws, CASH_BANK_GROUPS)?,
                    "expense_ledgers": ledgers_in(c, &ws, EXPENSE_GROUPS)?,
                    "default_cash_ledger": st.default_cash_ledger,
                })))
            })
        })
        .await
}
