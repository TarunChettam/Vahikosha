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

fn new_pairing_code() -> String {
    let mut rng = rand::rngs::OsRng;
    let s: String = (0..10)
        .map(|_| CODE_ALPHABET[rng.gen_range(0..CODE_ALPHABET.len())] as char)
        .collect();
    format!("{}-{}", &s[..5], &s[5..])
}

fn code_hash(code: &str) -> String {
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
                     WHERE a.workspace_id = ?1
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
}

struct Att {
    device_id: String,
    user_id: String,
    status: String,
}

fn load_att(c: &Connection, ws: &str, id: &str, version: i64) -> ApiResult<Att> {
    let (device_id, user_id, status, v): (String, String, String, i64) = c
        .query_row(
            "SELECT device_id, user_id, status, version FROM device_attachment WHERE id = ?1 AND workspace_id = ?2",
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
fn end_sessions_if_unattached(c: &Connection, device_id: &str, user_id: &str) -> ApiResult<()> {
    let still: i64 = c.query_row(
        "SELECT count(*) FROM device_attachment WHERE device_id = ?1 AND user_id = ?2 AND status = 'active'",
        params![device_id, user_id],
        |r| r.get(0),
    )?;
    if still == 0 {
        revoke_device_sessions(c, device_id, Some(user_id))?;
    }
    // A device approved for nobody any more loses its certificates for reaching the office
    // from outside. If it is approved again, it gets a new one on the office Wi-Fi.
    let anyone: i64 = c.query_row(
        "SELECT count(*) FROM device_attachment WHERE device_id = ?1 AND status = 'active'",
        [device_id],
        |r| r.get(0),
    )?;
    if anyone == 0 {
        crate::devca::revoke_all(c, device_id, "device no longer approved")?;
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
        "approve" | "reject" | "transfer" | "reactivate" => ctx.require("devices", "approve")?,
        "revoke" | "detach" => ctx.require("devices", "manage")?,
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
                            // Revoking is a security step: the device cannot come in from outside
                            // again until it is back on the office Wi-Fi and signed in.
                            crate::devca::revoke_all(tx, &att.device_id, "revoked")?;
                        }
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
