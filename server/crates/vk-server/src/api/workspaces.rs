use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::{WorkspaceInput, clean_upper, ok, seed_roles, valid_gstin, valid_pan};
use crate::auth::FullAuth;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::ws::WsCtx;

fn workspace_json(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
        "business_type": r.get::<_, Option<String>>(2)?, "gstin": r.get::<_, Option<String>>(3)?,
        "pan": r.get::<_, Option<String>>(4)?, "state_code": r.get::<_, Option<String>>(5)?,
        "financial_year_start_month": r.get::<_, i64>(6)?, "currency": r.get::<_, String>(7)?,
        "version": r.get::<_, i64>(8)?,
    }))
}

const WS_COLS: &str = "id, name, business_type, gstin, pan, state_code, financial_year_start_month, currency, version";

pub async fn get_workspace(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("business", "view")
        .or_else(|_| ctx.require("workspace", "view"))?;
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                c.query_row(
                    &format!("SELECT {WS_COLS} FROM workspace WHERE id = ?1"),
                    [&ctx.workspace_id],
                    workspace_json,
                )
            })?))
        })
        .await
}

#[derive(Deserialize)]
pub struct UpdateWorkspace {
    /// The version the client last saw; the update is refused if someone else changed it meanwhile.
    pub version: i64,
    pub name: Option<String>,
    pub business_type: Option<String>,
    pub gstin: Option<String>,
    pub pan: Option<String>,
    pub state_code: Option<String>,
    pub financial_year_start_month: Option<i64>,
}

pub async fn update_workspace(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(req): Json<UpdateWorkspace>,
) -> ApiResult<Json<Value>> {
    ctx.require("business", "edit")?;
    if let Some(n) = &req.name
        && n.trim().is_empty()
    {
        return Err(ApiError::BadRequest("business name cannot be empty".into()));
    }
    if let Some(g) = clean_upper(&req.gstin)
        && !valid_gstin(&g)
    {
        return Err(ApiError::BadRequest("GSTIN is not valid".into()));
    }
    if let Some(p) = clean_upper(&req.pan)
        && !valid_pan(&p)
    {
        return Err(ApiError::BadRequest("PAN is not valid".into()));
    }
    if let Some(m) = req.financial_year_start_month
        && !(1..=12).contains(&m)
    {
        return Err(ApiError::BadRequest(
            "financial year start month must be 1 to 12".into(),
        ));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = tx.execute(
                    "UPDATE workspace SET
                        name = COALESCE(?1, name), business_type = COALESCE(?2, business_type),
                        gstin = COALESCE(?3, gstin), pan = COALESCE(?4, pan), state_code = COALESCE(?5, state_code),
                        financial_year_start_month = COALESCE(?6, financial_year_start_month),
                        updated_at = ?7, version = version + 1
                     WHERE id = ?8 AND version = ?9",
                    params![
                        req.name.as_deref().map(str::trim),
                        req.business_type,
                        clean_upper(&req.gstin),
                        clean_upper(&req.pan),
                        req.state_code,
                        req.financial_year_start_month,
                        now_ms(),
                        ctx.workspace_id,
                        req.version
                    ],
                )?;
                if n == 0 {
                    return Err(ApiError::Conflict("someone else changed this business profile; reload and try again".into()));
                }
                let row = tx.query_row(&format!("SELECT {WS_COLS} FROM workspace WHERE id = ?1"), [&ctx.workspace_id], workspace_json)?;
                ctx.audit(tx, "business.updated", "workspace", Some(&ctx.workspace_id), row.clone())?;
                Ok(Json(row))
            })
        })
        .await
}

