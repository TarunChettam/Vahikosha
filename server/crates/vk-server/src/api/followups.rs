//! Follow-ups: call and visit notes with a next date, promises to pay, disputes on a bill and
//! balance confirmations. Each collector gets "My follow-ups today".
//!
//! A promise is "broken" once its date has passed without being kept; it is "kept" when the
//! party has paid at least the promised amount (in Tally, or in Vahikosha receipts) between the
//! day it was made and the promised date, or when someone marks it kept.
//!
//! IDs may be made on the phone, so a follow-up saved offline and sent twice is stored once.

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use crate::error::{ApiError, ApiResult};
use crate::perms::Scope;
use crate::state::AppState;
use crate::ws::WsCtx;

pub const KINDS: &[&str] = &["call", "visit", "note", "promise", "dispute", "balance_confirmation"];

/// Client-made IDs: letters, digits, '-' and '_', 8 to 64 characters.
pub fn client_id(id: &Option<String>) -> ApiResult<String> {
    match id {
        None => Ok(new_id()),
        Some(s) if (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') => Ok(s.clone()),
        Some(_) => Err(ApiError::BadRequest("the ID made on this device is not valid".into())),
    }
}

/// Who may write follow-ups: anyone who records receipts, or edits parties.
fn writer_scope(ctx: &WsCtx) -> ApiResult<Scope> {
    ctx.perms
        .scope("receivables", "create")
        .into_iter()
        .chain(ctx.perms.scope("parties", "edit"))
        .max()
        .ok_or(ApiError::Forbidden)
}

/// Paid by a party between two dates: credits to its ledger in Receipt-class Tally vouchers.
pub fn paid_between(c: &Connection, ws: &str, ledger: &str, from: &str, to: &str) -> rusqlite::Result<i64> {
    let set = std::iter::once(ledger.to_string()).collect();
    Ok(books::tally_receipts_by_day(c, ws, from, to, Some(&set))?.values().sum())
}

fn row_json(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "party": { "id": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)? },
        "kind": r.get::<_, String>(3)?,
        "note": r.get::<_, Option<String>>(4)?,
        "next_date": r.get::<_, Option<String>>(5)?,
        "assigned_to": r.get::<_, Option<String>>(6)?.map(|id| json!({ "id": id, "name": r.get::<_, Option<String>>(7).ok().flatten() })),
        "promise_paise": r.get::<_, Option<i64>>(8)?,
        "promise_date": r.get::<_, Option<String>>(9)?,
        "bill": r.get::<_, Option<String>>(10)?,
        "bc_as_of": r.get::<_, Option<String>>(11)?,
        "bc_balance_paise": r.get::<_, Option<i64>>(12)?,
        "status": r.get::<_, String>(13)?,
        "closed_note": r.get::<_, Option<String>>(14)?,
        "closed_at": r.get::<_, Option<i64>>(15)?,
        "created_at": r.get::<_, i64>(16)?,
        "created_by": { "id": r.get::<_, String>(17)?, "name": r.get::<_, String>(18)? },
        "offline": r.get::<_, bool>(19)?,
        "ledger": r.get::<_, Option<String>>(20)?,
        "phone": r.get::<_, Option<String>>(21)?,
    }))
}

const SELECT: &str = "SELECT f.id, f.party_id, p.name, f.kind, f.note, f.next_date, f.assigned_to, ua.display_name, f.promise_paise,
    f.promise_date, f.bill_name, f.bc_as_of, f.bc_balance_paise, f.status, f.closed_note, f.closed_at, f.created_at, f.created_by,
    uc.display_name, f.offline, l.name, COALESCE(l.mobile, l.phone, p.phone)
    FROM follow_up f JOIN party p ON p.id = f.party_id
    LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
    LEFT JOIN app_user ua ON ua.id = f.assigned_to JOIN app_user uc ON uc.id = f.created_by";

/// Add what is worked out at read time: a promise's "broken" or "kept" state, and the paid amount.
fn decorate(c: &Connection, ws: &str, mut v: Value, today: &str) -> rusqlite::Result<Value> {
    if v["kind"] == "promise" && v["status"] == "open" {
        let made = books::india_today(v["created_at"].as_i64().unwrap_or(0));
        let due = v["promise_date"].as_str().unwrap_or(today).to_string();
        let paid = match v["ledger"].as_str() {
            Some(l) => paid_between(c, ws, l, &made, &due)?,
            None => 0,
        };
        v["paid_paise"] = json!(paid);
        let promised = v["promise_paise"].as_i64().unwrap_or(0);
        v["state"] = json!(if paid >= promised && promised > 0 {
            "kept"
        } else if due.as_str() < today {
            "broken"
        } else if due == today {
            "due_today"
        } else {
            "open"
        });
    } else {
        v["state"] = v["status"].clone();
    }
    Ok(v)
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    party_id: Option<String>,
    /// today (due today or earlier, still open) | open | promises | disputes | all
    view: Option<String>,
    /// Only follow-ups assigned to (or made by, when unassigned) the caller.
    #[serde(default)]
    mine: bool,
    limit: Option<i64>,
}

