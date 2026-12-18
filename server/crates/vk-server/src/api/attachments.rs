//! Attachments: photos and bill copies on money entries, sales documents, dispatches, visits,
//! parties and Tally vouchers, kept in Vahikosha only. Also the pages of scanned supplier bills
//! (purchase_bill, see purchases.rs).
//!
//! Tarun's answers (Phase 5 plan Q9 and Q10, re-explained 11 Dec 2026), binding here:
//! - Files stay in Vahikosha and are never written into Tally. Nothing here writes to Tally.
//!   A Tally voucher's files are linked by the voucher's GUID, its stable identity.
//! - A removed file is never deleted: it is hidden from normal view and kept with who removed it,
//!   when and why. Only people who may remove files (attachments.delete) see it again, in history,
//!   and opening its bytes is audited.
//! - Phones with no signal take photos; they upload after the thing they belong to has reached the
//!   server. The phone makes the file's ID, so a resend stores one file; it says the India date it
//!   saved the photo (`written_at`) and the delay is kept in the audit log.
//! - Photos never carry GPS. The phone re-encodes them, and the server takes metadata out again
//!   before storing: JPEG keeps only image segments, JFIF, ICC and Adobe colour markers (in every
//!   scan, up to the first end-of-image), PNG and WebP keep only chunks needed to show the image.
//!   The SHA-256 is of the cleaned bytes. Phase 3 money photos are cleaned once at start-up.
//!
//! Who may do what: attachments.view / create / delete in the business, and on top of that the
//! thing the file belongs to must be visible to the person (each module's own rules, which apply
//! the person's scope). Adding also needs the right to change or add to that thing (or being its
//! maker / the visit's person). Removing needs attachments.delete: with Own scope only files the
//! person added, with Branch or Workspace scope any file on a thing they can see. A person who
//! cannot see the thing gets 404, as if it did not exist. Files are only ever served by this
//! server, from the database, never as paths.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use super::followups::client_id;
use crate::error::{ApiError, ApiResult};
use crate::perms::Scope;
use crate::state::AppState;
use crate::ws::WsCtx;

pub const TARGET_KINDS: &[&str] = &["money_entry", "sales_doc", "dispatch", "visit", "tally_voucher", "party", "purchase_bill"];
pub const MIMES: &[&str] = &["image/jpeg", "image/png", "image/webp", "application/pdf"];
pub const MAX_IMAGE: usize = 5 * 1024 * 1024;
pub const MAX_PDF: usize = 10 * 1024 * 1024;
/// The upload route's body limit: the largest file plus a little room.
pub const BODY_LIMIT: usize = MAX_PDF + 512 * 1024;
/// Active files on one thing.
pub const MAX_FILES: i64 = 20;
/// Uploads read and cleaned at the same time; more wait their turn (never refused).
pub const UPLOADS_AT_ONCE: usize = 4;
/// Headers carrying the file's name and caption, percent-encoded UTF-8 (kept out of URLs, which
/// proxies and request logs record).
pub const FILE_NAME_HEADER: &str = "x-vk-file-name";
pub const CAPTION_HEADER: &str = "x-vk-caption";
/// Phase 3 photos cleaned per transaction at start-up.
pub const CLEAN_BATCH: usize = 25;
pub const UNREADABLE_REASON: &str = "Could not remove photo location details";
pub const CLEAN_DUPLICATE_REASON: &str = "Same file already attached (found while taking photo details out)";
const MAX_NAME: usize = 120;
const MAX_CAPTION: usize = 200;
const MAX_REASON: usize = 500;

static UPLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(UPLOADS_AT_ONCE);

/// What a person may do with the files of one thing they can see.
#[derive(Debug, Clone, Copy)]
pub struct TargetAccess {
    /// May add files to it (on top of attachments.create).
    pub add: bool,
    /// May see when files were added (visits hide their times from most people).
    pub show_times: bool,
}

impl TargetAccess {
    pub fn new(add: bool) -> Self {
        Self { add, show_times: true }
    }
}

/// May this person remove (and see once removed) a file this person added or not?
/// Own scope: only their own files. Branch/Workspace: any file on a thing they can see.
fn may_remove(ctx: &WsCtx, created_by: &str) -> bool {
    match ctx.perms.scope("attachments", "delete") {
        Some(Scope::Own) => created_by == ctx.auth.user_id,
        Some(_) => true,
        None => false,
    }
}

fn clean_kind(k: &str) -> ApiResult<&'static str> {
    TARGET_KINDS.iter().copied().find(|x| *x == k).ok_or_else(|| ApiError::BadRequest("choose what the file belongs to".into()))
}

/// IDs and Tally GUIDs: letters, digits and - _ . : only, so they are safe everywhere.
fn clean_target_id(s: &str) -> ApiResult<String> {
    let s = s.trim();
    if s.is_empty() || s.len() > 128 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)) {
        return Err(ApiError::NotFound);
    }
    Ok(s.to_string())
}

fn flag(v: &Option<String>) -> bool {
    matches!(v.as_deref().map(str::trim), Some("1" | "true" | "yes"))
}

/// Who may see and add to the thing. NotFound when the person cannot see it here.
fn target_access(c: &Connection, ctx: &WsCtx, kind: &str, id: &str) -> ApiResult<TargetAccess> {
    match kind {
        "money_entry" => super::money::attachment_access(c, ctx, id),
        "sales_doc" => super::sales::attachment_access(c, ctx, id),
        "dispatch" => super::dispatch::attachment_access(c, ctx, id),
        "visit" => super::routes::attachment_access(c, ctx, id),
        "party" => party_access(c, ctx, id),
        "tally_voucher" => voucher_access(c, ctx, id),
        "purchase_bill" => super::purchases::attachment_access(c, ctx, id),
        _ => Err(ApiError::NotFound),
    }
}

/// A party: parties.view for it to see, parties.edit for it to add.
fn party_access(c: &Connection, ctx: &WsCtx, id: &str) -> ApiResult<TargetAccess> {
    let ws = &ctx.workspace_id;
    let allows = |module: &str, action: &str| -> rusqlite::Result<bool> {
        match ctx.perms.scope(module, action) {
            Some(s) => PartyScope::new(ctx, s).allows_party(c, ws, id),
            None => Ok(false),
        }
    };
    if !allows("parties", "view")? {
        return Err(ApiError::NotFound);
    }
    Ok(TargetAccess::new(allows("parties", "edit")?))
}