/// Make a new business in the organisation: its roles, the Owner as a member, and the Owner's
/// own device attached. The name must be new in the organisation.
pub(crate) fn insert_workspace(
    tx: &rusqlite::Connection,
    org: &str,
    req: &WorkspaceInput,
    user_id: &str,
    device_id: &str,
) -> ApiResult<String> {
    let taken: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM workspace WHERE organisation_id = ?1 AND name = ?2 COLLATE NOCASE)",
                    params![org, req.name.trim()],
                    |r| r.get(0),
                )?;
    if taken {
        return Err(ApiError::Conflict(format!(
            "you already have a company named \"{}\"",
            req.name.trim()
        )));
    }
    let now = now_ms();
    let ws_id = new_id();
    tx.execute(
        "INSERT INTO workspace (id, organisation_id, name, business_type, gstin, pan, state_code,
                                            financial_year_start_month, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        params![
            ws_id,
            org,
            req.name.trim(),
            req.business_type,
            clean_upper(&req.gstin),
            req.pan_or_from_gstin(),
            req.state_or_from_gstin(),
            req.financial_year_start_month.unwrap_or(4),
            now
        ],
    )?;
    let roles = seed_roles(tx, &ws_id)?;
    tx.execute(
                    "INSERT INTO workspace_member (id, workspace_id, user_id, role_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                    params![new_id(), ws_id, user_id, roles["owner"], now],
                )?;
    // The Owner's own, already-approved device joins the new business directly.
    tx.execute(
                    "INSERT INTO device_attachment (id, device_id, workspace_id, user_id, status, requested_at, decided_at, decided_by, decision_note, activated_at)
                     VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5, ?4, 'Owner device, attached when the business was created', ?5)",
                    params![new_id(), device_id, ws_id, user_id, now],
                )?;
    vk_store::audit::append(
        tx,
        &vk_store::audit::AuditEntry {
            workspace_id: Some(&ws_id),
            actor_user_id: Some(user_id),
            actor_device_id: Some(device_id),
            action: "workspace.created",
            entity_type: "workspace",
            entity_id: Some(&ws_id),
            detail: json!({ "name": req.name.trim() }),
        },
    )?;
    Ok(ws_id)
}

/// Create another business in the same organisation. Only an Owner of an existing business may do this;
/// they become Owner of the new one, and their current device is attached to it.
pub async fn create_workspace(
    State(state): State<AppState>,
    FullAuth(auth): FullAuth,
    Json(req): Json<WorkspaceInput>,
) -> ApiResult<Json<Value>> {
    req.validate()?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let org: Option<String> = tx
                    .query_row(
                        "SELECT w.organisation_id FROM workspace_member m
                         JOIN role r ON r.id = m.role_id JOIN workspace w ON w.id = m.workspace_id
                         WHERE m.user_id = ?1 AND m.status = 'active' AND r.code = 'owner' LIMIT 1",
                        [&auth.user_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let org = org.ok_or(ApiError::Forbidden)?;
                let ws_id = insert_workspace(tx, &org, &req, &auth.user_id, &auth.device_id)?;
                Ok(Json(json!({ "id": ws_id, "name": req.name.trim() })))
            })
        })
        .await
}

