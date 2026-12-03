//! The Tally connector's side of the API (`/api/v1/connector/...`).
//!
//! The connector runs on the PC where Tally is and only ever calls out to this server. The Owner
//! links it once with a one-time code made in the web app; after that every request carries
//! `Authorization: Connector <id>.<secret>`. Only a SHA-256 of the secret is stored, and an
//! unlinked connector is refused on its very next request.
//!
//! The web app's side (make a code, see the connector, unlink it) is at the end of this file.

use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use vk_store::audit::{self, AuditEntry};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;
use vk_tally::wire::{
    Finish, Hello, JoinOffer, LinkReply, LinkRequest, Orders, Present, Rows, RunStarted, StartRun,
    TallyState,
};

use super::devices::{code_hash, new_pairing_code};
use crate::auth::{random_token, sha256_hex};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::tally;
use crate::ws::WsCtx;

/// Link codes last 15 minutes and work once.
pub const LINK_CODE_MS: i64 = 15 * 60_000;

/// A request from a linked, active connector.
#[derive(Debug, Clone)]
pub struct ConnectorCtx {
    pub connector_id: String,
    pub workspace_id: String,
}

impl FromRequestParts<AppState> for ConnectorCtx {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let value = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Connector "))
            .ok_or(ApiError::Unauthorized)?;
        let (id, secret) = value.split_once('.').ok_or(ApiError::Unauthorized)?;
        let (id, hash) = (id.to_string(), sha256_hex(secret.as_bytes()));
        let row: Option<(String, String)> = state
            .db(move |s| {
                Ok(s.store.read(|c| {
                    c.query_row(
                        "SELECT id, workspace_id FROM tally_connector WHERE id = ?1 AND secret_sha256 = ?2 AND status = 'active'",
                        params![id, hash],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                })?)
            })
            .await?;
        let (connector_id, workspace_id) = row.ok_or(ApiError::Denied(
            "connector_unlinked",
            "this connector is not linked to a business any more; link it again with a new code"
                .into(),
        ))?;
        Ok(ConnectorCtx {
            connector_id,
            workspace_id,
        })
    }
}

fn clean(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// The connector's first call: trade the one-time code for its own identity.
pub async fn link(
    State(state): State<AppState>,
    Json(req): Json<LinkRequest>,
) -> ApiResult<Json<LinkReply>> {
    let hash = code_hash(&req.code);
    let pc_name = clean(&req.pc_name, 60);
    let pc_name = if pc_name.is_empty() {
        "Tally PC".to_string()
    } else {
        pc_name
    };
    state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                let row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT c.workspace_id, c.created_by, w.name FROM tally_link_code c JOIN workspace w ON w.id = c.workspace_id
                         WHERE c.code_sha256 = ?1 AND c.used_at IS NULL AND c.expires_at > ?2",
                        params![hash, now],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let (ws, by, ws_name) = row.ok_or_else(|| {
                    ApiError::Denied("invalid_link_code", "the code is wrong, used or expired; make a new one in Vahikosha".into())
                })?;
                // A business has one connector: linking a new PC replaces the old one.
                let old: Vec<String> = tx
                    .prepare("SELECT id FROM tally_connector WHERE workspace_id = ?1 AND status = 'active'")?
                    .query_map([&ws], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for o in &old {
                    tx.execute(
                        "UPDATE tally_connector SET status = 'unlinked', unlinked_at = ?2, unlinked_by = ?3 WHERE id = ?1",
                        params![o, now, by],
                    )?;
                }
                let (id, secret) = (new_id(), random_token(32));
                tx.execute(
                    "INSERT INTO tally_connector (id, workspace_id, secret_sha256, pc_name, os, version, linked_by, linked_at, last_seen_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                    params![id, ws, sha256_hex(secret.as_bytes()), pc_name, clean(&req.os, 60), clean(&req.version, 30), by, now],
                )?;
                tx.execute(
                    "UPDATE tally_link_code SET used_at = ?2, connector_id = ?3 WHERE code_sha256 = ?1",
                    params![hash, now, id],
                )?;
                // A PC asked to join this business (ticked on the Tally page) has now joined.
                tx.execute(
                    "UPDATE tally_join SET done_at = ?2, connector_id = ?3 WHERE workspace_id = ?1 AND done_at IS NULL",
                    params![ws, now, id],
                )?;
                audit::append(
                    tx,
                    &AuditEntry {
                        workspace_id: Some(&ws),
                        actor_user_id: Some(&by),
                        actor_device_id: None,
                        action: "tally.connector_linked",
                        entity_type: "tally_connector",
                        entity_id: Some(&id),
                        detail: json!({ "pc_name": pc_name, "replaced": old }),
                    },
                )?;
                Ok(Json(LinkReply {
                    connector_id: id,
                    secret,
                    workspace_id: ws,
                    workspace_name: ws_name,
                }))
            })
        })
        .await
}