/// A Tally voucher in this business's copy: tally.view, or the voucher's party (its ledger's party
/// in Vahikosha) in the person's parties.view or receivables.view scope. Adding: tally.approve, or
/// receivables or sales writing rights for that party.
fn voucher_access(c: &Connection, ctx: &WsCtx, guid: &str) -> ApiResult<TargetAccess> {
    let ws = &ctx.workspace_id;
    let found: Option<Option<String>> = c
        .query_row(
            "SELECT (SELECT p.id FROM tally_ledger l JOIN party p ON p.workspace_id = l.workspace_id AND p.tally_ledger_guid = l.guid
                      WHERE l.workspace_id = v.workspace_id AND l.name = v.party LIMIT 1)
             FROM tally_voucher v WHERE v.workspace_id = ?1 AND v.guid = ?2",
            params![ws, guid],
            |r| r.get(0),
        )
        .optional()?;
    let Some(party) = found else { return Err(ApiError::NotFound) };
    let for_party = |module: &str, action: &str| -> rusqlite::Result<bool> {
        match (&party, ctx.perms.scope(module, action)) {
            (Some(p), Some(s)) => PartyScope::new(ctx, s).allows_party(c, ws, p),
            _ => Ok(false),
        }
    };
    let sees = ctx.perms.allows("tally", "view") || for_party("parties", "view")? || for_party("receivables", "view")?;
    if !sees {
        return Err(ApiError::NotFound);
    }
    let mut add = ctx.perms.allows("tally", "approve");
    for (m, a) in [("receivables", "edit"), ("receivables", "create"), ("sales", "edit"), ("sales", "create")] {
        add = add || for_party(m, a)?;
    }
    Ok(TargetAccess::new(add))
}

/// Does this member hold attachments.view in this business? (For screens built without a WsCtx.)
pub fn member_may_view(c: &Connection, ws: &str, user: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM workspace_member m JOIN role_permission rp ON rp.role_id = m.role_id
                         WHERE m.workspace_id = ?1 AND m.user_id = ?2 AND m.status = 'active'
                           AND rp.module = 'attachments' AND rp.action = 'view')",
        params![ws, user],
        |r| r.get(0),
    )
}

/// Active files on one thing.
pub fn count(c: &Connection, ws: &str, kind: &str, id: &str) -> rusqlite::Result<i64> {
    // A purchase bill lives at organisation level: its pages count wherever they were filed.
    if kind == "purchase_bill" {
        return super::purchases::page_count(c, ws, id);
    }
    c.query_row(
        "SELECT COUNT(*) FROM attachment WHERE workspace_id = ?1 AND target_kind = ?2 AND target_id = ?3 AND status = 'active'",
        params![ws, kind, id],
        |r| r.get(0),
    )
}


// ---------- rows ----------

const COLS: &str = "a.id, a.workspace_id, a.target_kind, a.target_id, a.file_name, a.mime, a.size_bytes, a.width, a.height, a.caption,
    a.status, a.created_at, a.created_by, uc.display_name, a.removed_at, a.removed_by, ur.display_name, a.remove_reason, a.offline,
    a.written_at, a.sha256";
const FROM: &str = "FROM attachment a LEFT JOIN app_user uc ON uc.id = a.created_by LEFT JOIN app_user ur ON ur.id = a.removed_by";

/// One file's details (never its bytes). Without `show_times` (visits, for people who may not see
/// the visit's times) the times and the offline details are left out.
fn row_json(r: &rusqlite::Row<'_>, show_times: bool) -> rusqlite::Result<Value> {
    let id: String = r.get(0)?;
    let ws: String = r.get(1)?;
    let time = |t: Option<i64>| if show_times { json!(t) } else { Value::Null };
    let removed_by: Option<String> = r.get(15)?;
    Ok(json!({
        "id": id,
        "target_kind": r.get::<_, String>(2)?,
        "target_id": r.get::<_, String>(3)?,
        "file_name": r.get::<_, String>(4)?,
        "mime": r.get::<_, String>(5)?,
        "size_bytes": r.get::<_, i64>(6)?,
        "width": r.get::<_, Option<i64>>(7)?,
        "height": r.get::<_, Option<i64>>(8)?,
        "caption": r.get::<_, Option<String>>(9)?,
        "status": r.get::<_, String>(10)?,
        "created_at": time(Some(r.get(11)?)),
        "created_by": { "id": r.get::<_, String>(12)?, "name": r.get::<_, Option<String>>(13)? },
        "removed_at": time(r.get(14)?),
        "removed_by": removed_by.map(|id| json!({ "id": id, "name": r.get::<_, Option<String>>(16).ok().flatten() })),
        "remove_reason": r.get::<_, Option<String>>(17)?,
        "offline": if show_times { json!(r.get::<_, bool>(18)?) } else { Value::Null },
        "written_at": if show_times { json!(r.get::<_, Option<String>>(19)?) } else { Value::Null },
        "sha256": r.get::<_, String>(20)?,
        "url": format!("/api/v1/w/{ws}/attachments/{id}/file"),
    }))
}

/// A file as this person may see it: a removed file they may not see comes back as a bare
/// "removed" answer (a resend of a file someone else removed), with no reason or who.
fn row_for(c: &Connection, ctx: &WsCtx, id: &str, show_times: bool) -> ApiResult<Value> {
    let v = c
        .query_row(&format!("SELECT {COLS} {FROM} WHERE a.workspace_id = ?1 AND a.id = ?2"), params![ctx.workspace_id, id], |r| row_json(r, show_times))
        .optional()?
        .ok_or(ApiError::NotFound)?;
    if v["status"] == "removed" && !may_remove(ctx, v["created_by"]["id"].as_str().unwrap_or_default()) {
        return Ok(json!({ "id": v["id"], "target_kind": v["target_kind"], "target_id": v["target_id"], "status": "removed" }));
    }
    Ok(v)
}

/// Files on one thing; removed ones too when asked for (`Some(me)` with Own delete scope: only the
/// person's own removed files).
fn rows_for(c: &Connection, ws: &str, kind: &str, id: &str, removed: Option<Option<&str>>, show_times: bool) -> rusqlite::Result<Vec<Value>> {
    let status = match removed {
        None => "a.status = 'active'".to_string(),
        Some(None) => "1".to_string(),
        Some(Some(me)) => format!("(a.status = 'active' OR a.created_by = '{}')", if safe(me) { me } else { "-" }),
    };
    c.prepare(&format!(
        "SELECT {COLS} {FROM} WHERE a.workspace_id = ?1 AND a.target_kind = ?2 AND a.target_id = ?3 AND {status}
         ORDER BY a.created_at, a.id"
    ))?
    .query_map(params![ws, kind, id], |r| row_json(r, show_times))?
    .collect()
}

fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Active files of many things of one kind in one business (the visit lists).
pub fn active_for(
    c: &Connection,
    ws: &str,
    kind: &str,
    ids: &[String],
    show_times: impl Fn(&str) -> bool,
) -> rusqlite::Result<std::collections::HashMap<String, Vec<Value>>> {
    let mut out: std::collections::HashMap<String, Vec<Value>> = std::collections::HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let list = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
    let mut st = c.prepare_cached(&format!(
        "SELECT {COLS} {FROM} WHERE a.workspace_id = ?1 AND a.target_kind = ?2 AND a.status = 'active'
           AND a.target_id IN (SELECT value FROM json_each(?3)) ORDER BY a.created_at, a.id"
    ))?;
    let rows = st.query_map(params![ws, kind, list], |r| {
        let target: String = r.get(3)?;
        let show = show_times(&target);
        Ok((target, row_json(r, show)?))
    })?;
    for row in rows {
        let (t, v) = row?;
        out.entry(t).or_default().push(v);
    }
    Ok(out)
}

fn limits_json() -> Value {
    json!({ "image_bytes": MAX_IMAGE, "pdf_bytes": MAX_PDF, "mimes": MIMES, "max_files": MAX_FILES })
}

// ---------- listing ----------

#[derive(Deserialize)]
pub struct ListQuery {
    target_kind: String,
    target_id: String,
    include_removed: Option<String>,
}

pub async fn list(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    ctx.require("attachments", "view")?;
    let kind = clean_kind(&q.target_kind)?;
    let tid = clean_target_id(&q.target_id)?;
    let delete = ctx.perms.scope("attachments", "delete");
    let with_removed = flag(&q.include_removed) && delete.is_some();
    state
        .db(move |s| {
            s.store.read(|c| {
                let ws = &ctx.workspace_id;
                let acc = target_access(c, &ctx, kind, &tid)?;
                let removed = with_removed.then(|| (delete == Some(Scope::Own)).then_some(ctx.auth.user_id.as_str()));
                let mut rows = rows_for(c, ws, kind, &tid, removed, acc.show_times)?;
                let locked = kind == "purchase_bill" && super::purchases::pages_locked(c, &tid)?;
                for r in rows.iter_mut() {
                    let mine = may_remove(&ctx, r["created_by"]["id"].as_str().unwrap_or_default());
                    r["can_remove"] = json!(r["status"] == "active" && mine && !locked);
                }
                let active = count(c, ws, kind, &tid)?;
                Ok(Json(json!({
                    "attachments": rows,
                    "active_count": active,
                    "can_add": acc.add && ctx.perms.allows("attachments", "create"),
                    "can_remove": delete.is_some(),
                    "max_files": MAX_FILES,
                    "limits": limits_json(),
                })))
            })
        })
        .await
}

// ---------- adding ----------

/// A file checked and cleaned, ready to store.
pub struct Prepared {
    pub id: Option<String>,
    pub file_name: String,
    pub caption: Option<String>,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub offline: bool,
    pub written_at: Option<String>,
    pub delay_days: Option<i64>,
}

fn clean_name(name: &str, mime: &str) -> String {
    let n: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !"/\\\"<>|*?:".contains(*c))
        .take(MAX_NAME)
        .collect();
    let n = n.trim().trim_start_matches('.').to_string();
    if !n.is_empty() {
        return n;
    }
    match mime {
        "image/jpeg" => "photo.jpg",
        "image/png" => "image.png",
        "image/webp" => "image.webp",
        _ => "document.pdf",
    }
    .into()
}

fn clean_text(v: &Option<String>, max: usize, what: &str) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.chars().count() > max => Err(ApiError::BadRequest(format!("keep the {what} under {max} characters"))),
        Some(s) => Ok(Some(s.chars().filter(|c| !c.is_control() || *c == '\n').collect())),
    }
}

/// A percent-encoded UTF-8 header value (the file name and caption headers).
fn header_text(h: &HeaderMap, name: &str) -> ApiResult<Option<String>> {
    let Some(v) = h.get(name) else { return Ok(None) };
    let bad = || ApiError::BadRequest(format!("the {name} header is not valid percent-encoded text"));
    let raw = v.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let hex = raw.get(i + 1..i + 3).ok_or_else(bad)?;
            let s = std::str::from_utf8(hex).map_err(|_| bad())?;
            out.push(u8::from_str_radix(s, 16).map_err(|_| bad())?);
            i += 3;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map(Some).map_err(|_| bad())
}

/// The India date the phone saved it on and the days until it reached the server, like visits.
fn lateness(offline: bool, written_at: &Option<String>) -> ApiResult<(Option<String>, Option<i64>)> {
    if !offline {
        return Ok((None, None));
    }
    let Some(w) = written_at.as_deref().map(str::trim).filter(|w| !w.is_empty()) else {
        return Ok((None, None));
    };
    let bad = || ApiError::Denied("bad_written_at", "the day this was saved on the phone is not valid".into());
    if !books::valid_date(w) {
        return Err(bad());
    }
    let delay = books::days_between(w, &books::india_today(now_ms())).ok_or_else(bad)?;
    if delay < -1 {
        return Err(bad());
    }
    Ok((Some(w.to_string()), Some(delay)))
}

/// Check the file against its type (by its first bytes, never the client's word alone), its size
/// limit, and take metadata out of photos. A PDF's bytes are kept as they are (no copy).
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    id: Option<String>,
    mime: &str,
    raw: Vec<u8>,
    file_name: &str,
    caption: &Option<String>,
    offline: bool,
    written_at: &Option<String>,
) -> ApiResult<Prepared> {
    let mime = MIMES
        .iter()
        .copied()
        .find(|m| *m == mime.trim().to_ascii_lowercase())
        .ok_or_else(|| ApiError::BadRequest("attach a photo (JPEG, PNG or WebP) or a PDF".into()))?;
    let id = match id.filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(client_id(&Some(s))?),
        None => None,
    };
    if raw.is_empty() {
        return Err(ApiError::BadRequest("the file is empty".into()));
    }
    let pdf = mime == "application/pdf";
    if pdf && raw.len() > MAX_PDF {
        return Err(ApiError::BadRequest("a PDF must be 10 MB or smaller".into()));
    }
    if !pdf && raw.len() > MAX_IMAGE {
        return Err(ApiError::BadRequest("a photo must be 5 MB or smaller".into()));
    }
    if sniff(&raw) != Some(mime) {
        return Err(ApiError::BadRequest(format!(
            "this file is not a real {}; choose the file again",
            match mime {
                "image/jpeg" => "JPEG photo",
                "image/png" => "PNG image",
                "image/webp" => "WebP image",
                _ => "PDF",
            }
        )));
    }
    let unreadable = || ApiError::BadRequest("the photo could not be read; take it again or choose another file".into());
    let (bytes, dims) = match mime {
        "image/jpeg" => clean_jpeg(&raw).ok_or_else(unreadable)?,
        "image/png" => clean_png(&raw).ok_or_else(unreadable)?,
        "image/webp" => clean_webp(&raw).ok_or_else(unreadable)?,
        _ => (raw, None),
    };
    let (written_at, delay_days) = lateness(offline, written_at)?;
    Ok(Prepared {
        id,
        file_name: clean_name(file_name, mime),
        caption: clean_text(caption, MAX_CAPTION, "caption")?,
        mime,
        sha256: hex::encode(Sha256::digest(&bytes)),
        bytes,
        width: dims.map(|d| d.0 as i64),
        height: dims.map(|d| d.1 as i64),
        offline,
        written_at,
        delay_days,
    })
}

