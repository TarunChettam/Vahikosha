//! Device pairing and management.
//!
//! 1. Someone with devices.assign makes a one-time pairing code for a person (valid 10 minutes).
//! 2. The new device sends the code with its public key, signed with its private key.
//!    It becomes a *pending* attachment.
//! 3. Someone with devices.approve (the Owner by default) approves or rejects it.
//! 4. Revoke, detach, transfer and reactivate are recorded; old attachments are never deleted.

use axum::Json;
use axum::extract::{Path, State};
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::audit::{self, AuditEntry};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::{DeviceInfo, device_event, upsert_device};
use crate::auth::{
    pair_message, parse_public_key, revoke_device_sessions, sha256_hex, verify_device_signature,
};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::ws::WsCtx;

pub const PAIRING_CODE_MS: i64 = 10 * 60_000;
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";

pub(crate) fn new_pairing_code() -> String {
    let mut rng = rand::rngs::OsRng;
    let s: String = (0..10)
        .map(|_| CODE_ALPHABET[rng.gen_range(0..CODE_ALPHABET.len())] as char)
        .collect();
    format!("{}-{}", &s[..5], &s[5..])
}

pub(crate) fn code_hash(code: &str) -> String {
    let norm: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    sha256_hex(norm.as_bytes())
}

#[derive(Deserialize)]
pub struct NewPairingCode {
    pub user_id: String,
}

pub async fn create_pairing_code(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(req): Json<NewPairingCode>,
) -> ApiResult<Json<Value>> {
    ctx.require("devices", "assign")?;
    let fp = state.0.cert_fingerprint.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let member: i64 = tx.query_row(
                    "SELECT count(*) FROM workspace_member WHERE workspace_id = ?1 AND user_id = ?2 AND status = 'active'",
                    params![ctx.workspace_id, req.user_id],
                    |r| r.get(0),
                )?;
                if member == 0 {
                    return Err(ApiError::BadRequest("that person is not an active member of this business".into()));
                }
                let code = new_pairing_code();
                let (id, now) = (new_id(), now_ms());
                let expires = now + PAIRING_CODE_MS;
                tx.execute(
                    "INSERT INTO pairing_code (id, workspace_id, user_id, code_hash, created_by, created_at, expires_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![id, ctx.workspace_id, req.user_id, code_hash(&code), ctx.auth.user_id, now, expires],
                )?;
                ctx.audit(tx, "device.pairing_code_created", "pairing_code", Some(&id), json!({ "for_user": req.user_id }))?;
                // The QR payload carries the code and the server certificate fingerprint the device must pin.
                Ok(Json(json!({
                    "code": code,
                    "expires_at": expires,
                    "qr_payload": { "v": 1, "code": code, "cert_sha256": fp, "hosts": crate::net::lan_hosts(), "port": crate::net::LAN_PORT },
                })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct PairRequest {
    pub code: String,
    pub device: DeviceInfo,
    /// Signature over "vahikosha-pair-v1:<CODE>:<public_key>".
    pub signature: String,
}

pub async fn pair(
    State(state): State<AppState>,
    Json(req): Json<PairRequest>,
) -> ApiResult<Json<Value>> {
    req.device.validate()?;
    let (pk, _) = parse_public_key(&req.device.public_key)?;
    let norm_code: String = req
        .code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_uppercase();
    let display_code = if norm_code.len() == 10 {
        format!("{}-{}", &norm_code[..5], &norm_code[5..])
    } else {
        norm_code.clone()
    };
    if !verify_device_signature(
        &pk,
        &pair_message(&display_code, &req.device.public_key),
        &req.signature,
    ) {
        return Err(ApiError::BadRequest("device signature is not valid".into()));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                let row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT id, workspace_id, user_id FROM pairing_code WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
                        params![code_hash(&req.code), now],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let (code_id, ws, user_id) =
                    row.ok_or_else(|| ApiError::Denied("invalid_pairing_code", "the pairing code is wrong, used or expired".into()))?;
                let device_id = upsert_device(tx, &req.device, &pk)?;
                let live: i64 = tx.query_row(
                    "SELECT count(*) FROM device_attachment WHERE device_id = ?1 AND workspace_id = ?2 AND status IN ('pending','active')",
                    params![device_id, ws],
                    |r| r.get(0),
                )?;
                if live > 0 {
                    return Err(ApiError::Conflict("this device is already attached or waiting for approval in this business".into()));
                }
                let att_id = new_id();
                tx.execute(
                    "INSERT INTO device_attachment (id, device_id, workspace_id, user_id, status, requested_at) VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
                    params![att_id, device_id, ws, user_id, now],
                )?;
                tx.execute("UPDATE pairing_code SET used_at = ?1, used_by_device = ?2 WHERE id = ?3", params![now, device_id, code_id])?;
                device_event(tx, &device_id, Some(&ws), "pair_requested", Some(&user_id), json!({ "attachment_id": att_id }))?;
                audit::append(
                    tx,
                    &AuditEntry {
                        workspace_id: Some(&ws),
                        actor_device_id: Some(&device_id),
                        action: "device.pair_requested",
                        entity_type: "device_attachment",
                        entity_id: Some(&att_id),
                        detail: json!({ "device": req.device.name.trim(), "platform": req.device.platform, "for_user": user_id }),
                        ..Default::default()
                    },
                )?;
                let ws_name: String = tx.query_row("SELECT name FROM workspace WHERE id = ?1", [&ws], |r| r.get(0))?;
                Ok(Json(json!({ "device_id": device_id, "attachment_id": att_id, "status": "pending", "workspace_name": ws_name })))
            })
        })
        .await
}