fn pushes_waiting(c: &rusqlite::Connection, ws: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM tally_push WHERE workspace_id = ?1 AND status IN ('queued', 'sent'))",
        [ws],
        |r| r.get(0),
    )
}

async fn current_orders(state: &AppState, ws: String) -> ApiResult<Orders> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let p = pushes_waiting(c, &ws)?;
                tally::orders(c, &ws, now_ms(), p)
            })
        })
        .await
}

fn tally_state_json(t: &TallyState) -> String {
    let mut t = t.clone();
    t.companies.truncate(50);
    t.error = t.error.map(|e| clean(&e, 300));
    serde_json::to_string(&t).unwrap_or_else(|_| "{}".into())
}

/// "1.10.2" > "1.9.0", number by number.
fn newer(candidate: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| p.trim().parse().unwrap_or(0))
            .collect()
    };
    parse(candidate) > parse(current)
}

/// The current connector release, if the server operator published one: a signed offer in
/// `connector-release.json` in the data folder (made with `vahikosha-connector sign-release`).
/// Connectors check the signature themselves; the server only passes it on.
fn update_offer(data_dir: &std::path::Path, version: &str) -> Option<vk_tally::wire::UpdateOffer> {
    let bytes = std::fs::read(data_dir.join("connector-release.json")).ok()?;
    let offer: vk_tally::wire::UpdateOffer = serde_json::from_slice(&bytes).ok()?;
    newer(&offer.version, version).then_some(offer)
}

/// A join waits a week for its PC; after that the Owner ticks the company again.
pub const JOIN_WAIT_MS: i64 = 7 * 24 * 3600 * 1000;

