use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::devices::end_sessions_if_unattached;
use super::{device_event, ok};
use super::setup::validate_login_id;
use crate::auth::hash_password;
use crate::error::{ApiError, ApiResult};
use crate::perms::{Scope, is_valid};
use crate::state::AppState;
use crate::ws::WsCtx;

/// Permissions only an Owner may hand out.
const OWNER_ONLY: &[(&str, &str)] = &[
    ("devices", "approve"),
    ("licence", "manage"),
    ("data", "manage"),
];

pub async fn list_members(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("users", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT m.id, u.id, u.login_id, u.display_name, u.email, u.mobile, r.code, r.name, m.status, m.version, u.totp_enabled, u.status
                     FROM workspace_member m JOIN app_user u ON u.id = m.user_id JOIN role r ON r.id = m.role_id
                     WHERE m.workspace_id = ?1 AND m.hidden_at IS NULL ORDER BY m.status, u.display_name",
                )?;
                let rows = stmt
                    .query_map([&ctx.workspace_id], |r| {
                        Ok(json!({
                            "member_id": r.get::<_, String>(0)?, "user_id": r.get::<_, String>(1)?,
                            "login_id": r.get::<_, String>(2)?, "display_name": r.get::<_, String>(3)?,
                            "email": r.get::<_, Option<String>>(4)?, "mobile": r.get::<_, Option<String>>(5)?,
                            "role_code": r.get::<_, String>(6)?, "role_name": r.get::<_, String>(7)?,
                            "status": r.get::<_, String>(8)?, "version": r.get::<_, i64>(9)?,
                            "app_code_enabled": r.get::<_, i64>(10)? == 1,
                            "sign_in_blocked": r.get::<_, String>(11)? != "active",
                        }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Json(json!({ "members": rows })))
            })
        })
        .await
}

fn role_by_code(c: &Connection, ws: &str, code: &str) -> ApiResult<String> {
    c.query_row(
        "SELECT id FROM role WHERE workspace_id = ?1 AND code = ?2 AND deleted_at IS NULL",
        params![ws, code],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| ApiError::BadRequest(format!("unknown role: {code}")))
}

