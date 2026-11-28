//! Phone sync endpoints: push changes, pull what changed, conflicts, files in pieces, and
//! visit notes for the office.
//!
//! Visit notes use the parties permissions: parties.create to add, parties.edit to change
//! (own notes only with "own" scope), parties.view to see them (own, branch or all).
//! Parties and stock items reach phones with parties.view and inventory.view.

use std::io::{Seek, SeekFrom, Write};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vk_store::clock::now_ms;

use crate::error::{ApiError, ApiResult};
use crate::keys::{derive_subkey, open, seal};
use crate::perms::Scope;
use crate::state::AppState;
use crate::sync::{self, Actor, ENTITY_ITEM, ENTITY_PARTY, ENTITY_VISIT, Op};
use crate::ws::WsCtx;

pub const MAX_OPS: usize = 200;
pub const PIECE_MAX: usize = 512 * 1024;
const MIMES: &[&str] = &["image/jpeg", "image/png", "image/webp", "application/pdf"];

#[derive(Deserialize)]
pub struct PushBody {
    ops: Vec<Op>,
}

/// Apply a batch of phone changes, each exactly once and each in its own transaction, in
/// the order given. One bad change does not hold back the rest.
pub async fn push(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<PushBody>,
) -> ApiResult<Json<Value>> {
    if b.ops.len() > MAX_OPS {
        return Err(ApiError::BadRequest(format!(
            "send at most {MAX_OPS} changes at a time"
        )));
    }
    let can_create = ctx.require("parties", "create").is_ok();
    let edit_any = ctx.require("parties", "edit").ok().map(|s| s != Scope::Own);
    state
        .db(move |s| {
            let actor = Actor {
                ws: &ctx.workspace_id,
                user_id: &ctx.auth.user_id,
                device_id: &ctx.auth.device_id,
                can_create,
                edit_any,
            };
            let mut results = Vec::with_capacity(b.ops.len());
            let mut applied = 0i64;
            for op in &b.ops {
                let r = s.store.write(|tx| sync::apply(tx, &actor, op, now_ms()));
                match r {
                    Ok(v) => {
                        if v.get("repeat").is_none() && v["status"] != "rejected" {
                            applied += 1;
                        }
                        results.push(v);
                    }
                    Err(ApiError::BadRequest(m)) => {
                        results.push(json!({ "op_id": op.op_id, "status": "rejected", "error": "invalid", "message": m }))
                    }
                    Err(e) => return Err(e),
                }
            }
            s.store.write(|tx| {
                tx.execute(
                    "INSERT INTO sync_device_state (workspace_id, device_id, user_id, last_push_at, ops_applied)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (workspace_id, device_id) DO UPDATE SET user_id = ?3, last_push_at = ?4, ops_applied = ops_applied + ?5",
                    params![ctx.workspace_id, ctx.auth.device_id, ctx.auth.user_id, now_ms(), applied],
                )?;
                Ok::<_, ApiError>(())
            })?;
            Ok(Json(json!({ "results": results })))
        })
        .await
}

#[derive(Deserialize)]
pub struct PullQuery {
    #[serde(default)]
    cursor: i64,
    limit: Option<i64>,
}

/// SQL condition (and its JSON parameter) for which visit notes this member may see.
fn visit_filter(ctx: &WsCtx) -> Option<(&'static str, String)> {
    let scope = ctx.require("parties", "view").ok()?;
    Some(match scope {
        Scope::Workspace => ("1", String::new()),
        Scope::Branch if ctx.branches.is_empty() => ("1", String::new()),
        Scope::Branch => (
            "(owner_user_id = ?3 OR owner_user_id IN (SELECT m.user_id FROM workspace_member m
                JOIN member_branch b ON b.member_id = m.id
                WHERE m.workspace_id = ?1 AND b.branch_id IN (SELECT value FROM json_each(?4))))",
            serde_json::to_string(&ctx.branches).unwrap_or_default(),
        ),
        Scope::Own => ("owner_user_id = ?3", String::new()),
    })
}