pub async fn list_devices(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("devices", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT a.id, a.status, a.requested_at, a.activated_at, a.ended_at, a.decision_note, a.version,
                            d.id, d.name, d.platform, d.os_version, d.app_version, d.security_status, d.registered_at,
                            d.last_seen_at, d.last_sync_at, u.id, u.display_name
                     FROM device_attachment a JOIN device d ON d.id = a.device_id JOIN app_user u ON u.id = a.user_id
                     WHERE a.workspace_id = ?1 AND a.hidden_at IS NULL
                     ORDER BY CASE a.status WHEN 'pending' THEN 0 WHEN 'active' THEN 1 ELSE 2 END, a.requested_at DESC",
                )?;
                let rows = stmt
                    .query_map([&ctx.workspace_id], |r| {
                        Ok(json!({
                            "attachment_id": r.get::<_, String>(0)?, "status": r.get::<_, String>(1)?,
                            "requested_at": r.get::<_, i64>(2)?, "activated_at": r.get::<_, Option<i64>>(3)?,
                            "ended_at": r.get::<_, Option<i64>>(4)?, "note": r.get::<_, Option<String>>(5)?,
                            "version": r.get::<_, i64>(6)?,
                            "device": {
                                "id": r.get::<_, String>(7)?, "name": r.get::<_, String>(8)?, "platform": r.get::<_, String>(9)?,
                                "os_version": r.get::<_, Option<String>>(10)?, "app_version": r.get::<_, Option<String>>(11)?,
                                "security_status": r.get::<_, String>(12)?, "registered_at": r.get::<_, i64>(13)?,
                                "last_seen_at": r.get::<_, Option<i64>>(14)?, "last_sync_at": r.get::<_, Option<i64>>(15)?,
                            },
                            "user": { "id": r.get::<_, String>(16)?, "display_name": r.get::<_, String>(17)? },
                        }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                // For live devices: the person's other companies and the device's state there.
                let mut rows = rows;
                for r in rows.iter_mut() {
                    if !matches!(r["status"].as_str(), Some("active" | "pending")) {
                        continue;
                    }
                    let (dev, user) = (r["device"]["id"].as_str().unwrap_or_default().to_string(), r["user"]["id"].as_str().unwrap_or_default().to_string());
                    let list = siblings(c, &ctx.workspace_id, &dev, &user, &ctx.auth.user_id)?;
                    r["companies"] = Value::Array(list.iter().map(sibling_json).collect());
                }
                Ok(Json(json!({ "attachments": rows })))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct AttachmentActionBody {
    pub version: i64,
    pub note: Option<String>,
    /// For "transfer": the person the device moves to.
    pub user_id: Option<String>,
    /// For "approve" and "allow-in": the other companies of the same organisation the device is
    /// also allowed in (its person must already be a member there).
    pub workspace_ids: Option<Vec<String>>,
}

/// Another business of the same organisation where the device's person is an active member: the
/// device's state there, and whether the person approving may allow the device there.
struct Sibling {
    id: String,
    name: String,
    status: Option<String>,
    can_allow: bool,
}

fn siblings(c: &Connection, ws: &str, device_id: &str, user_id: &str, approver: &str) -> ApiResult<Vec<Sibling>> {
    let mut stmt = c.prepare(
        "SELECT w.id, w.name,
                (SELECT a.status FROM device_attachment a
                  WHERE a.device_id = ?2 AND a.workspace_id = w.id AND a.user_id = ?3 AND a.status IN ('active', 'pending')
                  ORDER BY a.status = 'active' DESC LIMIT 1),
                EXISTS (SELECT 1 FROM workspace_member am JOIN role_permission p ON p.role_id = am.role_id
                         WHERE am.workspace_id = w.id AND am.user_id = ?4 AND am.status = 'active'
                           AND p.module = 'devices' AND p.action = 'approve')
         FROM workspace w
         JOIN workspace_member m ON m.workspace_id = w.id AND m.user_id = ?3 AND m.status = 'active'
         WHERE w.organisation_id = (SELECT organisation_id FROM workspace WHERE id = ?1)
           AND w.id <> ?1 AND w.deleted_at IS NULL
         ORDER BY w.name COLLATE NOCASE",
    )?;
    let rows = stmt
        .query_map(params![ws, device_id, user_id, approver], |r| {
            Ok(Sibling { id: r.get(0)?, name: r.get(1)?, status: r.get(2)?, can_allow: r.get(3)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn sibling_json(s: &Sibling) -> Value {
    json!({ "id": s.id, "name": s.name, "status": s.status.as_deref().unwrap_or("none"), "can_allow": s.can_allow })
}

/// Allow a device that is approved in this business in other companies of the same organisation
/// as well (Tarun, 9 Dec 2026: a device approved in one company could not see the others, so
/// "All companies together" stayed hidden on it). Each company needs the approver's own
/// devices.approve there; each is recorded in that company's device history and audit log.
fn allow_in(c: &Connection, ctx: &WsCtx, att: &Att, targets: &[String], note: Option<&str>) -> ApiResult<Vec<String>> {
    let list = siblings(c, &ctx.workspace_id, &att.device_id, &att.user_id, &ctx.auth.user_id)?;
    let now = now_ms();
    let me = ctx.auth.user_id.as_str();
    let mut done = Vec::new();
    for t in targets {
        let s = list.iter().find(|s| &s.id == t).ok_or_else(|| {
            ApiError::BadRequest("that company is not part of this group, or the person is not a member there".into())
        })?;
        if !s.can_allow {
            return Err(ApiError::Forbidden);
        }
        let note = note.unwrap_or("Allowed in all companies");
        let att_id = match s.status.as_deref() {
            Some("active") => continue,
            Some(_) => {
                let id: String = c.query_row(
                    "SELECT id FROM device_attachment WHERE device_id = ?1 AND workspace_id = ?2 AND user_id = ?3 AND status = 'pending'",
                    params![att.device_id, s.id, att.user_id],
                    |r| r.get(0),
                )?;
                c.execute(
                    "UPDATE device_attachment SET status = 'active', decided_at = ?1, decided_by = ?2, decision_note = ?3,
                            activated_at = ?1, version = version + 1 WHERE id = ?4",
                    params![now, me, note, id],
                )?;
                id
            }
            None => {
                let id = new_id();
                c.execute(
                    "INSERT INTO device_attachment (id, device_id, workspace_id, user_id, status, requested_at, decided_at, decided_by, decision_note, activated_at)
                     VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5, ?6, ?7, ?5)",
                    params![id, att.device_id, s.id, att.user_id, now, me, note],
                )?;
                id
            }
        };
        let detail = json!({ "attachment_id": att_id, "device_id": att.device_id, "from_company": ctx.workspace_id, "note": note });
        device_event(c, &att.device_id, Some(&s.id), "approve", Some(me), detail.clone())?;
        audit::append(
            c,
            &AuditEntry {
                workspace_id: Some(&s.id),
                actor_user_id: Some(me),
                actor_device_id: Some(&ctx.auth.device_id),
                action: "device.approve",
                entity_type: "device_attachment",
                entity_id: Some(&att_id),
                detail,
            },
        )?;
        done.push(s.id.clone());
    }
    Ok(done)
}

/// The device being used now, in this business: its attachment, and the person's other companies
/// with this device's state there, so the app can offer "Allow this device in all my companies".
pub async fn this_device(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (id, version): (String, i64) = c.query_row(
                    "SELECT id, version FROM device_attachment WHERE device_id = ?1 AND workspace_id = ?2 AND user_id = ?3 AND status = 'active'",
                    params![ctx.auth.device_id, ctx.workspace_id, ctx.auth.user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let can_approve_here = ctx.perms.allows("devices", "approve");
                let list = siblings(c, &ctx.workspace_id, &ctx.auth.device_id, &ctx.auth.user_id, &ctx.auth.user_id)?;
                let companies: Vec<Value> = list
                    .iter()
                    .map(|s| {
                        let mut v = sibling_json(s);
                        v["can_allow"] = json!(s.can_allow && can_approve_here);
                        v
                    })
                    .collect();
                Ok::<_, ApiError>(Json(json!({ "attachment_id": id, "version": version, "companies": companies })))
            })
        })
        .await
}

struct Att {
    device_id: String,
    user_id: String,
    status: String,
}

fn load_att(c: &Connection, ws: &str, id: &str, version: i64) -> ApiResult<Att> {
    let (device_id, user_id, status, v): (String, String, String, i64) = c
        .query_row(
            "SELECT device_id, user_id, status, version FROM device_attachment WHERE id = ?1 AND workspace_id = ?2 AND hidden_at IS NULL",
            params![id, ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or(ApiError::NotFound)?;
    if v != version {
        return Err(ApiError::Conflict(
            "someone else changed this device; reload and try again".into(),
        ));
    }
    Ok(Att {
        device_id,
        user_id,
        status,
    })
}

/// Revoke this person's sessions on the device unless the device is still active for them in another business.
pub(crate) fn end_sessions_if_unattached(c: &Connection, device_id: &str, user_id: &str) -> ApiResult<()> {
    let still: i64 = c.query_row(
        "SELECT count(*) FROM device_attachment WHERE device_id = ?1 AND user_id = ?2 AND status = 'active'",
        params![device_id, user_id],
        |r| r.get(0),
    )?;
    if still == 0 {
        revoke_device_sessions(c, device_id, Some(user_id))?;
    }
    Ok(())
}

pub async fn attachment_action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, att_id, action)): Path<(String, String, String)>,
    Json(body): Json<AttachmentActionBody>,
) -> ApiResult<Json<Value>> {
    match action.as_str() {
        "approve" | "reject" | "transfer" | "reactivate" | "allow-in" => ctx.require("devices", "approve")?,
        "revoke" | "detach" | "delete" => ctx.require("devices", "manage")?,
        _ => return Err(ApiError::NotFound),
    };
    state
        .db(move |s| {
            s.store.write(|tx| {
                let att = load_att(tx, &ctx.workspace_id, &att_id, body.version)?;
                let now = now_ms();
                let me = ctx.auth.user_id.as_str();
                let note = body.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
                let mut result = json!({ "attachment_id": att_id });
                match action.as_str() {
                    "approve" | "reject" => {
                        if att.status != "pending" {
                            return Err(ApiError::Conflict(format!("only a pending device can be approved or rejected (it is {})", att.status)));
                        }
                        let new_status = if action == "approve" { "active" } else { "rejected" };
                        tx.execute(
                            "UPDATE device_attachment SET status = ?1, decided_at = ?2, decided_by = ?3, decision_note = ?4,
                                    activated_at = CASE WHEN ?1 = 'active' THEN ?2 END,
                                    ended_at = CASE WHEN ?1 = 'rejected' THEN ?2 END, version = version + 1
                             WHERE id = ?5",
                            params![new_status, now, me, note, att_id],
                        )?;
                        if action == "approve"
                            && let Some(t) = body.workspace_ids.as_deref()
                        {
                            result["allowed_in"] = json!(allow_in(tx, &ctx, &att, t, None)?);
                        }
                    }
                    "allow-in" => {
                        if att.status != "active" {
                            return Err(ApiError::Conflict("approve the device in this company first".into()));
                        }
                        let t = body.workspace_ids.as_deref().unwrap_or_default();
                        let done = allow_in(tx, &ctx, &att, t, note)?;
                        // Recorded in each company it was allowed in; nothing changes here.
                        return Ok(Json(json!({ "attachment_id": att_id, "allowed_in": done })));
                    }
                    "revoke" | "detach" => {
                        if !matches!(att.status.as_str(), "active" | "pending") {
                            return Err(ApiError::Conflict(format!("this device is already {}", att.status)));
                        }
                        if att.device_id == ctx.auth.device_id && att.user_id == ctx.auth.user_id {
                            return Err(ApiError::BadRequest("you cannot revoke or detach the device you are using".into()));
                        }
                        let new_status = if action == "revoke" { "revoked" } else { "detached" };
                        tx.execute(
                            "UPDATE device_attachment SET status = ?1, ended_at = ?2, decided_by = ?3, decision_note = ?4, version = version + 1 WHERE id = ?5",
                            params![new_status, now, me, note, att_id],
                        )?;
                        end_sessions_if_unattached(tx, &att.device_id, &att.user_id)?;
                        if action == "revoke" {
                            tx.execute("UPDATE device SET security_status = 'warning' WHERE id = ?1", [&att.device_id])?;
                        }
                    }
                    "delete" => {
                        // Takes the device off this company's list. A live device is detached first,
                        // so it is signed out; the rows stay for the audit log and history.
                        if att.device_id == ctx.auth.device_id && att.user_id == ctx.auth.user_id {
                            return Err(ApiError::BadRequest("you cannot delete the device you are using".into()));
                        }
                        if matches!(att.status.as_str(), "active" | "pending") {
                            // A device never approved is recorded as rejected, a live one as detached.
                            let ended = if att.status == "pending" { "rejected" } else { "detached" };
                            tx.execute(
                                "UPDATE device_attachment SET status = ?1, ended_at = ?2, decided_by = ?3, decision_note = ?4 WHERE id = ?5",
                                params![ended, now, me, note, att_id],
                            )?;
                            end_sessions_if_unattached(tx, &att.device_id, &att.user_id)?;
                        }
                        // Earlier ended rows of the same device here go too, so it leaves the list.
                        tx.execute(
                            "UPDATE device_attachment SET hidden_at = ?1, version = version + 1
                             WHERE device_id = ?2 AND workspace_id = ?3 AND hidden_at IS NULL AND status NOT IN ('pending','active')",
                            params![now, att.device_id, ctx.workspace_id],
                        )?;
                    }
                    "transfer" => {
                        if att.status != "active" {
                            return Err(ApiError::Conflict("only an active device can be transferred".into()));
                        }
                        let to = body.user_id.as_deref().ok_or_else(|| ApiError::BadRequest("user_id of the new person is required".into()))?;
                        if to == att.user_id {
                            return Err(ApiError::BadRequest("the device is already assigned to that person".into()));
                        }
                        let member: i64 = tx.query_row(
                            "SELECT count(*) FROM workspace_member WHERE workspace_id = ?1 AND user_id = ?2 AND status = 'active'",
                            params![ctx.workspace_id, to],
                            |r| r.get(0),
                        )?;
                        if member == 0 {
                            return Err(ApiError::BadRequest("that person is not an active member of this business".into()));
                        }
                        let new_att = new_id();
                        tx.execute(
                            "UPDATE device_attachment SET status = 'replaced', ended_at = ?1, decided_by = ?2, decision_note = ?3, version = version + 1 WHERE id = ?4",
                            params![now, me, note, att_id],
                        )?;
                        tx.execute(
                            "INSERT INTO device_attachment (id, device_id, workspace_id, user_id, status, requested_at, decided_at, decided_by, decision_note, activated_at)
                             VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5, ?6, ?7, ?5)",
                            params![new_att, att.device_id, ctx.workspace_id, to, now, me, note.unwrap_or("Transferred")],
                        )?;
                        tx.execute("UPDATE device_attachment SET replaced_by_attachment_id = ?1 WHERE id = ?2", params![new_att, att_id])?;
                        end_sessions_if_unattached(tx, &att.device_id, &att.user_id)?;
                        result["new_attachment_id"] = json!(new_att);
                    }
                    "reactivate" => {
                        if !matches!(att.status.as_str(), "revoked" | "detached" | "rejected") {
                            return Err(ApiError::Conflict(format!("a {} device cannot be reactivated", att.status)));
                        }
                        let live: i64 = tx.query_row(
                            "SELECT count(*) FROM device_attachment WHERE device_id = ?1 AND workspace_id = ?2 AND status IN ('pending','active')",
                            params![att.device_id, ctx.workspace_id],
                            |r| r.get(0),
                        )?;
                        if live > 0 {
                            return Err(ApiError::Conflict("this device already has a live attachment in this business".into()));
                        }
                        let new_att = new_id();
                        tx.execute(
                            "INSERT INTO device_attachment (id, device_id, workspace_id, user_id, status, requested_at, decided_at, decided_by, decision_note, activated_at)
                             VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5, ?6, ?7, ?5)",
                            params![new_att, att.device_id, ctx.workspace_id, att.user_id, now, me, note.unwrap_or("Reactivated")],
                        )?;
                        tx.execute("UPDATE device SET security_status = 'ok' WHERE id = ?1", [&att.device_id])?;
                        result["new_attachment_id"] = json!(new_att);
                    }
                    _ => unreachable!(),
                }
                device_event(tx, &att.device_id, Some(&ctx.workspace_id), &action, Some(me), json!({ "attachment_id": att_id, "note": note, "to_user": body.user_id }))?;
                ctx.audit(tx, &format!("device.{action}"), "device_attachment", Some(&att_id), json!({ "device_id": att.device_id, "note": note, "to_user": body.user_id }))?;
                Ok(Json(result))
            })
        })
        .await
}

pub async fn device_history(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, device_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("devices", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT e.kind, e.at, u.display_name, e.detail FROM device_event e LEFT JOIN app_user u ON u.id = e.actor_user_id
                     WHERE e.device_id = ?1 AND e.workspace_id = ?2 ORDER BY e.at DESC",
                )?;
                let rows = stmt
                    .query_map(params![device_id, ctx.workspace_id], |r| {
                        Ok(json!({ "kind": r.get::<_, String>(0)?, "at": r.get::<_, i64>(1)?, "by": r.get::<_, Option<String>>(2)?,
                                   "detail": serde_json::from_str::<Value>(&r.get::<_, String>(3)?).unwrap_or(Value::Null) }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                if rows.is_empty() {
                    return Err(ApiError::NotFound);
                }
                Ok(Json(json!({ "events": rows })))
            })
        })
        .await
}