pub async fn list(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let today = books::india_today(now_ms());
                let view = q.view.as_deref().unwrap_or("open");
                let cond = match view {
                    "today" => "f.status IN ('open', 'sent') AND ((f.next_date IS NOT NULL AND f.next_date <= ?3) OR (f.kind = 'promise' AND f.promise_date <= ?3))",
                    "promises" => "f.kind = 'promise'",
                    "disputes" => "f.kind = 'dispute'",
                    "all" => "1",
                    _ => "f.status IN ('open', 'sent')",
                };
                let mine = if q.mine { "AND (f.assigned_to = ?4 OR (f.assigned_to IS NULL AND (f.created_by = ?4 OR p.collector_id = ?4)))" } else { "AND ?4 <> ''" };
                let sql = format!(
                    "{SELECT} WHERE f.workspace_id = ?1 AND (?2 = '' OR f.party_id = ?2) AND {cond} {mine} AND {}
                     ORDER BY CASE WHEN f.status IN ('open', 'sent') THEN 0 ELSE 1 END, COALESCE(f.next_date, f.promise_date, '9999'), f.created_at DESC LIMIT ?5",
                    scope.sql()
                );
                let rows: Vec<Value> = c
                    .prepare(&sql)?
                    .query_map(params![ws, q.party_id.clone().unwrap_or_default(), today, me, q.limit.unwrap_or(200).clamp(1, 1000)], row_json)?
                    .collect::<rusqlite::Result<_>>()?;
                let rows = rows.into_iter().map(|v| decorate(c, &ws, v, &today)).collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(Json(json!({ "follow_ups": rows, "today": today })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct NewFollowUp {
    id: Option<String>,
    party_id: String,
    kind: String,
    note: Option<String>,
    next_date: Option<String>,
    assigned_to: Option<String>,
    promise_paise: Option<i64>,
    promise_date: Option<String>,
    bill: Option<String>,
    bc_as_of: Option<String>,
    bc_balance_paise: Option<i64>,
    #[serde(default)]
    offline: bool,
}

pub async fn create(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<NewFollowUp>) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, writer_scope(&ctx)?);
    if !KINDS.contains(&b.kind.as_str()) {
        return Err(ApiError::BadRequest("unknown kind of follow-up".into()));
    }
    let id = client_id(&b.id)?;
    let note = b.note.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(2000).collect::<String>());
    for d in [&b.next_date, &b.promise_date, &b.bc_as_of].into_iter().flatten() {
        if !books::valid_date(d) {
            return Err(ApiError::BadRequest("dates must be YYYY-MM-DD".into()));
        }
    }
    match b.kind.as_str() {
        "promise" if b.promise_paise.is_none_or(|p| p <= 0) || b.promise_date.is_none() => {
            return Err(ApiError::BadRequest("a promise needs an amount and a date".into()));
        }
        "dispute" if note.is_none() => return Err(ApiError::BadRequest("say what the dispute is about".into())),
        "balance_confirmation" if b.bc_as_of.is_none() || b.bc_balance_paise.is_none() => {
            return Err(ApiError::BadRequest("a balance confirmation needs the date and the balance".into()));
        }
        "call" | "visit" | "note" if note.is_none() && b.next_date.is_none() => {
            return Err(ApiError::BadRequest("write a note or choose the next date".into()));
        }
        _ => {}
    }
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    let view = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    state
        .db(move |s| {
            s.store.write(|tx| {
                // Sent again by a phone that did not hear the answer: the same follow-up, once.
                if let Some(owner) = tx
                    .query_row("SELECT created_by FROM follow_up WHERE id = ?1 AND workspace_id = ?2", params![id, ws], |r| r.get::<_, String>(0))
                    .optional()?
                {
                    return if owner == me { Ok(()) } else { Err(ApiError::Conflict("this ID is already used".into())) };
                }
                if !scope.allows_party(tx, &ws, &b.party_id)? {
                    return Err(ApiError::NotFound);
                }
                if let Some(u) = &b.assigned_to {
                    let ok: bool = tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM workspace_member WHERE workspace_id = ?1 AND user_id = ?2 AND status = 'active')",
                        params![ws, u],
                        |r| r.get(0),
                    )?;
                    if !ok {
                        return Err(ApiError::BadRequest("that person is not in this business".into()));
                    }
                }
                let status = match b.kind.as_str() {
                    "balance_confirmation" => "sent",
                    "note" if b.next_date.is_none() => "done",
                    _ => "open",
                };
                let now = now_ms();
                tx.execute(
                    "INSERT INTO follow_up (id, workspace_id, party_id, kind, note, next_date, assigned_to, promise_paise, promise_date,
                        bill_name, bc_as_of, bc_balance_paise, status, offline, created_at, created_by, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?15)",
                    params![
                        id, ws, b.party_id, b.kind, note, b.next_date, b.assigned_to.clone().or_else(|| Some(me.clone())),
                        b.promise_paise.filter(|_| b.kind == "promise"), b.promise_date.clone().filter(|_| b.kind == "promise"),
                        b.bill.as_deref().map(str::trim).filter(|s| !s.is_empty()), b.bc_as_of, b.bc_balance_paise, status, b.offline, now, me
                    ],
                )?;
                ctx.audit(tx, "follow_up.created", "follow_up", Some(&id), json!({ "party": b.party_id, "kind": b.kind, "offline": b.offline }))?;
                Ok(())
            })?;
            s.store.read(|c| {
                let today = books::india_today(now_ms());
                let v = c
                    .query_row(&format!("{SELECT} WHERE f.id = ?1 AND f.workspace_id = ?2 AND {}", view.sql()), params![id, ws], row_json)
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                Ok(Json(decorate(c, &ws, v, &today)?))
            })
        })
        .await
}