fn check_role_assignable(ctx: &WsCtx, role_code: &str) -> ApiResult<()> {
    if matches!(role_code, "owner" | "support") && ctx.role_code != "owner" {
        return Err(ApiError::Denied(
            "owner_only",
            "only the Owner can give this role".into(),
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct AddMember {
    pub login_id: String,
    /// Required when the person is new. They must change this password at first sign-in.
    pub display_name: Option<String>,
    pub temporary_password: Option<String>,
    pub email: Option<String>,
    pub mobile: Option<String>,
    pub role_code: String,
    #[serde(default)]
    pub branch_ids: Vec<String>,
}

pub async fn add_member(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(req): Json<AddMember>,
) -> ApiResult<Json<Value>> {
    ctx.require("users", "create")?;
    check_role_assignable(&ctx, &req.role_code)?;
    let login_id = validate_login_id(&req.login_id)?;
    let hash = match &req.temporary_password {
        Some(pw) => {
            let pw = pw.clone();
            Some(
                tokio::task::spawn_blocking(move || hash_password(&pw))
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))??,
            )
        }
        None => None,
    };
    state
        .db(move |s| {
            s.store.write(|tx| {
                let role_id = role_by_code(tx, &ctx.workspace_id, &req.role_code)?;
                let now = now_ms();
                let existing: Option<String> =
                    tx.query_row("SELECT id FROM app_user WHERE login_id = ?1", [&login_id], |r| r.get(0)).optional()?;
                let (user_id, created) = match existing {
                    Some(id) => (id, false),
                    None => {
                        let name = req.display_name.as_deref().map(str::trim).filter(|n| !n.is_empty())
                            .ok_or_else(|| ApiError::BadRequest("name is required for a new person".into()))?;
                        let hash = hash.clone().ok_or_else(|| ApiError::BadRequest("temporary password is required for a new person".into()))?;
                        let id = new_id();
                        tx.execute(
                            "INSERT INTO app_user (id, login_id, display_name, email, mobile, password_hash, must_change_password, created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
                            params![id, login_id, name, req.email, req.mobile, hash, now],
                        )?;
                        (id, true)
                    }
                };
                // Someone removed or deleted earlier comes back on their old row.
                let earlier: Option<(String, String)> = tx
                    .query_row(
                        "SELECT id, status FROM workspace_member WHERE workspace_id = ?1 AND user_id = ?2",
                        params![ctx.workspace_id, user_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let reactivated = earlier.is_some();
                let member_id = match earlier {
                    Some((_, st)) if st == "active" => {
                        return Err(ApiError::Conflict("this person is already a member of this business".into()));
                    }
                    Some((id, _)) => {
                        tx.execute(
                            "UPDATE workspace_member SET status = 'active', hidden_at = NULL, role_id = ?1, updated_at = ?2, version = version + 1 WHERE id = ?3",
                            params![role_id, now, id],
                        )?;
                        id
                    }
                    None => {
                        let id = new_id();
                        tx.execute(
                            "INSERT INTO workspace_member (id, workspace_id, user_id, role_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                            params![id, ctx.workspace_id, user_id, role_id, now],
                        )?;
                        id
                    }
                };
                set_branches(tx, &ctx.workspace_id, &member_id, &req.branch_ids)?;
                ctx.audit(tx, "member.added", "workspace_member", Some(&member_id),
                          json!({ "login_id": login_id, "role": req.role_code, "new_user": created, "reactivated": reactivated }))?;
                Ok(Json(json!({ "member_id": member_id, "user_id": user_id, "new_user": created })))
            })
        })
        .await
}

fn set_branches(c: &Connection, ws: &str, member_id: &str, branch_ids: &[String]) -> ApiResult<()> {
    c.execute(
        "DELETE FROM member_branch WHERE member_id = ?1",
        [member_id],
    )?;
    for b in branch_ids {
        let ok: i64 = c.query_row(
            "SELECT count(*) FROM branch WHERE id = ?1 AND workspace_id = ?2 AND deleted_at IS NULL",
            params![b, ws],
            |r| r.get(0),
        )?;
        if ok == 0 {
            return Err(ApiError::BadRequest(format!("unknown branch: {b}")));
        }
        c.execute(
            "INSERT INTO member_branch (member_id, branch_id) VALUES (?1, ?2)",
            params![member_id, b],
        )?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct UpdateMember {
    pub version: i64,
    pub role_code: Option<String>,
    /// "active" or "removed".
    pub status: Option<String>,
    pub branch_ids: Option<Vec<String>>,
}

pub async fn update_member(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, member_id)): Path<(String, String)>,
    Json(req): Json<UpdateMember>,
) -> ApiResult<Json<Value>> {
    ctx.require("users", "edit")?;
    if member_id == ctx.member_id && (req.role_code.is_some() || req.status.is_some()) {
        return Err(ApiError::BadRequest(
            "you cannot change your own role or remove yourself".into(),
        ));
    }
    if let Some(r) = &req.role_code {
        check_role_assignable(&ctx, r)?;
    }
    if let Some(st) = &req.status
        && !matches!(st.as_str(), "active" | "removed")
    {
        return Err(ApiError::BadRequest(
            "status must be active or removed".into(),
        ));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (user_id, current_role, status): (String, String, String) = tx
                    .query_row(
                        "SELECT m.user_id, r.code, m.status FROM workspace_member m JOIN role r ON r.id = m.role_id
                         WHERE m.id = ?1 AND m.workspace_id = ?2 AND m.hidden_at IS NULL",
                        params![member_id, ctx.workspace_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                if current_role == "owner" && ctx.role_code != "owner" {
                    return Err(ApiError::Denied("owner_only", "only an Owner can change another Owner".into()));
                }
                let leaving_owner = current_role == "owner"
                    && status == "active"
                    && (req.status.as_deref() == Some("removed") || req.role_code.as_deref().is_some_and(|r| r != "owner"));
                if leaving_owner {
                    let owners: i64 = tx.query_row(
                        "SELECT count(*) FROM workspace_member m JOIN role r ON r.id = m.role_id
                         WHERE m.workspace_id = ?1 AND r.code = 'owner' AND m.status = 'active'",
                        [&ctx.workspace_id],
                        |r| r.get(0),
                    )?;
                    if owners <= 1 {
                        return Err(ApiError::Conflict("a business must keep at least one Owner".into()));
                    }
                }
                let role_id = match &req.role_code {
                    Some(code) => Some(role_by_code(tx, &ctx.workspace_id, code)?),
                    None => None,
                };
                let n = tx.execute(
                    "UPDATE workspace_member SET role_id = COALESCE(?1, role_id), status = COALESCE(?2, status),
                            updated_at = ?3, version = version + 1
                     WHERE id = ?4 AND version = ?5",
                    params![role_id, req.status, now_ms(), member_id, req.version],
                )?;
                if n == 0 {
                    return Err(ApiError::Conflict("someone else changed this member; reload and try again".into()));
                }
                if let Some(b) = &req.branch_ids {
                    set_branches(tx, &ctx.workspace_id, &member_id, b)?;
                }
                if req.status.as_deref() == Some("removed") {
                    // Removing someone detaches their devices from this business and signs them out
                    // of the devices that no longer belong to any company.
                    detach_member_devices(tx, &ctx, &user_id, now_ms())?;
                }
                ctx.audit(tx, "member.updated", "workspace_member", Some(&member_id),
                          json!({ "role": req.role_code, "status": req.status, "branches": req.branch_ids }))?;
                Ok(ok())
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct MemberActionBody {
    pub version: i64,
}

/// Detaches a person's devices from this business, records it in each device's history,
/// and signs them out only of devices left with no company at all.
fn detach_member_devices(c: &Connection, ctx: &WsCtx, user_id: &str, now: i64) -> ApiResult<Vec<String>> {
    let mut stmt = c.prepare(
        "SELECT id, device_id, status FROM device_attachment WHERE workspace_id = ?1 AND user_id = ?2 AND status IN ('pending','active')",
    )?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map(params![ctx.workspace_id, user_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut devices = Vec::new();
    for (att_id, device_id, status) in rows {
        let ended = if status == "pending" { "rejected" } else { "detached" };
        c.execute(
            "UPDATE device_attachment SET status = ?1, ended_at = ?2, decided_by = ?3, version = version + 1 WHERE id = ?4",
            params![ended, now, ctx.auth.user_id, att_id],
        )?;
        device_event(c, &device_id, Some(&ctx.workspace_id), "detach", Some(&ctx.auth.user_id),
                     json!({ "attachment_id": att_id, "reason": "person removed" }))?;
        end_sessions_if_unattached(c, &device_id, user_id)?;
        devices.push(device_id);
    }
    Ok(devices)
}

/// Owner actions on a person (Tarun, 9 Dec 2026; tightened 11 Dec after review):
/// - revoke: block their sign-in and sign out all their devices; they stay listed.
/// - restore: let them sign in again after a revoke.
/// - delete: remove them from this business, detach their devices and take them off the list.
///   Their name stays on entries and in the audit log; adding the same login again brings them back.
///
/// All three need an Owner. Sign-in is one switch for the whole server, so revoke and restore
/// also need the caller to be an Owner in every company the person is in.
pub async fn member_action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, member_id, action)): Path<(String, String, String)>,
    Json(body): Json<MemberActionBody>,
) -> ApiResult<Json<Value>> {
    if !matches!(action.as_str(), "revoke" | "restore" | "delete") {
        return Err(ApiError::NotFound);
    }
    ctx.require("users", "delete")?;
    if member_id == ctx.member_id {
        return Err(ApiError::BadRequest("you cannot revoke or delete yourself".into()));
    }
    if ctx.role_code != "owner" {
        return Err(ApiError::Denied("owner_only", "only an Owner can revoke, restore or delete a person".into()));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (user_id, role): (String, String) = tx
                    .query_row(
                        "SELECT m.user_id, r.code FROM workspace_member m JOIN role r ON r.id = m.role_id
                         WHERE m.id = ?1 AND m.workspace_id = ?2 AND m.hidden_at IS NULL",
                        params![member_id, ctx.workspace_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                if role == "owner" {
                    return Err(ApiError::Denied("owner_only", "an Owner cannot be revoked or deleted; change their role first".into()));
                }
                let now = now_ms();
                // Every action bumps the version, so an old or repeated request is refused.
                let n = tx.execute(
                    "UPDATE workspace_member SET updated_at = ?1, version = version + 1 WHERE id = ?2 AND version = ?3",
                    params![now, member_id, body.version],
                )?;
                if n == 0 {
                    return Err(ApiError::Conflict("someone else changed this person; reload and try again".into()));
                }
                let old_status: String = tx.query_row("SELECT status FROM app_user WHERE id = ?1", [&user_id], |r| r.get(0))?;
                let mut detail = json!({ "user_id": user_id, "sign_in_before": old_status });
                match action.as_str() {
                    "revoke" | "restore" => {
                        // Companies this person is in where the caller is not an active Owner.
                        let others: Vec<String> = {
                            let mut stmt = tx.prepare(
                                "SELECT w.name FROM workspace_member m JOIN workspace w ON w.id = m.workspace_id
                                 WHERE m.user_id = ?1 AND m.status = 'active' AND m.workspace_id <> ?2
                                   AND NOT EXISTS (
                                     SELECT 1 FROM workspace_member o JOIN role r ON r.id = o.role_id
                                     WHERE o.workspace_id = m.workspace_id AND o.user_id = ?3 AND o.status = 'active' AND r.code = 'owner')
                                 ORDER BY w.name",
                            )?;
                            stmt.query_map(params![user_id, ctx.workspace_id, ctx.auth.user_id], |r| r.get(0))?
                                .collect::<Result<_, _>>()?
                        };
                        if !others.is_empty() {
                            return Err(ApiError::Denied(
                                "owner_only",
                                format!(
                                    "this person also works in {}, where you are not the Owner, so you cannot change their sign-in. Use Delete person to take them out of this business instead",
                                    others.join(", ")
                                ),
                            ));
                        }
                        let st = if action == "revoke" { "disabled" } else { "active" };
                        tx.execute("UPDATE app_user SET status = ?1, updated_at = ?2 WHERE id = ?3", params![st, now, user_id])?;
                        if action == "revoke" {
                            tx.execute("UPDATE device_session SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL", params![now, user_id])?;
                        }
                        detail["sign_in_after"] = json!(st);
                    }
                    _ => {
                        tx.execute(
                            "UPDATE workspace_member SET status = 'removed', hidden_at = ?1 WHERE id = ?2",
                            params![now, member_id],
                        )?;
                        let devices = detach_member_devices(tx, &ctx, &user_id, now)?;
                        tx.execute(
                            "UPDATE device_attachment SET hidden_at = ?1 WHERE workspace_id = ?2 AND user_id = ?3 AND hidden_at IS NULL",
                            params![now, ctx.workspace_id, user_id],
                        )?;
                        detail["devices_detached"] = json!(devices);
                    }
                }
                ctx.audit(tx, &format!("member.{action}"), "workspace_member", Some(&member_id), detail)?;
                Ok(ok())
            })
        })
        .await
}

pub async fn list_roles(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("roles", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT id, code, name, description, is_system, version FROM role WHERE workspace_id = ?1 AND deleted_at IS NULL ORDER BY rowid",
                )?;
                let roles: Vec<(String, Value)> = stmt
                    .query_map([&ctx.workspace_id], |r| {
                        let id: String = r.get(0)?;
                        Ok((id.clone(), json!({ "id": id, "code": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?,
                                               "description": r.get::<_, Option<String>>(3)?, "is_system": r.get::<_, i64>(4)? == 1,
                                               "version": r.get::<_, i64>(5)? })))
                    })?
                    .collect::<Result<_, _>>()?;
                let mut perm_stmt = c.prepare("SELECT module, action, scope FROM role_permission WHERE role_id = ?1 ORDER BY module, action")?;
                let mut out = Vec::new();
                for (id, mut role) in roles {
                    let perms = perm_stmt
                        .query_map([&id], |r| Ok(json!({ "module": r.get::<_, String>(0)?, "action": r.get::<_, String>(1)?, "scope": r.get::<_, String>(2)? })))?
                        .collect::<Result<Vec<_>, _>>()?;
                    role["permissions"] = Value::Array(perms);
                    out.push(role);
                }
                Ok(Json(json!({ "roles": out })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct PermInput {
    pub module: String,
    pub action: String,
    pub scope: String,
}

#[derive(Deserialize)]
pub struct SetPermissions {
    pub version: i64,
    pub permissions: Vec<PermInput>,
}

pub async fn set_role_permissions(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, role_id)): Path<(String, String)>,
    Json(req): Json<SetPermissions>,
) -> ApiResult<Json<Value>> {
    ctx.require("roles", "manage")?;
    let mut set: HashMap<(String, String), Scope> = HashMap::new();
    for p in &req.permissions {
        if !is_valid(&p.module, &p.action) {
            return Err(ApiError::BadRequest(format!(
                "unknown permission: {}.{}",
                p.module, p.action
            )));
        }
        let scope = Scope::parse(&p.scope)
            .ok_or_else(|| ApiError::BadRequest(format!("unknown scope: {}", p.scope)))?;
        if ctx.role_code != "owner" && OWNER_ONLY.contains(&(p.module.as_str(), p.action.as_str()))
        {
            return Err(ApiError::Denied(
                "owner_only",
                format!("only the Owner can grant {}.{}", p.module, p.action),
            ));
        }
        set.insert((p.module.clone(), p.action.clone()), scope);
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let code: String = tx
                    .query_row("SELECT code FROM role WHERE id = ?1 AND workspace_id = ?2 AND deleted_at IS NULL", params![role_id, ctx.workspace_id], |r| r.get(0))
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                if code == "owner" {
                    return Err(ApiError::BadRequest("the Owner role always has every permission and cannot be edited".into()));
                }
                if code == role_code_of(&ctx) && ctx.role_code != "owner" {
                    return Err(ApiError::BadRequest("you cannot change the permissions of your own role".into()));
                }
                let n = tx.execute(
                    "UPDATE role SET updated_at = ?1, version = version + 1 WHERE id = ?2 AND version = ?3",
                    params![now_ms(), role_id, req.version],
                )?;
                if n == 0 {
                    return Err(ApiError::Conflict("someone else changed this role; reload and try again".into()));
                }
                tx.execute("DELETE FROM role_permission WHERE role_id = ?1", [&role_id])?;
                for ((m, a), sc) in &set {
                    tx.execute("INSERT INTO role_permission (role_id, module, action, scope) VALUES (?1, ?2, ?3, ?4)", params![role_id, m, a, sc.as_str()])?;
                }
                let mut list: Vec<String> = set.iter().map(|((m, a), sc)| format!("{m}.{a}:{}", sc.as_str())).collect();
                list.sort();
                ctx.audit(tx, "role.permissions_set", "role", Some(&role_id), json!({ "role": code, "permissions": list }))?;
                Ok(ok())
            })
        })
        .await
}

fn role_code_of(ctx: &WsCtx) -> String {
    ctx.role_code.clone()
}

/// The modules and actions a role can be granted, so screens never keep their own copy.
pub async fn permission_catalogue(ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("roles", "view")?;
    let modules: Vec<Value> = crate::perms::MODULES
        .iter()
        .map(|(m, acts)| json!({ "module": m, "actions": acts }))
        .collect();
    Ok(Json(
        json!({ "modules": modules, "scopes": ["own", "branch", "workspace"] }),
    ))
}

pub async fn my_permissions(ctx: WsCtx) -> Json<Value> {
    let perms: Vec<Value> = ctx
        .perms
        .list()
        .into_iter()
        .map(|(m, a, s)| json!({ "module": m, "action": a, "scope": s }))
        .collect();
    Json(json!({ "role_code": ctx.role_code, "branches": ctx.branches, "permissions": perms }))
}

/// Allowed default keys: workspace-scoped choices a person can save for themselves.
const DEFAULT_KEYS: &[&str] = &[
    "tally_company",
    "branch",
    "financial_year",
    "cash_account",
    "bank_account",
    "warehouse",
    "stock_location",
    "language",
    "table_density",
];

pub async fn get_defaults(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT key, value FROM user_default WHERE user_id = ?1 AND workspace_id = ?2",
                )?;
                let map: serde_json::Map<String, Value> = stmt
                    .query_map(params![ctx.auth.user_id, ctx.workspace_id], |r| {
                        Ok((r.get::<_, String>(0)?, Value::String(r.get(1)?)))
                    })?
                    .collect::<Result<_, _>>()?;
                Ok(Json(json!({ "defaults": map })))
            })
        })
        .await
}

pub async fn put_defaults(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(req): Json<HashMap<String, Option<String>>>,
) -> ApiResult<Json<Value>> {
    for k in req.keys() {
        if !DEFAULT_KEYS.contains(&k.as_str()) {
            return Err(ApiError::BadRequest(format!("unknown default: {k}")));
        }
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                for (k, v) in &req {
                    match v {
                        Some(v) => tx.execute(
                            "INSERT INTO user_default (user_id, workspace_id, key, value, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                             ON CONFLICT (user_id, workspace_id, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                            params![ctx.auth.user_id, ctx.workspace_id, k, v, now_ms()],
                        )?,
                        None => tx.execute(
                            "DELETE FROM user_default WHERE user_id = ?1 AND workspace_id = ?2 AND key = ?3",
                            params![ctx.auth.user_id, ctx.workspace_id, k],
                        )?,
                    };
                }
                Ok(ok())
            })
        })
        .await
}
