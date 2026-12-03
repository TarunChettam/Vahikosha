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
    BusinessOrders, Finish, Hello, LinkReply, LinkRequest, Orders, Present, Rows, RunStarted, StartRun,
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

/// A request from a linked, active connector. One PC link can feed several businesses: a call
/// names its business with the business header, and without it the call is for the link's own
/// business (older connectors, and links merged into another keep their own business).
#[derive(Debug, Clone)]
pub struct ConnectorCtx {
    pub connector_id: String,
    pub workspace_id: String,
}

/// The businesses a PC link feeds: its own business, and every business whose Tally setting
/// points to it. Deleted businesses are left out.
pub fn served(c: &rusqlite::Connection, connector_id: &str) -> rusqlite::Result<Vec<(String, String)>> {
    c.prepare(
        "SELECT w.id, w.name FROM workspace w WHERE w.deleted_at IS NULL AND (
            w.id = (SELECT workspace_id FROM tally_connector WHERE id = ?1)
            OR w.id IN (SELECT workspace_id FROM tally_link WHERE connector_id = ?1))
         ORDER BY w.id = (SELECT workspace_id FROM tally_connector WHERE id = ?1) DESC, w.name COLLATE NOCASE",
    )?
    .query_map([connector_id], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

/// The active PC link that feeds this business, if any.
pub fn connector_of(c: &rusqlite::Connection, ws: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT t.id FROM tally_connector t WHERE t.status = 'active' AND (
            t.id = (SELECT connector_id FROM tally_link WHERE workspace_id = ?1) OR t.workspace_id = ?1)
         ORDER BY t.workspace_id = ?1 LIMIT 1",
        [ws],
        |r| r.get(0),
    )
    .optional()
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
        let business = parts
            .headers
            .get(vk_tally::wire::BUSINESS_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let row: Option<(String, String, bool)> = state
            .db(move |s| {
                Ok(s.store.read(|c| {
                    // An active link, or one merged into an active link (it acts for that one).
                    let row: Option<(String, String)> = c
                        .query_row(
                            "SELECT COALESCE(m.id, t.id), t.workspace_id FROM tally_connector t
                             LEFT JOIN tally_connector m ON m.id = t.merged_into AND m.status = 'active'
                             WHERE t.id = ?1 AND t.secret_sha256 = ?2
                               AND (t.status = 'active' OR m.id IS NOT NULL)",
                            params![id, hash],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((cid, own)) = row else { return Ok::<_, rusqlite::Error>(None) };
                    match business {
                        None => Ok(Some((cid, own, true))),
                        Some(b) => {
                            let ok = served(c, &cid)?.iter().any(|(w, _)| *w == b);
                            Ok(Some((cid, b, ok)))
                        }
                    }
                })?)
            })
            .await?;
        let (connector_id, workspace_id, ok) = row.ok_or(ApiError::Denied(
            "connector_unlinked",
            "this connector is not linked to a business any more; link it again with a new code"
                .into(),
        ))?;
        if !ok {
            return Err(ApiError::Denied(
                "business_not_served",
                "this Tally PC no longer syncs that business; untick it or tick it again on the Tally page".into(),
            ));
        }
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
                // The new link feeds this business and everything the replaced link fed.
                for o in &old {
                    tx.execute("UPDATE tally_link SET connector_id = ?2 WHERE connector_id = ?1", params![o, id])?;
                    tx.execute("UPDATE tally_connector SET merged_into = NULL WHERE merged_into = ?1", [o])?;
                }
                tx.execute("UPDATE tally_link SET connector_id = ?2 WHERE workspace_id = ?1", params![ws, id])?;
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

/// Orders for every business this PC link feeds (its own first).
async fn all_orders(state: &AppState, connector_id: String) -> ApiResult<Vec<BusinessOrders>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let now = now_ms();
                let mut out = Vec::new();
                for (ws, name) in served(c, &connector_id)? {
                    let p = pushes_waiting(c, &ws)?;
                    out.push(BusinessOrders { orders: tally::orders(c, &ws, now, p)?, workspace_id: ws, workspace_name: name });
                }
                Ok::<_, ApiError>(out)
            })
        })
        .await
}

/// "Chittam Enterprises - 2025" -> ("Chittam Enterprises", 2025).
fn name_and_year(name: &str) -> Option<(String, i32)> {
    let (base, year) = name.trim().rsplit_once('-')?;
    let year = year.trim();
    if year.len() != 4 || !year.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let base = base.trim_end();
    let y: i32 = year.parse().ok()?;
    (!base.is_empty()).then(|| (base.to_string(), y))
}