const ID_USED: &str = "this file ID is already used";

/// Store a prepared file on a thing, in the caller's transaction. Returns the file's ID (the one
/// already stored when this is a resend or the same file again).
pub fn add(tx: &Transaction<'_>, ctx: &WsCtx, kind: &str, target: &str, f: Prepared) -> ApiResult<String> {
    ctx.require("attachments", "create")?;
    let ws = &ctx.workspace_id;
    let me = &ctx.auth.user_id;
    let acc = target_access(tx, ctx, kind, target)?;
    // Sent again by a phone that did not hear the answer: the same file, once. Only this
    // business's files are looked at; an ID used anywhere else fails at the insert, the same way.
    if let Some(id) = &f.id
        && let Some((by, k, t, sha)) = tx
            .query_row(
                "SELECT created_by, target_kind, target_id, sha256 FROM attachment WHERE id = ?1 AND workspace_id = ?2",
                params![id, ws],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)),
            )
            .optional()?
    {
        return if &by == me && k == kind && t == target && sha == f.sha256 { Ok(id.clone()) } else { Err(ApiError::Conflict(ID_USED.into())) };
    }
    if !acc.add {
        return Err(ApiError::Forbidden);
    }
    // The same file on the same thing: the one already there.
    if let Some(id) = tx
        .query_row(
            "SELECT id FROM attachment WHERE workspace_id = ?1 AND target_kind = ?2 AND target_id = ?3 AND sha256 = ?4 AND status = 'active'",
            params![ws, kind, target, f.sha256],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    if count(tx, ws, kind, target)? >= MAX_FILES {
        return Err(ApiError::BadRequest(format!("this already has {MAX_FILES} files; remove one before adding another")));
    }
    let org: String = tx.query_row("SELECT organisation_id FROM workspace WHERE id = ?1", [ws], |r| r.get(0))?;
    let id = f.id.clone().unwrap_or_else(new_id);
    let now = now_ms();
    tx.execute(
        "INSERT INTO attachment (id, organisation_id, workspace_id, target_kind, target_id, file_name, mime, size_bytes, sha256,
            width, height, caption, status, offline, written_at, created_at, created_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'active', ?13, ?14, ?15, ?16)",
        params![
            id, org, ws, kind, target, f.file_name, f.mime, f.bytes.len() as i64, f.sha256, f.width, f.height, f.caption,
            f.offline, f.written_at, now, me
        ],
    )
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(ref x, _) if x.code == rusqlite::ErrorCode::ConstraintViolation => ApiError::Conflict(ID_USED.into()),
        e => e.into(),
    })?;
    tx.execute("INSERT INTO attachment_blob (attachment_id, bytes) VALUES (?1, ?2)", params![id, f.bytes])?;
    ctx.audit(
        tx,
        "attachment.added",
        "attachment",
        Some(&id),
        json!({
            "target_kind": kind, "target_id": target, "file_name": f.file_name, "mime": f.mime, "size_bytes": f.bytes.len(),
            "sha256": f.sha256, "caption": f.caption, "offline": f.offline, "written_at": f.written_at, "delay_days": f.delay_days,
        }),
    )?;
    Ok(id)
}

#[derive(Deserialize)]
pub struct UploadQuery {
    target_kind: String,
    target_id: String,
    id: Option<String>,
    offline: Option<String>,
    written_at: Option<String>,
}