/// Businesses this connector's PC was asked to join, each with a fresh one-time code. Only the
/// code's hash is kept, as for codes typed by hand; older unused codes for the business stop
/// working, so a code lost on the way is simply replaced on the next hello.
fn join_offers(
    tx: &rusqlite::Connection,
    connector_id: &str,
    now: i64,
) -> ApiResult<Vec<JoinOffer>> {
    let rows: Vec<(String, String, String)> = tx
        .prepare(
            "SELECT j.workspace_id, w.name, j.created_by FROM tally_join j JOIN workspace w ON w.id = j.workspace_id
             WHERE j.source_connector_id = ?1 AND j.done_at IS NULL AND j.created_at > ?2 AND w.deleted_at IS NULL
             ORDER BY j.created_at LIMIT 50",
        )?
        .query_map(params![connector_id, now - JOIN_WAIT_MS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (ws, name, by) in rows {
        tx.execute(
            "UPDATE tally_link_code SET expires_at = ?2 WHERE workspace_id = ?1 AND used_at IS NULL AND expires_at > ?2",
            params![ws, now],
        )?;
        let code = new_pairing_code();
        tx.execute(
            "INSERT INTO tally_link_code (code_sha256, workspace_id, created_by, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![code_hash(&code), ws, by, now, now + LINK_CODE_MS],
        )?;
        out.push(JoinOffer {
            workspace_id: ws,
            workspace_name: name,
            code,
        });
    }
    Ok(out)
}

/// Report in (what Tally on the PC looks like now) and get orders.
pub async fn hello(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Json(h): Json<Hello>,
) -> ApiResult<Json<Orders>> {
    let id = ctx.connector_id.clone();
    let tstate = tally_state_json(&h.tally);
    let offer = update_offer(&state.0.data_dir, &h.version);
    let join = state
        .db(move |s| {
            s.store.write(|tx| {
                tx.execute(
                    "UPDATE tally_connector SET last_seen_at = ?2, version = ?3, os = ?4, pc_name = ?5, tally_state = ?6 WHERE id = ?1",
                    params![id, now_ms(), clean(&h.version, 30), clean(&h.os, 60), clean(&h.pc_name, 60), tstate],
                )?;
                join_offers(tx, &id, now_ms())
            })
        })
        .await?;
    let mut o = current_orders(&state, ctx.workspace_id).await?;
    o.update = offer;
    o.join = join;
    Ok(Json(o))
}

/// Wait (up to 25 seconds) for something to do, so "Sync now" in the web app starts at once.
pub async fn wait(State(state): State<AppState>, ctx: ConnectorCtx) -> ApiResult<Json<Orders>> {
    let notify = tally::waiter(&state.0, &ctx.workspace_id);
    let woken = notify.notified();
    let o = current_orders(&state, ctx.workspace_id.clone()).await?;
    if o.sync_due || o.pushes_waiting {
        return Ok(Json(o));
    }
    let _ = tokio::time::timeout(tally::WAIT, woken).await;
    let id = ctx.connector_id.clone();
    let _ = state
        .db(move |s| {
            s.store.write(|tx| {
                tx.execute(
                    "UPDATE tally_connector SET last_seen_at = ?2 WHERE id = ?1",
                    params![id, now_ms()],
                )
                .map_err(ApiError::from)
            })
        })
        .await;
    Ok(Json(current_orders(&state, ctx.workspace_id).await?))
}

pub async fn start_run(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Json(req): Json<StartRun>,
) -> ApiResult<Json<RunStarted>> {
    let ws = ctx.workspace_id.clone();
    let res = state
        .db(move |s| {
            s.store.write(|tx| {
                let run_id =
                    tally::start_run(tx, &ctx.workspace_id, &ctx.connector_id, &req, now_ms())?;
                Ok(Json(RunStarted { run_id }))
            })
        })
        .await;
    // A wrong company is shown on the Tally screen, so the Owner knows why nothing syncs.
    if let Err(ApiError::Denied(code, msg)) = &res
        && (*code == "tally_company_changed" || *code == "tally_wrong_company")
    {
        let (code, msg) = (code.to_string(), msg.clone());
        let _ = state
            .db(move |s| {
                s.store.write(|tx| {
                    tx.execute(
                        "UPDATE tally_link SET last_error = ?2, last_error_code = ?3, last_attempt_at = ?4 WHERE workspace_id = ?1",
                        params![ws, msg, code, now_ms()],
                    )
                    .map_err(ApiError::from)
                })
            })
            .await;
    }
    res
}

pub async fn upload_rows(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Path(run_id): Path<String>,
    Json(rows): Json<Rows>,
) -> ApiResult<Json<Value>> {
    if rows.len() > vk_tally::wire::MAX_ROWS {
        return Err(ApiError::BadRequest(format!(
            "send at most {} rows at a time",
            vk_tally::wire::MAX_ROWS
        )));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = tally::apply_rows(tx, &ctx.workspace_id, &run_id, &rows, now_ms())?;
                Ok(Json(json!({ "applied": n })))
            })
        })
        .await
}

pub async fn upload_present(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Path(run_id): Path<String>,
    Json(p): Json<Present>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = tally::apply_present(tx, &ctx.workspace_id, &run_id, p, now_ms())?;
                Ok(Json(json!({ "marked_deleted": n })))
            })
        })
        .await
}