/// New financial year: a business syncing "Name - 2025" moves by itself to the newest
/// "Name - 2026" (or later) open in Tally on its PC, once that company has entries and no other
/// business takes it (the same rule as the Chittam app). Tally gives the new company new ledgers,
/// so the online copy is read again from the start; Tally itself keeps everything.
fn switch_years(tx: &rusqlite::Transaction<'_>, connector_id: &str, open: &[vk_tally::wire::OpenCompany], now: i64) -> ApiResult<Vec<String>> {
    let mut switched = Vec::new();
    for (ws, _) in served(tx, connector_id)? {
        let Some(l) = tally::load_link(tx, &ws)? else { continue };
        let Some(current) = l.company_name.clone() else { continue };
        let Some((base, year)) = name_and_year(&current) else { continue };
        let newer = open
            .iter()
            .filter(|o| o.last_voucher_date.as_deref().is_some_and(|d| !d.is_empty()))
            .filter_map(|o| name_and_year(&o.name).map(|(b, y)| (o, b, y)))
            .filter(|(_, b, y)| b.eq_ignore_ascii_case(&base) && *y > year)
            .max_by_key(|(_, _, y)| *y)
            .map(|(o, _, _)| o.clone());
        let Some(newer) = newer else { continue };
        if tally::running_run(tx, &ws, now)?.is_some() {
            continue;
        }
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM tally_link l JOIN workspace w ON w.id = l.workspace_id
              WHERE w.organisation_id = (SELECT organisation_id FROM workspace WHERE id = ?1) AND w.deleted_at IS NULL
                AND l.workspace_id <> ?1 AND (l.company_guid = ?2 OR l.company_name = ?3))",
            params![ws, newer.guid, newer.name],
            |r| r.get(0),
        )?;
        if taken {
            continue;
        }
        tally::mirror::clear(tx, &ws)?;
        super::tally::rebuild_outstanding(tx, &ws)?;
        tx.execute(
            "UPDATE tally_link SET company_name = ?2, company_guid = ?3, master_alter_id = 0, voucher_alter_id = 0,
                last_success_at = NULL, last_full_at = NULL, last_error = NULL, last_error_code = NULL,
                year_switched_from = ?4, year_switched_at = ?5, updated_at = ?5, version = version + 1
             WHERE workspace_id = ?1",
            params![ws, newer.name, newer.guid, current, now],
        )?;
        audit::append(
            tx,
            &AuditEntry {
                workspace_id: Some(&ws),
                actor_user_id: None,
                actor_device_id: None,
                action: "tally.year_switched",
                entity_type: "tally_link",
                entity_id: Some(&ws),
                detail: json!({ "from": current, "to": newer.name }),
            },
        )?;
        switched.push(ws);
    }
    Ok(switched)
}

/// Report in (what Tally on the PC looks like now) and get orders for every business it feeds.
pub async fn hello(
    State(state): State<AppState>,
    ctx: ConnectorCtx,
    Json(h): Json<Hello>,
) -> ApiResult<Json<Orders>> {
    let id = ctx.connector_id.clone();
    let tstate = tally_state_json(&h.tally);
    let offer = update_offer(&state.0.data_dir, &h.version);
    let open = if h.tally.reachable { h.tally.companies.clone() } else { Vec::new() };
    let switched = state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                tx.execute(
                    "UPDATE tally_connector SET last_seen_at = ?2, version = ?3, os = ?4, pc_name = ?5, tally_state = ?6 WHERE id = ?1",
                    params![id, now, clean(&h.version, 30), clean(&h.os, 60), clean(&h.pc_name, 60), tstate],
                )?;
                switch_years(tx, &id, &open, now)
            })
        })
        .await?;
    for ws in &switched {
        tally::wake(&state.0, ws);
    }
    let mut o = current_orders(&state, ctx.workspace_id).await?;
    o.update = offer;
    o.businesses = all_orders(&state, ctx.connector_id).await?;
    Ok(Json(o))
}

/// Wait (up to 25 seconds) for something to do in any business this PC link feeds, so "Sync now"
/// or "Push to Tally" in the web app starts at once.
pub async fn wait(State(state): State<AppState>, ctx: ConnectorCtx) -> ApiResult<Json<Orders>> {
    let cid = ctx.connector_id.clone();
    let list = state.db(move |s| Ok(s.store.read(|c| served(c, &cid))?)).await?;
    // Listen to every business before looking, so a press in between is not missed.
    let notifies: Vec<_> = list.iter().map(|(ws, _)| tally::waiter(&state.0, ws)).collect();
    let mut futs: Vec<_> = notifies.iter().map(|n| Box::pin(n.notified())).collect();
    for f in futs.iter_mut() {
        f.as_mut().enable();
    }
    let woken = std::future::poll_fn(|cx| {
        for f in futs.iter_mut() {
            if f.as_mut().poll(cx).is_ready() {
                return std::task::Poll::Ready(());
            }
        }
        std::task::Poll::Pending
    });
    let busy = all_orders(&state, ctx.connector_id.clone())
        .await?
        .iter()
        .any(|b| b.orders.sync_due || b.orders.pushes_waiting);
    if !busy {
        let _ = tokio::time::timeout(tally::WAIT, woken).await;
    }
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
    let Some(cid) = connector_of(c, ws)? else {
        return Ok(json!({ "connector": null }));
    };
    let businesses: Vec<String> = served(c, &cid)?.into_iter().map(|(_, n)| n).collect();
    let row = c
        .query_row(
            "SELECT t.id, t.pc_name, t.os, t.version, t.linked_at, t.last_seen_at, t.tally_state, u.display_name, t.workspace_id = ?2
             FROM tally_connector t LEFT JOIN app_user u ON u.id = t.linked_by
             WHERE t.id = ?1",
            params![cid, ws],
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
                    // The PC was linked from this business (unlinking it stops every business).
                    "home": r.get::<_, bool>(8)?,
                    "businesses": businesses,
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
                let id = connector_of(tx, &ctx.workspace_id)?.ok_or(ApiError::NotFound)?;
                let home: bool = tx.query_row("SELECT workspace_id = ?2 FROM tally_connector WHERE id = ?1", params![id, ctx.workspace_id], |r| r.get(0))?;
                if !home {
                    // The PC was linked from another business: only this business stops syncing.
                    tx.execute("UPDATE tally_link SET connector_id = NULL WHERE workspace_id = ?1", [&ctx.workspace_id])?;
                    ctx.audit(tx, "tally.business_unticked", "tally_connector", Some(&id), json!({}))?;
                    return Ok(Json(json!({ "ok": true, "stopped": "business" })));
                }
                tx.execute("UPDATE tally_link SET connector_id = NULL WHERE connector_id = ?1", [&id])?;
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