/// POST /attachments?target_kind=&target_id=&id=&offline=&written_at= with the file as the body,
/// its type as Content-Type, and the name and caption in X-Vk-File-Name / X-Vk-Caption
/// (percent-encoded UTF-8). The right to add is checked before the body is read, and at most
/// UPLOADS_AT_ONCE bodies are read and cleaned at a time.
pub async fn upload(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>, AttachError> {
    ctx.require("attachments", "create")?;
    let kind = clean_kind(&q.target_kind)?;
    let target = clean_target_id(&q.target_id)?;
    let mime = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default();
    let file_name = header_text(&headers, FILE_NAME_HEADER)?.unwrap_or_default();
    let caption = header_text(&headers, CAPTION_HEADER)?;
    let offline = flag(&q.offline);
    let _permit = UPLOADS.acquire().await.map_err(|_| ApiError::Internal("uploads closed".into()))?;
    let bytes = axum::body::to_bytes(body, BODY_LIMIT)
        .await
        .map_err(|_| ApiError::Denied("too_large", "the file is too large: photos up to 5 MB, PDFs up to 10 MB".into()))?;
    Ok(state
        .db(move |s| {
            let f = prepare(q.id.clone(), &mime, Vec::from(bytes), &file_name, &caption, offline, &q.written_at)?;
            s.store.write(|tx| {
                let id = add(tx, &ctx, kind, &target, f)?;
                let show = target_access(tx, &ctx, kind, &target)?.show_times;
                Ok(Json(row_for(tx, &ctx, &id, show)?))
            })
        })
        .await?)
}

// ---------- the file itself ----------

pub struct File {
    pub id: String,
    pub mime: String,
    pub name: String,
    pub bytes: Vec<u8>,
    pub removed: bool,
}

/// The bytes of a file this person may open: attachments.view, the thing visible to them, a
/// removed file only for those who may remove it, and never a Phase 3 photo still waiting to be
/// cleaned. `only_kind` keeps old routes to their kind.
pub fn load_file(c: &Connection, ctx: &WsCtx, id: &str, only_kind: Option<&str>) -> ApiResult<File> {
    ctx.require("attachments", "view")?;
    let (kind, target, status, created_by, clean_state, mime, name): (String, String, String, String, i64, String, String) = c
        .query_row(
            "SELECT target_kind, target_id, status, created_by, clean_state, mime, file_name FROM attachment WHERE id = ?1 AND workspace_id = ?2",
            params![id, ctx.workspace_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()?
        .ok_or(ApiError::NotFound)?;
    if only_kind.is_some_and(|k| k != kind) {
        return Err(ApiError::NotFound);
    }
    target_access(c, ctx, &kind, &target)?;
    let removed = status != "active";
    if removed && !may_remove(ctx, &created_by) {
        return Err(ApiError::NotFound);
    }
    if clean_state == 1 {
        return Err(ApiError::Conflict("this photo is waiting to have its location details removed; try again shortly".into()));
    }
    let bytes: Vec<u8> = c.query_row("SELECT bytes FROM attachment_blob WHERE attachment_id = ?1", [id], |r| r.get(0))?;
    Ok(File { id: id.to_string(), mime, name, bytes, removed })
}

/// Load a file and, when it is a removed one, audit that its bytes were opened.
pub async fn open_file(state: &AppState, ctx: WsCtx, id: String, only_kind: Option<&'static str>) -> ApiResult<Response> {
    state
        .db(move |s| {
            let f = s.store.read(|c| load_file(c, &ctx, &id, only_kind))?;
            if f.removed {
                s.store.write(|tx| ctx.audit(tx, "attachment.removed_file_opened", "attachment", Some(&f.id), json!({ "file_name": f.name })))?;
            }
            Ok(file_response(f.mime, &f.name, f.bytes))
        })
        .await
}

/// The file with headers that keep a browser from guessing its type or keeping a copy.
pub fn file_response(mime: String, name: &str, bytes: Vec<u8>) -> Response {
    let ascii: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || ".-_ ".contains(c) { c } else { '_' }).collect();
    let encoded: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    let disposition = format!("inline; filename=\"{ascii}\"; filename*=UTF-8''{encoded}");
    let mut resp = bytes.into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&mime) {
        h.insert(header::CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    if mime == "application/pdf" {
        h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox"));
    }
    resp
}

pub async fn get_file(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Response> {
    open_file(&state, ctx, id, None).await
}

// ---------- removing ----------

#[derive(Deserialize)]
pub struct RemoveInput {
    reason: Option<String>,
}

/// Hide a file (never erased): who, when and why are kept, and the audit log says so.
pub async fn remove(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<RemoveInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("attachments", "delete")?;
    let reason = clean_text(&b.reason, MAX_REASON, "reason")?.ok_or_else(|| ApiError::BadRequest("say why the file is removed".into()))?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let ws = &ctx.workspace_id;
                let (kind, target, status, name, created_by): (String, String, String, String, String) = tx
                    .query_row(
                        "SELECT target_kind, target_id, status, file_name, created_by FROM attachment WHERE id = ?1 AND workspace_id = ?2",
                        params![id, ws],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()?
                    .ok_or(ApiError::NotFound)?;
                let acc = target_access(tx, &ctx, &kind, &target)?;
                if !may_remove(&ctx, &created_by) {
                    return Err(ApiError::Denied("not_your_file", "you may remove only files you added".into()));
                }
                if status != "active" {
                    return Err(ApiError::Conflict("this file is already removed".into()));
                }
                if kind == "purchase_bill" && super::purchases::pages_locked(tx, &target)? {
                    return Err(ApiError::Conflict("This bill is marked ready or discarded; its pages are kept.".into()));
                }
                tx.execute(
                    "UPDATE attachment SET status = 'removed', removed_at = ?1, removed_by = ?2, remove_reason = ?3 WHERE id = ?4 AND status = 'active'",
                    params![now_ms(), ctx.auth.user_id, reason, id],
                )?;
                ctx.audit(
                    tx,
                    "attachment.removed",
                    "attachment",
                    Some(&id),
                    json!({ "target_kind": kind, "target_id": target, "file_name": name, "reason": reason }),
                )?;
                Ok(Json(row_for(tx, &ctx, &id, acc.show_times)?))
            })
        })
        .await
}

// ---------- cleaning Phase 3 photos (once, at start-up) ----------

/// Photos copied from money_attachment (migration 21, clean_state 1) were stored before metadata
/// was taken out. This cleans them in batches of CLEAN_BATCH, each batch its own transaction:
/// the cleaned bytes replace the copy and the original in money_attachment, the SHA-256 and size
/// are worked out again (clean_state 3). A photo that cannot be read is marked removed with
/// UNREADABLE_REASON and its original in money_attachment is blanked (clean_state 2). When two
/// files on one entry are the same once cleaned, the earlier stays and the later is removed.
/// A batch that fails is logged and left for the next start; it never stops the server starting.
/// Once a business has nothing left waiting, one audit entry records what was done, counted from
/// the rows themselves (so it is right across restarts). Freed pages are overwritten with zeros
/// while this runs (secure_delete); older copies stay in backups taken before the upgrade and in
/// the write-ahead log until SQLite's next checkpoint reuses it.
pub fn clean_legacy_images(store: &vk_store::Store) -> usize {
    clean_legacy_images_with(store, CLEAN_BATCH, None)
}

/// The same, with the batch size and (for tests that stop part-way) a limit on the rows.
pub fn clean_legacy_images_with(store: &vk_store::Store, batch: usize, max_rows: Option<usize>) -> usize {
    let ids: Vec<String> = match store.read(|c| {
        c.prepare("SELECT id FROM attachment WHERE clean_state = 1 ORDER BY workspace_id, created_at, id")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()
    }) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "could not list older photos to clean; trying again at the next start");
            return 0;
        }
    };
    let ids = &ids[..max_rows.unwrap_or(ids.len()).min(ids.len())];
    let mut cleaned = 0;
    if !ids.is_empty() {
        secure_delete(store, "ON");
    }
    for chunk in ids.chunks(batch.max(1)) {
        match store.write(|tx| clean_batch(tx, chunk)) {
            Ok(n) => cleaned += n,
            Err(e) => tracing::warn!(error = %e, rows = chunk.len(), "could not clean a batch of older photos; trying again at the next start"),
        }
    }
    if !ids.is_empty() {
        secure_delete(store, "OFF");
    }
    if let Err(e) = store.write(audit_cleaned) {
        tracing::warn!(error = %e, "could not record the photo cleaning in the audit log; trying again at the next start");
    }
    cleaned
}

/// Overwrite freed pages with zeros while the originals are replaced (the writer connection only).
fn secure_delete(store: &vk_store::Store, on: &str) {
    if let Err(e) = store.write(|tx| -> ApiResult<()> { Ok(tx.execute_batch(&format!("PRAGMA secure_delete = {on}"))?) }) {
        tracing::warn!(error = %e, "could not change secure_delete");
    }
}

