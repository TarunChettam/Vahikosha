//! "Push to Tally": the queue between Vahikosha and the Tally connector.
//!
//! Nothing reaches Tally unless the Owner or an Accountant pushes it (tally.approve). Pushing is
//! also switched off per business until the Owner turns it on; in Phase 2 that is done only for
//! a test company, while the entry screens arrive in Phase 3.
//!
//! States: queued -> sent (the connector is handing it to Tally) -> created | refused.
//! A push whose answer was lost stays "sent"; the connector then looks for its REMOTEID in Tally
//! before trying again, so an entry is never written twice.

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::audit::{self, AuditEntry};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;
use vk_tally::push::{VoucherDraft, voucher_import};
use vk_tally::wire::{PushJob, PushResult};

use super::connector::ConnectorCtx;
use super::money;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::tally::{self, load_link};
use crate::ws::WsCtx;

/// A "sent" push with no answer for this long is handed back to the connector to check.
const SENT_TIMEOUT_MS: i64 = 2 * 60_000;

fn push_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "entry_type": r.get::<_, String>(1)?,
        "entry_id": r.get::<_, String>(2)?,
        "status": r.get::<_, String>(3)?,
        "requested_by": r.get::<_, Option<String>>(4)?,
        "requested_at": r.get::<_, i64>(5)?,
        "attempts": r.get::<_, i64>(6)?,
        "result_at": r.get::<_, Option<i64>>(7)?,
        "voucher_number": r.get::<_, Option<String>>(8)?,
        "error": r.get::<_, Option<String>>(9)?,
        "explained": r.get::<_, Option<String>>(9)?.as_deref().map(vk_tally::push::explain_error),
        "kind": r.get::<_, String>(10)?,
        "lookup_name": r.get::<_, Option<String>>(11)?,
        "depends_on": r.get::<_, Option<String>>(12)?,
        "label": r.get::<_, Option<String>>(13)?,
    }))
}

pub async fn list_pushes(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            let rows = s.store.read(|c| {
                c.prepare(
                    "SELECT p.id, p.entry_type, p.entry_id, p.status, u.display_name, p.requested_at, p.attempts, p.result_at,
                            p.voucher_number, p.error, p.kind, p.lookup_name, p.depends_on,
                            CASE WHEN p.entry_type = 'money_entry' THEN
                                (SELECT CASE e.kind WHEN 'receipt' THEN 'R-' WHEN 'payment' THEN 'P-' ELSE 'E-' END || e.number
                                        || IFNULL(' · ' || (SELECT name FROM party WHERE id = e.party_id), IFNULL(' · ' || e.expense_ledger, ''))
                                 FROM money_entry e WHERE e.id = p.entry_id) END
                     FROM tally_push p LEFT JOIN app_user u ON u.id = p.requested_by
                     WHERE p.workspace_id = ?1 ORDER BY p.requested_at DESC LIMIT 200",
                )?
                .query_map([&ws], push_row)?
                .collect::<rusqlite::Result<Vec<_>>>()
            })?;
            let enabled = s.store.read(|c| {
                c.query_row("SELECT push_enabled FROM tally_link WHERE workspace_id = ?1", [&ws], |r| r.get::<_, bool>(0))
                    .optional()
            })?;
            Ok(Json(json!({ "pushes": rows, "push_enabled": enabled.unwrap_or(false) })))
        })
        .await
}

#[derive(Deserialize)]
pub struct PushSetting {
    enabled: bool,
}