/// Everything that changed after `cursor`, oldest first. Keep calling with the returned
/// cursor until `more` is false.
pub async fn pull(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<PullQuery>,
) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    let parties = ctx.require("parties", "view").is_ok();
    let items = ctx.require("inventory", "view").is_ok();
    let visit = visit_filter(&ctx);
    state
        .db(move |s| {
            let (changes, last, top) = s.store.read(|c| {
                let visit_cond = visit.as_ref().map(|v| v.0).unwrap_or("0");
                let sql = format!(
                    "SELECT seq, entity, entity_id, op, body FROM sync_change
                     WHERE workspace_id = ?1 AND seq > ?2 AND (
                        (entity = '{ENTITY_PARTY}' AND {p}) OR (entity = '{ENTITY_ITEM}' AND {i})
                        OR (entity = '{ENTITY_VISIT}' AND {visit_cond}))
                     ORDER BY seq LIMIT ?5",
                    p = if parties { "1" } else { "0" },
                    i = if items { "1" } else { "0" },
                );
                let branches = visit.as_ref().map(|v| v.1.clone()).unwrap_or_default();
                let rows: Vec<(i64, Value)> = c
                    .prepare(&sql)?
                    .query_map(params![ctx.workspace_id, q.cursor, ctx.auth.user_id, branches, limit], |r| {
                        let body: Option<String> = r.get(4)?;
                        Ok((
                            r.get::<_, i64>(0)?,
                            json!({
                                "seq": r.get::<_, i64>(0)?, "entity": r.get::<_, String>(1)?, "id": r.get::<_, String>(2)?,
                                "op": r.get::<_, String>(3)?,
                                "body": body.and_then(|b| serde_json::from_str::<Value>(&b).ok()),
                            }),
                        ))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let top: i64 = c.query_row(
                    "SELECT IFNULL(MAX(seq), 0) FROM sync_change WHERE workspace_id = ?1",
                    [&ctx.workspace_id],
                    |r| r.get(0),
                )?;
                let last = rows.last().map(|r| r.0);
                Ok::<_, ApiError>((rows.into_iter().map(|r| r.1).collect::<Vec<_>>(), last, top))
            })?;
            let more = changes.len() as i64 == limit;
            // With nothing more to read, jump to the top so records this person cannot see
            // are not scanned again next time.
            let cursor = if more { last.unwrap_or(q.cursor) } else { top.max(q.cursor) };
            s.store.write(|tx| {
                tx.execute(
                    "INSERT INTO sync_device_state (workspace_id, device_id, user_id, last_pull_at, last_cursor)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (workspace_id, device_id) DO UPDATE SET user_id = ?3, last_pull_at = ?4, last_cursor = ?5",
                    params![ctx.workspace_id, ctx.auth.device_id, ctx.auth.user_id, now_ms(), cursor],
                )?;
                Ok::<_, ApiError>(())
            })?;
            Ok(Json(json!({ "changes": changes, "cursor": cursor, "more": more, "server_time": now_ms() })))
        })
        .await
}

// ---------------------------------------------------------------------------------------
// Conflicts

#[derive(Deserialize)]
pub struct ConflictQuery {
    #[serde(default)]
    all: bool,
}

pub async fn list_conflicts(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<ConflictQuery>,
) -> ApiResult<Json<Value>> {
    let scope = ctx.require("parties", "edit")?;
    state
        .db(move |s| {
            let rows = s.store.read(|c| {
                c.prepare(
                    "SELECT k.id, k.entity, k.entity_id, k.field, k.base_value, k.server_value, k.device_value, k.created_at,
                            k.resolved_at, k.resolution, IFNULL(u.display_name, ''), IFNULL(v.party_name, ''), IFNULL(r.display_name, '')
                     FROM sync_conflict k
                     LEFT JOIN app_user u ON u.id = k.user_id
                     LEFT JOIN app_user r ON r.id = k.resolved_by
                     LEFT JOIN visit_note v ON v.workspace_id = k.workspace_id AND v.id = k.entity_id
                     WHERE k.workspace_id = ?1 AND (?2 OR k.resolved_at IS NULL) AND (?3 OR k.owner_user_id = ?4 OR k.user_id = ?4)
                     ORDER BY k.created_at DESC LIMIT 500",
                )?
                .query_map(params![ctx.workspace_id, q.all, scope != Scope::Own, ctx.auth.user_id], |r| {
                    let parse = |s: Option<String>| s.and_then(|t| serde_json::from_str::<Value>(&t).ok().or(Some(Value::String(t))));
                    Ok(json!({
                        "id": r.get::<_, String>(0)?, "entity": r.get::<_, String>(1)?, "entity_id": r.get::<_, String>(2)?,
                        "field": r.get::<_, String>(3)?, "base_value": parse(r.get(4)?), "server_value": parse(r.get(5)?),
                        "device_value": parse(r.get(6)?), "created_at": r.get::<_, i64>(7)?,
                        "resolved_at": r.get::<_, Option<i64>>(8)?, "resolution": r.get::<_, Option<String>>(9)?,
                        "by": r.get::<_, String>(10)?, "party_name": r.get::<_, String>(11)?, "resolved_by": r.get::<_, String>(12)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })?;
            Ok(Json(json!({ "conflicts": rows })))
        })
        .await
}

#[derive(Deserialize)]
pub struct ResolveBody {
    /// "server" keeps the office value; "device" uses the phone's value.
    keep: String,
}

pub async fn resolve_conflict(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_, id)): Path<(String, String)>,
    Json(b): Json<ResolveBody>,
) -> ApiResult<Json<Value>> {
    let scope = ctx.require("parties", "edit")?;
    if b.keep != "server" && b.keep != "device" {
        return Err(ApiError::BadRequest("keep must be server or device".into()));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let row: Option<(Option<i64>, Option<String>, String)> = tx
                    .query_row(
                        "SELECT resolved_at, owner_user_id, user_id FROM sync_conflict WHERE workspace_id = ?1 AND id = ?2",
                        params![ctx.workspace_id, id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let (resolved, owner, by) = row.ok_or(ApiError::NotFound)?;
                if scope == Scope::Own && owner.as_deref() != Some(&ctx.auth.user_id) && by != ctx.auth.user_id {
                    return Err(ApiError::Forbidden);
                }
                if resolved.is_some() {
                    return Err(ApiError::Conflict("this conflict was already resolved".into()));
                }
                let now = now_ms();
                if b.keep == "device" {
                    sync::resolve_with_device(tx, &ctx.workspace_id, &id, &ctx.auth.user_id, now)?;
                }
                tx.execute(
                    "UPDATE sync_conflict SET resolved_at = ?3, resolved_by = ?4, resolution = ?5 WHERE workspace_id = ?1 AND id = ?2",
                    params![ctx.workspace_id, id, now, ctx.auth.user_id, if b.keep == "device" { "used_device" } else { "kept_server" }],
                )?;
                ctx.audit(tx, "sync.conflict_resolved", "sync_conflict", Some(&id), json!({ "keep": b.keep }))?;
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await
}

// ---------------------------------------------------------------------------------------
// Files in pieces

#[derive(Deserialize)]
pub struct FileBody {
    id: String,
    sha256: String,
    size: i64,
    mime: String,
}

fn file_json(c: &Connection, ws: &str, id: &str) -> ApiResult<Value> {
    c.query_row(
        "SELECT id, sha256, size, mime, received, status FROM sync_file WHERE workspace_id = ?1 AND id = ?2",
        params![ws, id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?, "sha256": r.get::<_, String>(1)?, "size": r.get::<_, i64>(2)?,
                "mime": r.get::<_, String>(3)?, "received": r.get::<_, i64>(4)?, "status": r.get::<_, String>(5)?,
                "piece_max": PIECE_MAX,
            }))
        },
    )
    .optional()?
    .ok_or(ApiError::NotFound)
}

fn files_key(s: &crate::state::Inner) -> [u8; 32] {
    derive_subkey(&s.db_key, "phone-files-v1")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn file_path(s: &crate::state::Inner, ws: &str, id: &str, complete: bool) -> std::path::PathBuf {
    s.data_dir.join("files").join(ws).join(if complete {
        id.to_string()
    } else {
        format!("{id}.part")
    })
}

/// Announce a file before sending it. Repeating the same announcement is harmless and
/// returns how much has arrived, which is where the phone resumes.
pub async fn announce_file(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<FileBody>,
) -> ApiResult<Json<Value>> {
    if ctx.require("parties", "create").is_err() {
        ctx.require("parties", "edit")?;
    }
    if !valid_id(&b.id) {
        return Err(ApiError::BadRequest(
            "file id must be 1 to 64 letters, digits, - or _".into(),
        ));
    }
    let sha = b.sha256.to_ascii_lowercase();
    if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::BadRequest(
            "sha256 must be 64 hex characters".into(),
        ));
    }
    if !(1..=25 * 1024 * 1024).contains(&b.size) {
        return Err(ApiError::BadRequest(
            "files must be between 1 byte and 25 MB".into(),
        ));
    }
    if !MIMES.contains(&b.mime.as_str()) {
        return Err(ApiError::BadRequest(
            "only JPEG, PNG, WebP photos and PDF files can be sent".into(),
        ));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let existing: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT sha256, size FROM sync_file WHERE workspace_id = ?1 AND id = ?2",
                        params![ctx.workspace_id, b.id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match existing {
                    Some((old_sha, old_size)) if old_sha != sha || old_size != b.size => {
                        return Err(ApiError::Conflict("a different file was already sent with this id".into()));
                    }
                    Some(_) => {}
                    None => {
                        tx.execute(
                            "INSERT INTO sync_file (workspace_id, id, sha256, size, mime, created_by, device_id, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                            params![ctx.workspace_id, b.id, sha, b.size, b.mime, ctx.auth.user_id, ctx.auth.device_id, now_ms()],
                        )?;
                    }
                }
                Ok(Json(file_json(tx, &ctx.workspace_id, &b.id)?))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct PieceQuery {
    offset: i64,
}

/// Send the next piece of a file, starting exactly where the server's copy ends. A piece
/// that does not start there gets 409 with the server's position so the phone can resume.
pub async fn put_piece(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_, id)): Path<(String, String)>,
    Query(q): Query<PieceQuery>,
    body: Bytes,
) -> ApiResult<Response> {
    if ctx.require("parties", "create").is_err() {
        ctx.require("parties", "edit")?;
    }
    if !valid_id(&id) {
        return Err(ApiError::NotFound);
    }
    if body.is_empty() || body.len() > PIECE_MAX {
        return Err(ApiError::BadRequest(format!(
            "pieces must be 1 byte to {} KB",
            PIECE_MAX / 1024
        )));
    }
    state
        .db(move |s| {
            // One writer at a time keeps the file and its row in step.
            s.store.write(|tx| {
                let (sha, size, received, status, device): (String, i64, i64, String, String) = tx
                    .query_row(
                        "SELECT sha256, size, received, status, device_id FROM sync_file WHERE workspace_id = ?1 AND id = ?2",
                        params![ctx.workspace_id, id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                if device != ctx.auth.device_id {
                    return Err(ApiError::Forbidden);
                }
                if status == "complete" {
                    return Ok(Json(file_json(tx, &ctx.workspace_id, &id)?).into_response());
                }
                if q.offset != received {
                    let mut r = Json(json!({ "error": "wrong_offset", "message": "resume from the server's position", "received": received }))
                        .into_response();
                    *r.status_mut() = axum::http::StatusCode::CONFLICT;
                    return Ok(r);
                }
                if received + body.len() as i64 > size {
                    return Err(ApiError::BadRequest("this piece goes past the end of the file".into()));
                }
                let part = file_path(s, &ctx.workspace_id, &id, false);
                std::fs::create_dir_all(part.parent().unwrap_or(&s.data_dir)).map_err(|e| ApiError::Internal(e.to_string()))?;
                let io = |e: std::io::Error| ApiError::Internal(e.to_string());
                let mut f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&part).map_err(io)?;
                // A crash between write and commit can leave extra bytes; writing at the
                // recorded position and trimming makes the retry safe.
                f.set_len(received as u64).map_err(io)?;
                f.seek(SeekFrom::Start(received as u64)).map_err(io)?;
                f.write_all(&body).map_err(io)?;
                f.sync_data().map_err(io)?;
                let now_received = received + body.len() as i64;
                if now_received == size {
                    let bytes = std::fs::read(&part).map_err(io)?;
                    let got = hex::encode(Sha256::digest(&bytes));
                    if got != sha {
                        std::fs::remove_file(&part).ok();
                        tx.execute(
                            "UPDATE sync_file SET received = 0 WHERE workspace_id = ?1 AND id = ?2",
                            params![ctx.workspace_id, id],
                        )?;
                        return Err(ApiError::Conflict("the file arrived damaged; send it again from the start".into()));
                    }
                    // Kept encrypted at rest with a key derived from the database key, so the
                    // photos are as protected as the database itself.
                    let sealed = seal(&files_key(s), &bytes);
                    let done = file_path(s, &ctx.workspace_id, &id, true);
                    let tmp = done.with_extension("sealing");
                    std::fs::write(&tmp, &sealed).map_err(io)?;
                    // Opened for writing: Windows refuses to flush a read-only handle.
                    std::fs::OpenOptions::new().write(true).open(&tmp).and_then(|f| f.sync_all()).map_err(io)?;
                    std::fs::rename(&tmp, &done).map_err(io)?;
                    std::fs::remove_file(&part).ok();
                    tx.execute(
                        "UPDATE sync_file SET received = ?3, status = 'complete', completed_at = ?4 WHERE workspace_id = ?1 AND id = ?2",
                        params![ctx.workspace_id, id, now_received, now_ms()],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE sync_file SET received = ?3 WHERE workspace_id = ?1 AND id = ?2",
                        params![ctx.workspace_id, id, now_received],
                    )?;
                }
                Ok(Json(file_json(tx, &ctx.workspace_id, &id)?).into_response())
            })
        })
        .await
}

pub async fn file_status(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("parties", "view")?;
    state
        .db(move |s| {
            Ok(Json(
                s.store.read(|c| file_json(c, &ctx.workspace_id, &id))?,
            ))
        })
        .await
}

pub async fn file_content(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    ctx.require("parties", "view")?;
    state
        .db(move |s| {
            let f = s.store.read(|c| file_json(c, &ctx.workspace_id, &id))?;
            if f["status"] != "complete" {
                return Err(ApiError::NotFound);
            }
            let sealed = std::fs::read(file_path(s, &ctx.workspace_id, &id, true))
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            let bytes = open(&files_key(s), &sealed)
                .ok_or_else(|| ApiError::Internal(format!("stored file {id} cannot be read")))?;
            let mut h = HeaderMap::new();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_str(f["mime"].as_str().unwrap_or("application/octet-stream"))
                    .map_err(|e| ApiError::Internal(e.to_string()))?,
            );
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=86400"),
            );
            Ok((h, bytes).into_response())
        })
        .await
}

// ---------------------------------------------------------------------------------------
// Visit notes for the office, and phone status

#[derive(Deserialize)]
pub struct VisitQuery {
    party: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

pub async fn list_visit_notes(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<VisitQuery>,
) -> ApiResult<Json<Value>> {
    let (cond, branches) = visit_filter(&ctx).ok_or(ApiError::Forbidden)?;
    let cond = cond.replace("owner_user_id", "v.created_by");
    state
        .db(move |s| {
            let rows = s.store.read(|c| {
                let sql = format!(
                    "SELECT v.id, v.party_guid, v.party_name, v.note, v.outcome, v.visited_at, v.lat, v.lng, v.photo_ids,
                            IFNULL(u.display_name, ''), v.created_at, v.updated_at, v.version
                     FROM visit_note v LEFT JOIN app_user u ON u.id = v.created_by
                     WHERE v.workspace_id = ?1 AND v.deleted = 0 AND {cond} AND (?5 = '' OR v.party_guid = ?5 OR v.party_name = ?5)
                     ORDER BY v.visited_at DESC LIMIT ?6 OFFSET ?7"
                );
                c.prepare(&sql)?
                    .query_map(
                        params![ctx.workspace_id, 0, ctx.auth.user_id, branches, q.party.clone().unwrap_or_default(),
                            q.limit.unwrap_or(100).clamp(1, 500), q.offset.unwrap_or(0).max(0)],
                        |r| {
                            let photos: String = r.get(8)?;
                            Ok(json!({
                                "id": r.get::<_, String>(0)?, "party_guid": r.get::<_, Option<String>>(1)?, "party_name": r.get::<_, String>(2)?,
                                "note": r.get::<_, String>(3)?, "outcome": r.get::<_, Option<String>>(4)?, "visited_at": r.get::<_, i64>(5)?,
                                "lat": r.get::<_, Option<f64>>(6)?, "lng": r.get::<_, Option<f64>>(7)?,
                                "photo_ids": serde_json::from_str::<Value>(&photos).unwrap_or(json!([])),
                                "by": r.get::<_, String>(9)?, "created_at": r.get::<_, i64>(10)?, "updated_at": r.get::<_, i64>(11)?,
                                "version": r.get::<_, i64>(12)?,
                            }))
                        },
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })?;
            Ok(Json(json!({ "visit_notes": rows })))
        })
        .await
}

/// Each phone's last push and pull, for the office to see who is behind.
pub async fn device_states(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("devices", "view")?;
    state
        .db(move |s| {
            let rows = s.store.read(|c| {
                let top: i64 = c.query_row("SELECT IFNULL(MAX(seq), 0) FROM sync_change WHERE workspace_id = ?1", [&ctx.workspace_id], |r| r.get(0))?;
                c.prepare(
                    "SELECT d.device_id, IFNULL(dv.name, ''), IFNULL(u.display_name, ''), d.last_pull_at, d.last_cursor, d.last_push_at, d.ops_applied
                     FROM sync_device_state d LEFT JOIN device dv ON dv.id = d.device_id LEFT JOIN app_user u ON u.id = d.user_id
                     WHERE d.workspace_id = ?1 ORDER BY IFNULL(d.last_pull_at, 0) DESC",
                )?
                .query_map([&ctx.workspace_id], |r| {
                    Ok(json!({
                        "device_id": r.get::<_, String>(0)?, "device_name": r.get::<_, String>(1)?, "user": r.get::<_, String>(2)?,
                        "last_pull_at": r.get::<_, Option<i64>>(3)?, "cursor": r.get::<_, i64>(4)?, "behind": (top - r.get::<_, i64>(4)?).max(0),
                        "last_push_at": r.get::<_, Option<i64>>(5)?, "ops_applied": r.get::<_, i64>(6)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })?;
            Ok(Json(json!({ "devices": rows })))
        })
        .await
}