/// An open visit follow-up for a party on a date. Used when a field visit ends with "follow up"
/// and a next visit date (routes.rs): it is assigned to the visit's person and made by whoever
/// recorded the outcome. The caller has already checked the party and the right to record the
/// visit, and writes the audit entry.
#[allow(clippy::too_many_arguments)]
pub fn insert_visit_follow_up(
    c: &Connection,
    id: &str,
    ws: &str,
    party_id: &str,
    note: Option<&str>,
    next_date: &str,
    assigned_to: &str,
    created_by: &str,
    offline: bool,
    now: i64,
) -> rusqlite::Result<()> {
    let note = note.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(2000).collect::<String>());
    c.prepare_cached(
        "INSERT INTO follow_up (id, workspace_id, party_id, kind, note, next_date, assigned_to, status, offline, created_at, created_by, updated_at)
         VALUES (?1, ?2, ?3, 'visit', ?4, ?5, ?6, 'open', ?7, ?8, ?9, ?8)",
    )?
    .execute(params![id, ws, party_id, note, next_date, assigned_to, offline, now, created_by])?;
    Ok(())
}

/// Close a visit's follow-up as cancelled when the visit is cancelled, if it is still open.
/// Returns whether it was closed; the caller writes the audit entry.
pub fn cancel_visit_follow_up(c: &Connection, id: &str, ws: &str, note: &str, me: &str, now: i64) -> rusqlite::Result<bool> {
    let n = c
        .prepare_cached(
            "UPDATE follow_up SET status = 'cancelled', closed_note = ?3, closed_at = ?4, closed_by = ?5, updated_at = ?4, version = version + 1
             WHERE id = ?1 AND workspace_id = ?2 AND status = 'open'",
        )?
        .execute(params![id, ws, note, now, me])?;
    Ok(n > 0)
}

#[derive(Deserialize)]
pub struct Close {
    /// done | kept | cancelled | resolved | confirmed | disputed
    status: String,
    note: Option<String>,
    /// Calls and visits: book the next one at the same time.
    next_date: Option<String>,
}

pub async fn close(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<Close>,
) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, writer_scope(&ctx)?);
    if b.next_date.as_deref().is_some_and(|d| !books::valid_date(d)) {
        return Err(ApiError::BadRequest("dates must be YYYY-MM-DD".into()));
    }
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (kind, status, party): (String, String, String) = tx
                    .query_row(
                        &format!("SELECT f.kind, f.status, f.party_id FROM follow_up f JOIN party p ON p.id = f.party_id WHERE f.id = ?1 AND f.workspace_id = ?2 AND {}", scope.sql()),
                        params![id, ws],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                let allowed: &[&str] = match kind.as_str() {
                    "promise" => &["kept", "cancelled"],
                    "dispute" => &["resolved"],
                    "balance_confirmation" => &["confirmed", "disputed"],
                    _ => &["done", "cancelled"],
                };
                if !allowed.contains(&b.status.as_str()) {
                    return Err(ApiError::BadRequest(format!("a {kind} can be closed as: {}", allowed.join(", "))));
                }
                if !matches!(status.as_str(), "open" | "sent") {
                    return Err(ApiError::Conflict("this follow-up is already closed".into()));
                }
                let now = now_ms();
                let note = b.note.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(2000).collect::<String>());
                tx.execute(
                    "UPDATE follow_up SET status = ?3, closed_note = ?4, closed_at = ?5, closed_by = ?6, updated_at = ?5, version = version + 1
                     WHERE id = ?1 AND workspace_id = ?2",
                    params![id, ws, b.status, note, now, me],
                )?;
                ctx.audit(tx, "follow_up.closed", "follow_up", Some(&id), json!({ "status": b.status }))?;
                let mut next = None;
                if let Some(d) = &b.next_date
                    && matches!(kind.as_str(), "call" | "visit" | "note")
                {
                    let nid = new_id();
                    tx.execute(
                        "INSERT INTO follow_up (id, workspace_id, party_id, kind, note, next_date, assigned_to, status, created_at, created_by, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?7, ?8)",
                        params![nid, ws, party, kind, "Next follow-up", d, me, now],
                    )?;
                    next = Some(nid);
                }
                Ok(Json(json!({ "ok": true, "next_id": next })))
            })
        })
        .await
}