fn clean_batch(tx: &Transaction<'_>, ids: &[String]) -> ApiResult<usize> {
    let mut cleaned = 0;
    for id in ids {
        let Some((ws, target, mime, status, created_at, bytes)) = tx
            .query_row(
                "SELECT a.workspace_id, a.target_id, a.mime, a.status, a.created_at, b.bytes
                 FROM attachment a JOIN attachment_blob b ON b.attachment_id = a.id WHERE a.id = ?1 AND a.clean_state = 1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?, r.get::<_, Vec<u8>>(5)?)),
            )
            .optional()?
        else {
            continue;
        };
        let now = now_ms();
        let out = if sniff(&bytes) == Some(mime.as_str()) {
            match mime.as_str() {
                "image/jpeg" => clean_jpeg(&bytes),
                "image/png" => clean_png(&bytes),
                "image/webp" => clean_webp(&bytes),
                _ => None,
            }
        } else {
            None
        };
        let Some((clean, dims)) = out.filter(|(b, _)| !b.is_empty()) else {
            tx.execute(
                "UPDATE attachment SET clean_state = 2, status = 'removed', removed_at = COALESCE(removed_at, ?1),
                    remove_reason = COALESCE(remove_reason, ?2) WHERE id = ?3",
                params![now, UNREADABLE_REASON, id],
            )?;
            tx.execute("UPDATE money_attachment SET bytes = X'' WHERE id = ?1", [id])?;
            continue;
        };
        let sha = hex::encode(Sha256::digest(&clean));
        if status == "active"
            && let Some((other, other_at)) = tx
                .query_row(
                    "SELECT id, created_at FROM attachment WHERE workspace_id = ?1 AND target_kind = 'money_entry' AND target_id = ?2
                       AND sha256 = ?3 AND status = 'active' AND id <> ?4",
                    params![ws, target, sha, id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()?
        {
            // The earlier file stays.
            let later = if (other_at, other.as_str()) < (created_at, id.as_str()) { id.as_str() } else { other.as_str() };
            tx.execute(
                "UPDATE attachment SET status = 'removed', removed_at = ?1, remove_reason = ?2 WHERE id = ?3 AND status = 'active'",
                params![now, CLEAN_DUPLICATE_REASON, later],
            )?;
        }
        let size = clean.len() as i64;
        tx.execute(
            "UPDATE attachment SET sha256 = ?1, size_bytes = ?2, width = COALESCE(width, ?3), height = COALESCE(height, ?4), clean_state = 3
             WHERE id = ?5",
            params![sha, size, dims.map(|d| d.0 as i64), dims.map(|d| d.1 as i64), id],
        )?;
        tx.execute("UPDATE attachment_blob SET bytes = ?1 WHERE attachment_id = ?2", params![clean, id])?;
        tx.execute("UPDATE money_attachment SET bytes = ?1, size_bytes = ?2, sha256 = ?3 WHERE id = ?4", params![clean, size, sha, id])?;
        cleaned += 1;
    }
    Ok(cleaned)
}