pub async fn finish_run(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Path(run_id): Path<String>,
    Json(f): Json<Finish>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                tally::finish_run(tx, &ctx.workspace_id, &run_id, &f, now_ms())?;
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await
}

// ---------- the web app's side ----------

pub(crate) fn connector_json(c: &rusqlite::Connection, ws: &str) -> ApiResult<Value> {
    let row = c
        .query_row(
            "SELECT t.id, t.pc_name, t.os, t.version, t.linked_at, t.last_seen_at, t.tally_state, u.display_name
             FROM tally_connector t LEFT JOIN app_user u ON u.id = t.linked_by
             WHERE t.workspace_id = ?1 AND t.status = 'active'",
            [ws],
            |r| {
                let ts: String = r.get(6)?;
                let last_seen: Option<i64> = r.get(5)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "pc_name": r.get::<_, String>(1)?,
                    "os": r.get::<_, Option<String>>(2)?,
                    "version": r.get::<_, Option<String>>(3)?,
                    "linked_at": r.get::<_, i64>(4)?,
                    "linked_by": r.get::<_, Option<String>>(7)?,
                    "last_seen_at": last_seen,
                    // The connector checks in at least every 30 seconds while it runs.
                    "online": last_seen.is_some_and(|t| now_ms() - t < 90_000),
                    "tally": serde_json::from_str::<Value>(&ts).unwrap_or(Value::Null),
                }))
            },
        )
        .optional()?;
    Ok(json!({ "connector": row }))
}

pub async fn get_connector(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| Ok(Json(s.store.read(|c| connector_json(c, &ws))?)))
        .await
}

/// Where to download the connector for the Tally PC: the release the operator published.
pub async fn get_download(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "manage")?;
    let offer = update_offer(&state.0.data_dir, "0.0.0");
    Ok(Json(json!({
        "download": offer.map(|o| json!({ "version": o.version, "url": o.url, "sha256": o.sha256 })),
    })))
}

pub async fn create_link_code(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "manage")?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                // Older unused codes stop working: only the newest code links.
                tx.execute(
                    "UPDATE tally_link_code SET expires_at = ?2 WHERE workspace_id = ?1 AND used_at IS NULL AND expires_at > ?2",
                    params![ctx.workspace_id, now],
                )?;
                let code = new_pairing_code();
                let expires = now + LINK_CODE_MS;
                tx.execute(
                    "INSERT INTO tally_link_code (code_sha256, workspace_id, created_by, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![code_hash(&code), ctx.workspace_id, ctx.auth.user_id, now, expires],
                )?;
                ctx.audit(tx, "tally.connector_code_created", "tally_link_code", None, json!({ "expires_at": expires }))?;
                Ok(Json(json!({ "code": code, "expires_at": expires })))
            })
        })
        .await
}

pub async fn unlink_connector(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "manage")?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                let id: Option<String> = tx
                    .query_row(
                        "SELECT id FROM tally_connector WHERE workspace_id = ?1 AND status = 'active'",
                        [&ctx.workspace_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let id = id.ok_or(ApiError::NotFound)?;
                tx.execute(
                    "UPDATE tally_connector SET status = 'unlinked', unlinked_at = ?2, unlinked_by = ?3 WHERE id = ?1",
                    params![id, now, ctx.auth.user_id],
                )?;
                tx.execute(
                    "UPDATE tally_sync_run SET status = 'failed', finished_at = ?2, error_code = 'connector_unlinked',
                        error = 'the Tally connector was unlinked'
                     WHERE workspace_id = ?1 AND status = 'running'",
                    params![ctx.workspace_id, now],
                )?;
                ctx.audit(tx, "tally.connector_unlinked", "tally_connector", Some(&id), json!({}))?;
                Ok(Json(json!({ "ok": true })))
            })
        })
        .await
}