pub async fn list_branches(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("branches", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT id, code, name, address, state_code, pin, version FROM branch
                     WHERE workspace_id = ?1 AND deleted_at IS NULL ORDER BY name",
                )?;
                let rows = stmt
                    .query_map([&ctx.workspace_id], |r| {
                        Ok(json!({ "id": r.get::<_, String>(0)?, "code": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?,
                                   "address": r.get::<_, Option<String>>(3)?, "state_code": r.get::<_, Option<String>>(4)?,
                                   "pin": r.get::<_, Option<String>>(5)?, "version": r.get::<_, i64>(6)? }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Json(json!({ "branches": rows })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct NewBranch {
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub state_code: Option<String>,
    pub pin: Option<String>,
}

pub async fn create_branch(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(req): Json<NewBranch>,
) -> ApiResult<Json<Value>> {
    ctx.require("branches", "create")?;
    let code = req.code.trim().to_uppercase();
    if code.is_empty() || code.len() > 20 || req.name.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "branch code (up to 20 characters) and name are required".into(),
        ));
    }
    if let Some(pin) = &req.pin
        && !(pin.len() == 6 && pin.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(ApiError::BadRequest("PIN must be 6 digits".into()));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let id = new_id();
                let now = now_ms();
                tx.execute(
                    "INSERT INTO branch (id, workspace_id, code, name, address, state_code, pin, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                    params![id, ctx.workspace_id, code, req.name.trim(), req.address, req.state_code, req.pin, now],
                )?;
                ctx.audit(tx, "branch.created", "branch", Some(&id), json!({ "code": code, "name": req.name.trim() }))?;
                Ok(Json(json!({ "id": id, "code": code, "name": req.name.trim() })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct AuditQuery {
    pub before_seq: Option<i64>,
    pub limit: Option<i64>,
}

pub async fn list_audit(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Json<Value>> {
    ctx.require("audit", "view")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT a.seq, a.at, a.action, a.entity_type, a.entity_id, a.detail, u.display_name, a.actor_device_id
                     FROM audit_log a LEFT JOIN app_user u ON u.id = a.actor_user_id
                     WHERE a.workspace_id = ?1 AND a.seq < ?2 ORDER BY a.seq DESC LIMIT ?3",
                )?;
                let rows = stmt
                    .query_map(params![ctx.workspace_id, q.before_seq.unwrap_or(i64::MAX), limit], |r| {
                        Ok(json!({
                            "seq": r.get::<_, i64>(0)?, "at": r.get::<_, i64>(1)?, "action": r.get::<_, String>(2)?,
                            "entity_type": r.get::<_, String>(3)?, "entity_id": r.get::<_, Option<String>>(4)?,
                            "detail": serde_json::from_str::<Value>(&r.get::<_, String>(5)?).unwrap_or(Value::Null),
                            "actor": r.get::<_, Option<String>>(6)?, "device_id": r.get::<_, Option<String>>(7)?,
                        }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Json(json!({ "entries": rows })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct GrantSupport {
    pub support_user_id: String,
    pub hours: i64,
    pub reason: String,
}

/// Owner only: let a Vahikosha Support member into this business for a limited time.
pub async fn grant_support(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(req): Json<GrantSupport>,
) -> ApiResult<Json<Value>> {
    if ctx.role_code != "owner" {
        return Err(ApiError::Forbidden);
    }
    if !(1..=72).contains(&req.hours) || req.reason.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "give a reason and 1 to 72 hours".into(),
        ));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let is_support: i64 = tx.query_row(
                    "SELECT count(*) FROM workspace_member m JOIN role r ON r.id = m.role_id
                     WHERE m.workspace_id = ?1 AND m.user_id = ?2 AND r.code = 'support' AND m.status = 'active'",
                    params![ctx.workspace_id, req.support_user_id],
                    |r| r.get(0),
                )?;
                if is_support == 0 {
                    return Err(ApiError::BadRequest("that person is not a Vahikosha Support member of this business".into()));
                }
                let (id, now) = (new_id(), now_ms());
                let expires = now + req.hours * 3_600_000;
                tx.execute(
                    "INSERT INTO support_access_grant (id, workspace_id, granted_by, support_user, reason, starts_at, expires_at, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6)",
                    params![id, ctx.workspace_id, ctx.auth.user_id, req.support_user_id, req.reason.trim(), now, expires],
                )?;
                ctx.audit(tx, "support.granted", "support_access_grant", Some(&id),
                          json!({ "support_user": req.support_user_id, "hours": req.hours, "reason": req.reason.trim() }))?;
                Ok(Json(json!({ "id": id, "expires_at": expires })))
            })
        })
        .await
}

pub async fn list_support(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    if ctx.role_code != "owner" {
        return Err(ApiError::Forbidden);
    }
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT g.id, u.display_name, g.reason, g.starts_at, g.expires_at, g.revoked_at
                     FROM support_access_grant g JOIN app_user u ON u.id = g.support_user
                     WHERE g.workspace_id = ?1 ORDER BY g.created_at DESC",
                )?;
                let rows = stmt
                    .query_map([&ctx.workspace_id], |r| {
                        Ok(json!({ "id": r.get::<_, String>(0)?, "support_user": r.get::<_, String>(1)?,
                                   "reason": r.get::<_, String>(2)?, "starts_at": r.get::<_, i64>(3)?,
                                   "expires_at": r.get::<_, i64>(4)?, "revoked_at": r.get::<_, Option<i64>>(5)? }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Json(json!({ "grants": rows })))
            })
        })
        .await
}

pub async fn revoke_support(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, grant_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    if ctx.role_code != "owner" {
        return Err(ApiError::Forbidden);
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = tx.execute(
                    "UPDATE support_access_grant SET revoked_at = ?1 WHERE id = ?2 AND workspace_id = ?3 AND revoked_at IS NULL",
                    params![now_ms(), grant_id, ctx.workspace_id],
                )?;
                if n == 0 {
                    return Err(ApiError::NotFound);
                }
                ctx.audit(tx, "support.revoked", "support_access_grant", Some(&grant_id), json!({}))?;
                Ok(ok())
            })
        })
        .await
}