/// One audit entry per business once it has nothing left waiting, with the files' IDs.
fn audit_cleaned(tx: &Transaction<'_>) -> ApiResult<()> {
    let businesses: Vec<String> = tx
        .prepare("SELECT DISTINCT workspace_id FROM attachment WHERE clean_state IN (2, 3)")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for ws in businesses {
        let pending: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM attachment WHERE workspace_id = ?1 AND clean_state = 1)", [&ws], |r| r.get(0))?;
        let done: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM audit_log WHERE entity_type = 'workspace' AND entity_id = ?1 AND action = 'attachment.legacy_cleaned')",
            [&ws],
            |r| r.get(0),
        )?;
        if pending || done {
            continue;
        }
        let ids = |sql: &str| -> rusqlite::Result<Vec<String>> { tx.prepare(sql)?.query_map([&ws], |r| r.get(0))?.collect() };
        let cleaned = ids("SELECT id FROM attachment WHERE workspace_id = ?1 AND clean_state = 3 ORDER BY created_at, id")?;
        let unreadable = ids("SELECT id FROM attachment WHERE workspace_id = ?1 AND clean_state = 2 ORDER BY created_at, id")?;
        let duplicates: Vec<String> = tx
            .prepare("SELECT id FROM attachment WHERE workspace_id = ?1 AND remove_reason = ?2 ORDER BY created_at, id")?
            .query_map(params![ws, CLEAN_DUPLICATE_REASON], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        vk_store::audit::append(
            tx,
            &vk_store::audit::AuditEntry {
                workspace_id: Some(&ws),
                action: "attachment.legacy_cleaned",
                entity_type: "workspace",
                entity_id: Some(&ws),
                detail: json!({
                    "cleaned": cleaned.len(), "cleaned_ids": cleaned,
                    "unreadable": unreadable.len(), "unreadable_ids": unreadable, "unreadable_reason": UNREADABLE_REASON,
                    "duplicates_removed": duplicates.len(), "duplicate_ids": duplicates,
                    "why": "photo details (EXIF, GPS) taken out of money entry photos from before Phase 5d",
                }),
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

// ---------- errors ----------

/// A bad `written_at` is a 400 and a body over the limit a 413, each with its own code.
pub struct AttachError(ApiError);

impl From<ApiError> for AttachError {
    fn from(e: ApiError) -> Self {
        AttachError(e)
    }
}

impl IntoResponse for AttachError {
    fn into_response(self) -> Response {
        match self.0 {
            ApiError::Denied(code @ "bad_written_at", message) => {
                (axum::http::StatusCode::BAD_REQUEST, Json(json!({ "error": code, "message": message }))).into_response()
            }
            ApiError::Denied(code @ "too_large", message) => {
                (axum::http::StatusCode::PAYLOAD_TOO_LARGE, Json(json!({ "error": code, "message": message }))).into_response()
            }
            e => e.into_response(),
        }
    }
}

// ---------- file types and metadata ----------

/// The type the first bytes say, whatever the client claimed.
pub fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else {
        None
    }
}

type Cleaned = (Vec<u8>, Option<(u32, u32)>);

/// JPEG: walk every segment, including those between the scans of a progressive picture, and
/// keep only image segments, JFIF (APP0), an ICC colour profile (APP2) and Adobe's colour marker
/// (APP14, needed to show CMYK scans right). Every other APPn (EXIF with GPS, XMP, maker notes,
/// C2PA...) and comments are dropped. Scan data is copied as it is (stuffed FF00 bytes and
/// restart markers included). Everything after the first end-of-image is dropped: phones append
/// second pictures there (multi-picture, gain maps, motion photos) with their own EXIF.
pub fn clean_jpeg(b: &[u8]) -> Option<Cleaned> {
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut out = vec![0xFF, 0xD8];
    let mut dims = None;
    let mut i = 2;
    loop {
        if *b.get(i)? != 0xFF {
            return None;
        }
        while b.get(i) == Some(&0xFF) {
            i += 1;
        }
        let m = *b.get(i)?;
        i += 1;
        match m {
            0xD8 | 0x00 => return None,
            0xD9 => {
                out.extend([0xFF, 0xD9]);
                return Some((out, dims));
            }
            0x01 | 0xD0..=0xD7 => {
                out.extend([0xFF, m]);
                continue;
            }
            _ => {}
        }
        let len = u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize;
        if len < 2 || i + len > b.len() {
            return None;
        }
        let seg = &b[i..i + len];
        let data = &seg[2..];
        if m == 0xDA {
            // Start of scan: its header, then the compressed data up to the next real marker.
            out.extend([0xFF, m]);
            out.extend_from_slice(seg);
            let start = i + len;
            let mut j = start;
            loop {
                match b.get(j)? {
                    0xFF => match *b.get(j + 1)? {
                        0x00 | 0xD0..=0xD7 => j += 2,
                        0xFF => j += 1,
                        _ => break,
                    },
                    _ => j += 1,
                }
            }
            out.extend_from_slice(&b[start..j]);
            i = j;
            continue;
        }
        let keep = match m {
            0xE0 => data.starts_with(b"JFIF\0") || data.starts_with(b"JFXX\0"),
            0xE2 => data.starts_with(b"ICC_PROFILE\0"),
            0xEE => data.starts_with(b"Adobe"),
            0xE1..=0xEF | 0xFE => false,
            _ => true,
        };
        // Start of frame (not DHT C4, JPG C8, DAC CC): height then width.
        if matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC) && data.len() >= 5 {
            let h = u16::from_be_bytes([data[1], data[2]]) as u32;
            let w = u16::from_be_bytes([data[3], data[4]]) as u32;
            if w > 0 && h > 0 {
                dims = Some((w, h));
            }
        }
        if keep {
            out.extend([0xFF, m]);
            out.extend_from_slice(seg);
        }
        i += len;
    }
}

/// PNG: keep only the chunks needed to show the picture (critical, colour and animation chunks);
/// everything else (text, EXIF, C2PA, private chunks) and anything after IEND is dropped.
pub fn clean_png(b: &[u8]) -> Option<Cleaned> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    const KEEP: &[&[u8; 4]] = &[b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"pHYs", b"acTL", b"fcTL", b"fdAT"];
    if !b.starts_with(SIG) {
        return None;
    }
    let mut out = SIG.to_vec();
    let mut dims = None;
    let mut i = SIG.len();
    let mut first = true;
    loop {
        let n = u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize;
        let ty: &[u8; 4] = b.get(i + 4..i + 8)?.try_into().ok()?;
        let end = i.checked_add(12)?.checked_add(n)?;
        if end > b.len() {
            return None;
        }
        if first {
            if ty != b"IHDR" || n < 8 {
                return None;
            }
            let w = u32::from_be_bytes(b[i + 8..i + 12].try_into().ok()?);
            let h = u32::from_be_bytes(b[i + 12..i + 16].try_into().ok()?);
            if w > 0 && h > 0 {
                dims = Some((w, h));
            }
            first = false;
        }
        if KEEP.contains(&ty) {
            out.extend_from_slice(&b[i..end]);
        }
        i = end;
        if ty == b"IEND" {
            return Some((out, dims));
        }
    }
}