/// Switch pushing on or off for this business. Only the Owner.
pub async fn put_push_setting(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<PushSetting>,
) -> ApiResult<Json<Value>> {
    if ctx.role_code != "owner" {
        return Err(ApiError::Forbidden);
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = tx.execute(
                    "UPDATE tally_link SET push_enabled = ?2, updated_at = ?3 WHERE workspace_id = ?1",
                    params![ctx.workspace_id, b.enabled, now_ms()],
                )?;
                if n == 0 {
                    return Err(ApiError::BadRequest(tally::RunError::NoCompany.to_string()));
                }
                ctx.audit(tx, "tally.push_setting_changed", "tally_link", Some(&ctx.workspace_id), json!({ "enabled": b.enabled }))?;
                Ok(Json(json!({ "push_enabled": b.enabled })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct NewPush {
    draft: VoucherDraft,
    /// Which Vahikosha entry this is (Phase 3 entry screens); a test entry when absent.
    entry_type: Option<String>,
    entry_id: Option<String>,
}

/// "Push to Tally" pressed: queue the entry for the connector.
pub async fn create_push(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<NewPush>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "approve")?;
    b.draft
        .check()
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let ws = ctx.workspace_id.clone();
    let wake_ws = ws.clone();
    let out = state
        .db(move |s| {
            s.store.write(|tx| {
                let link = load_link(tx, &ws)?;
                let l = tally::ensure_configured(link.as_ref())?;
                let enabled: bool = tx.query_row(
                    "SELECT push_enabled FROM tally_link WHERE workspace_id = ?1",
                    [&ws],
                    |r| r.get(0),
                )?;
                if !enabled {
                    return Err(ApiError::Denied(
                        "tally_push_off",
                        "Push to Tally is switched off for this business".into(),
                    ));
                }
                let (id, now) = (new_id(), now_ms());
                let remote_id = format!("vahikosha-{id}");
                let xml = voucher_import(l.company_name.as_deref().unwrap_or_default(), &b.draft, &remote_id)
                    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
                let entry_type = b.entry_type.clone().unwrap_or_else(|| "test".into());
                let entry_id = b.entry_id.clone().unwrap_or_else(|| id.clone());
                tx.execute(
                    "INSERT INTO tally_push (id, workspace_id, entry_type, entry_id, remote_id, xml, status, requested_by, requested_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued', ?7, ?8)",
                    params![id, ws, entry_type, entry_id, remote_id, xml, ctx.auth.user_id, now],
                )
                .map_err(|e| match ApiError::from(e) {
                    ApiError::Conflict(_) => ApiError::Conflict("this entry is already pushed or on its way to Tally".into()),
                    other => other,
                })?;
                ctx.audit(tx, "tally.push_requested", "tally_push", Some(&id), json!({ "entry_type": entry_type, "entry_id": entry_id }))?;
                Ok(Json(json!({ "id": id, "status": "queued" })))
            })
        })
        .await?;
    tally::wake(&state.0, &wake_ws);
    Ok(out)
}

// ---------- the connector's side ----------

/// Pushes for the connector: queued ones, and sent ones whose answer never came (to check).
pub async fn connector_jobs(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
) -> ApiResult<Json<Vec<PushJob>>> {
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                c.prepare(
                    "SELECT p.id, p.xml, p.status, p.remote_id, p.kind, p.lookup_name FROM tally_push p JOIN tally_link l ON l.workspace_id = p.workspace_id
                     WHERE p.workspace_id = ?1 AND l.push_enabled = 1
                       AND (p.status = 'queued' OR (p.status = 'sent' AND p.sent_at < ?2))
                       -- A voucher for a new party waits until its ledger is created in Tally.
                       AND (p.depends_on IS NULL OR EXISTS (SELECT 1 FROM tally_push d WHERE d.id = p.depends_on AND d.status = 'created'))
                     ORDER BY p.kind = 'voucher', p.requested_at LIMIT 20",
                )?
                .query_map(params![ctx.workspace_id, now_ms() - SENT_TIMEOUT_MS], |r| {
                    Ok(PushJob {
                        id: r.get(0)?,
                        xml: r.get(1)?,
                        retry: r.get::<_, String>(2)? == "sent",
                        remote_id: r.get(3)?,
                        kind: r.get(4)?,
                        lookup_name: r.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })?))
        })
        .await
}

pub async fn connector_sent(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = tx.execute(
                    "UPDATE tally_push SET status = 'sent', sent_at = ?3, attempts = attempts + 1
                     WHERE id = ?1 AND workspace_id = ?2 AND status IN ('queued', 'sent')",
                    params![id, ctx.workspace_id, now_ms()],
                )?;
                if n == 0 {
                    return Err(ApiError::Conflict("this push is already finished".into()));
                }
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await
}

pub async fn connector_result(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Path(id): Path<String>,
    Json(r): Json<PushResult>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                let (status, number, master_id, error) = match &r {
                    PushResult::Created { voucher_number, master_id } => ("created", voucher_number.clone(), *master_id, None),
                    PushResult::Refused { error } => ("refused", None, None, Some(error.chars().take(500).collect::<String>())),
                };
                let n = tx.execute(
                    "UPDATE tally_push SET status = ?3, result_at = ?4, voucher_number = ?5, tally_master_id = ?6, error = ?7
                     WHERE id = ?1 AND workspace_id = ?2 AND status IN ('queued', 'sent')",
                    params![id, ctx.workspace_id, status, now, number, master_id, error],
                )?;
                if n == 0 {
                    return Err(ApiError::Conflict("this push is already finished".into()));
                }
                let (entry_type, entry_id, kind): (String, String, String) =
                    tx.query_row("SELECT entry_type, entry_id, kind FROM tally_push WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                if status == "created" && entry_type == money::ENTRY_TYPE {
                    tx.execute(
                        "UPDATE money_entry SET status = 'pushed', tally_voucher_number = ?3, tally_master_id = ?4, pushed_at = ?5,
                            updated_at = ?5, version = version + 1
                         WHERE id = ?1 AND workspace_id = ?2 AND status IN ('submitted', 'checked')",
                        params![entry_id, ctx.workspace_id, number, master_id, now],
                    )?;
                }
                if status == "refused" && kind == "ledger" {
                    // Entries waiting for this party's ledger cannot go either.
                    tx.execute(
                        "UPDATE tally_push SET status = 'refused', result_at = ?3, error = ?4
                         WHERE workspace_id = ?1 AND depends_on = ?2 AND status = 'queued'",
                        params![
                            ctx.workspace_id, id, now,
                            format!("The party's ledger could not be created in Tally: {}", error.as_deref().unwrap_or_default())
                        ],
                    )?;
                }
                audit::append(
                    tx,
                    &AuditEntry {
                        workspace_id: Some(&ctx.workspace_id),
                        actor_user_id: None,
                        actor_device_id: None,
                        action: if status == "created" { "tally.push_created" } else { "tally.push_refused" },
                        entity_type: "tally_push",
                        entity_id: Some(&id),
                        detail: json!({ "connector": ctx.connector_id, "voucher_number": number, "error": error }),
                    },
                )?;
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await
}

/// Take back a push that has not left for Tally yet. A party ledger taken back takes the entries
/// waiting for it along.
pub async fn cancel_push(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "approve")?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                let n = tx.execute(
                    "UPDATE tally_push SET status = 'cancelled', cancelled_by = ?3, result_at = ?4
                     WHERE id = ?1 AND workspace_id = ?2 AND status = 'queued'",
                    params![id, ctx.workspace_id, ctx.auth.user_id, now],
                )?;
                if n == 0 {
                    return Err(ApiError::Conflict(
                        "this push has already gone to the Tally PC (or finished), so it cannot be taken back here".into(),
                    ));
                }
                let also = tx.execute(
                    "UPDATE tally_push SET status = 'cancelled', cancelled_by = ?3, result_at = ?4
                     WHERE workspace_id = ?2 AND depends_on = ?1 AND status = 'queued'",
                    params![id, ctx.workspace_id, ctx.auth.user_id, now],
                )?;
                ctx.audit(tx, "tally.push_taken_back", "tally_push", Some(&id), json!({ "with_waiting": also }))?;
                Ok(Json(json!({ "ok": true, "also_taken_back": also })))
            })
        })
        .await
}