/// WebP: keep only the chunks needed to show the picture (VP8, VP8L, VP8X, ALPH, ANIM, ANMF,
/// ICCP), clear the EXIF and XMP flags in VP8X, and size the RIFF again.
pub fn clean_webp(b: &[u8]) -> Option<Cleaned> {
    const KEEP: &[&[u8; 4]] = &[b"VP8 ", b"VP8L", b"VP8X", b"ALPH", b"ANIM", b"ANMF", b"ICCP"];
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WEBP" {
        return None;
    }
    let end = (u32::from_le_bytes(b[4..8].try_into().ok()?) as usize).checked_add(8)?;
    if end > b.len() {
        return None;
    }
    let mut body: Vec<u8> = Vec::new();
    let mut dims = None;
    let mut i = 12;
    while i < end {
        let fourcc: &[u8; 4] = b.get(i..i + 4)?.try_into().ok()?;
        let n = u32::from_le_bytes(b.get(i + 4..i + 8)?.try_into().ok()?) as usize;
        let data_end = i.checked_add(8)?.checked_add(n)?;
        if data_end > end {
            return None;
        }
        let data = &b[i + 8..data_end];
        let next = (data_end + (n & 1)).min(end);
        if KEEP.contains(&fourcc) {
            let mut chunk = b[i..data_end].to_vec();
            match fourcc {
                b"VP8X" if n >= 10 => {
                    chunk[8] &= !(0x08 | 0x04);
                    let w = u32::from_le_bytes([data[4], data[5], data[6], 0]) + 1;
                    let h = u32::from_le_bytes([data[7], data[8], data[9], 0]) + 1;
                    dims = Some((w, h));
                }
                b"VP8 " if n >= 10 && dims.is_none() && data[3..6] == [0x9D, 0x01, 0x2A] => {
                    let w = (u16::from_le_bytes([data[6], data[7]]) & 0x3FFF) as u32;
                    let h = (u16::from_le_bytes([data[8], data[9]]) & 0x3FFF) as u32;
                    if w > 0 && h > 0 {
                        dims = Some((w, h));
                    }
                }
                b"VP8L" if n >= 5 && dims.is_none() && data[0] == 0x2F => {
                    let bits = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
                    dims = Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1));
                }
                _ => {}
            }
            if n & 1 == 1 {
                chunk.push(0);
            }
            body.extend_from_slice(&chunk);
        }
        i = next;
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&u32::try_from(body.len() + 4).ok()?.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&body);
    Some((out, dims))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(marker: u8, data: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend_from_slice(&((data.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(data);
        v
    }

    fn has(o: &[u8], n: &[u8]) -> bool {
        o.windows(n.len()).any(|w| w == n)
    }

    #[test]
    fn jpeg_loses_exif_and_comments_but_keeps_the_picture() {
        let mut j = vec![0xFF, 0xD8];
        j.extend(seg(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        j.extend(seg(0xE1, b"Exif\0\0MM\0*GPSLatitude 12.30"));
        j.extend(seg(0xE1, b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta/>"));
        j.extend(seg(0xE2, b"ICC_PROFILE\0\x01\x01abc"));
        j.extend(seg(0xFE, b"taken at home"));
        j.extend(seg(0xC0, &[8, 0, 20, 0, 30, 1, 1, 0x11, 0]));
        j.extend(seg(0xDA, &[1, 1, 0, 0, 0x3F, 0]));
        j.extend([0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, 0xD9]);
        let (out, dims) = clean_jpeg(&j).unwrap();
        assert_eq!(dims, Some((30, 20)));
        assert!(!has(&out, b"Exif") && !has(&out, b"GPS") && !has(&out, b"xmpmeta") && !has(&out, b"taken at home"));
        assert!(has(&out, b"JFIF") && has(&out, b"ICC_PROFILE"));
        assert!(out.ends_with(&[0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, 0xD9]));
        assert!(clean_jpeg(&[0xFF, 0xD8, 0xFF, 0xE1, 0xFF]).is_none(), "a cut-off file is refused");
    }

    #[test]
    fn jpeg_segments_between_scans_and_pictures_after_the_end_are_dropped() {
        let mut j = vec![0xFF, 0xD8];
        j.extend(seg(0xC2, &[8, 0, 20, 0, 30, 1, 1, 0x11, 0]));
        j.extend(seg(0xDA, &[1, 1, 0, 0, 0x3F, 0]));
        // Scan data with a stuffed byte and a restart marker.
        j.extend([0x01, 0xFF, 0x00, 0x02, 0xFF, 0xD0, 0x03]);
        j.extend(seg(0xE1, b"Exif\0\0GPS between scans"));
        j.extend(seg(0xC4, &[0x00, 1, 2, 3]));
        j.extend(seg(0xDA, &[1, 1, 0, 0, 0x3F, 0]));
        j.extend([0x04, 0x05, 0xFF, 0xD9]);
        // A second picture appended after the end, with its own EXIF.
        j.extend([0xFF, 0xD8]);
        j.extend(seg(0xE1, b"Exif\0\0GPS in the second picture"));
        j.extend([0xFF, 0xD9]);
        let (out, _) = clean_jpeg(&j).unwrap();
        assert!(!has(&out, b"Exif") && !has(&out, b"GPS"));
        assert!(has(&out, &[0x01, 0xFF, 0x00, 0x02, 0xFF, 0xD0, 0x03]) && has(&out, &[0xFF, 0xC4]));
        assert!(out.ends_with(&[0x04, 0x05, 0xFF, 0xD9]));
        assert_eq!(out.iter().filter(|&&x| x == 0xD8).count(), 1, "only one picture");
    }

    #[test]
    fn png_and_webp_keep_only_picture_chunks() {
        fn chunk(ty: &[u8], data: &[u8]) -> Vec<u8> {
            let mut v = (data.len() as u32).to_be_bytes().to_vec();
            v.extend_from_slice(ty);
            v.extend_from_slice(data);
            v.extend_from_slice(&[0, 0, 0, 0]);
            v
        }
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        p.extend(chunk(b"IHDR", &[0, 0, 0, 4, 0, 0, 0, 3, 8, 6, 0, 0, 0]));
        p.extend(chunk(b"tEXt", b"Comment\0secret"));
        p.extend(chunk(b"eXIf", b"MM\0*GPS"));
        p.extend(chunk(b"caBX", b"c2pa GPS assertion"));
        p.extend(chunk(b"sRGB", b"\0"));
        p.extend(chunk(b"IDAT", b"pixels"));
        p.extend(chunk(b"IEND", b""));
        p.extend_from_slice(b"trailing");
        let (out, dims) = clean_png(&p).unwrap();
        assert_eq!(dims, Some((4, 3)));
        assert!(!has(&out, b"secret") && !has(&out, b"GPS") && !has(&out, b"c2pa") && !has(&out, b"trailing"));
        assert!(has(&out, b"pixels") && has(&out, b"sRGB"));

        fn wchunk(ty: &[u8], data: &[u8]) -> Vec<u8> {
            let mut v = ty.to_vec();
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(data);
            if data.len() % 2 == 1 {
                v.push(0);
            }
            v
        }
        let mut body = b"WEBP".to_vec();
        body.extend(wchunk(b"VP8X", &[0x0C, 0, 0, 0, 99, 0, 0, 49, 0, 0]));
        body.extend(wchunk(b"VP8L", &[0x2F, 0, 0, 0, 0]));
        body.extend(wchunk(b"EXIF", b"MM\0*GPS!"));
        body.extend(wchunk(b"XMP ", b"<x:xmpmeta/>"));
        body.extend(wchunk(b"C2PA", b"GPS assertion"));
        let mut w = b"RIFF".to_vec();
        w.extend_from_slice(&(body.len() as u32).to_le_bytes());
        w.extend(body);
        let (out, dims) = clean_webp(&w).unwrap();
        assert_eq!(dims, Some((100, 50)));
        assert!(!has(&out, b"GPS") && !has(&out, b"xmpmeta") && !has(&out, b"C2PA"));
        assert_eq!(out[20] & 0x0C, 0, "EXIF and XMP flags cleared");
        assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize, out.len() - 8);
    }

    #[test]
    fn the_first_bytes_decide_the_type() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(sniff(b"%PDF-1.7"), Some("application/pdf"));
        assert_eq!(sniff(b"GIF89a"), None);
        assert!(prepare(None, "application/pdf", b"\x89PNG\r\n\x1a\nxxxx".to_vec(), "x.pdf", &None, false, &None).is_err());
        assert_eq!(clean_name("  ../../etc/pa\u{0}ss\"wd.pdf ", "application/pdf"), "etcpasswd.pdf");
        assert_eq!(clean_name("   ", "image/jpeg"), "photo.jpg");
    }

    #[test]
    fn names_and_captions_arrive_percent_encoded() {
        let mut h = HeaderMap::new();
        h.insert(FILE_NAME_HEADER, HeaderValue::from_static("Bill%20%E0%A4%85.pdf"));
        assert_eq!(header_text(&h, FILE_NAME_HEADER).unwrap().as_deref(), Some("Bill \u{905}.pdf"));
        h.insert(CAPTION_HEADER, HeaderValue::from_static("bad%zz"));
        assert!(header_text(&h, CAPTION_HEADER).is_err());
        assert_eq!(header_text(&h, "x-missing").unwrap(), None);
    }
}
