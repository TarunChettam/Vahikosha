//! Sync several Tally companies from one PC: the Owner ticks the companies open in Tally on the
//! linked PC, and each ticked company syncs into its own business. A new business is made for a
//! company that has none yet, and the PC links itself to it on its next check-in (no code to type).
//!
//! Nothing here writes to Tally.

use std::collections::HashSet;

use axum::Json;
use axum::extract::State;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::WorkspaceInput;
use super::companies::companies;
use super::workspaces::insert_workspace;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::tally::{self, load_link};
use crate::ws::WsCtx;

/// The PC linked to this business: its connector id, name and the companies open in its Tally.
struct Pc {
    id: String,
    name: String,
    open: Vec<vk_tally::wire::OpenCompany>,
}

fn this_pc(c: &Connection, ws: &str) -> ApiResult<Option<Pc>> {
    let row: Option<(String, String, String)> = c
        .query_row(
            "SELECT id, pc_name, tally_state FROM tally_connector WHERE workspace_id = ?1 AND status = 'active'",
            [ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(row.map(|(id, name, ts)| Pc {
        id,
        name,
        open: serde_json::from_str::<vk_tally::wire::TallyState>(&ts)
            .map(|t| t.companies)
            .unwrap_or_default(),
    }))
}

/// Does the business's chosen Tally company match this open company?
fn same_company(link: &tally::Link, name: &str, guid: &str) -> bool {
    match (&link.company_guid, &link.company_name) {
        (Some(g), _) if !g.is_empty() => g == guid,
        (_, Some(n)) => n == name,
        _ => false,
    }
}

fn active_pc_name(c: &Connection, ws: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT pc_name FROM tally_connector WHERE workspace_id = ?1 AND status = 'active'",
        [ws],
        |r| r.get(0),
    )
    .optional()
}

fn join_waiting(c: &Connection, ws: &str, now: i64) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM tally_join WHERE workspace_id = ?1 AND done_at IS NULL AND created_at > ?2)",
        params![ws, now - super::connector::JOIN_WAIT_MS],
        |r| r.get(0),
    )
}

/// The Tally companies open on this business's PC, each with the business it syncs into, and
/// the businesses it could sync into.
pub async fn list(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("tally", "manage")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let now = now_ms();
                let pc = this_pc(c, &ctx.workspace_id)?;
                let (_, list) = companies(c, &ctx)?;
                let mut businesses = Vec::new();
                let mut links = Vec::new();
                for co in &list {
                    if co.ctx.require("tally", "manage").is_err() {
                        continue;
                    }
                    let ws = &co.ctx.workspace_id;
                    let link = load_link(c, ws)?;
                    let pc_name = active_pc_name(c, ws)?;
                    businesses.push(json!({
                        "id": ws,
                        "name": co.name,
                        "tally_company": link.as_ref().and_then(|l| l.company_name.clone()),
                        "has_data": link.as_ref().is_some_and(|l| l.last_success_at.is_some()),
                        "pc_name": pc_name,
                        "same_pc": pc.as_ref().is_some_and(|p| pc_name.as_deref() == Some(p.name.as_str())),
                        "joining": join_waiting(c, ws, now)?,
                    }));
                    links.push((ws.clone(), co.name.clone(), link));
                }
                let open: Vec<Value> = pc
                    .as_ref()
                    .map(|p| {
                        p.open
                            .iter()
                            .map(|o| {
                                let hit = links.iter().find(|(_, _, l)| {
                                    l.as_ref().is_some_and(|l| same_company(l, &o.name, &o.guid))
                                });
                                json!({
                                    "name": o.name,
                                    "guid": o.guid,
                                    "books_from": o.books_from,
                                    "business_id": hit.map(|h| h.0.clone()),
                                    "business_name": hit.map(|h| h.1.clone()),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Json(json!({
                    "pc": pc.as_ref().map(|p| json!({ "name": p.name })),
                    "open": open,
                    "businesses": businesses,
                    "can_create": ctx.role_code == "owner",
                })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct Pick {
    name: String,
    guid: String,
    /// Sync into this existing business ...
    business_id: Option<String>,
    /// ... or into a new business with this name (the Tally company's name when left empty).
    new_name: Option<String>,
}

#[derive(Deserialize)]
pub struct Body {
    picks: Vec<Pick>,
}

/// Sync the ticked Tally companies, each into its own business.
pub async fn sync_picked(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<Body>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "manage")?;
    if b.picks.is_empty() || b.picks.len() > 50 {
        return Err(ApiError::BadRequest("tick 1 to 50 Tally companies".into()));
    }
    let (out, woken) = state
        .db(move |s| {
            s.store.write(|tx| {
                let now = now_ms();
                let pc = this_pc(tx, &ctx.workspace_id)?.ok_or_else(|| {
                    ApiError::Conflict("link the Tally PC to this business first".into())
                })?;
                let (org, list) = companies(tx, &ctx)?;
                let mut seen_guid = HashSet::new();
                let mut seen_ws = HashSet::new();
                let mut results = Vec::new();
                let mut woken = vec![ctx.workspace_id.clone()];
                for p in &b.picks {
                    let open = pc
                        .open
                        .iter()
                        .find(|o| o.guid == p.guid && o.name == p.name)
                        .ok_or_else(|| {
                            ApiError::Conflict(format!(
                                "\"{}\" is not open in Tally on {} now; open it in Tally and try again",
                                p.name, pc.name
                            ))
                        })?;
                    if !seen_guid.insert(open.guid.clone()) {
                        return Err(ApiError::BadRequest(format!("\"{}\" is ticked twice", open.name)));
                    }
                    // Which business: an existing one the user manages, or a new one.
                    let (ws, ws_name, created) = match p.business_id.as_deref().filter(|s| !s.is_empty()) {
                        Some(id) => {
                            let co = list
                                .iter()
                                .find(|c| c.ctx.workspace_id == id && c.ctx.require("tally", "manage").is_ok())
                                .ok_or(ApiError::Forbidden)?;
                            (id.to_string(), co.name.clone(), false)
                        }
                        None => {
                            if ctx.role_code != "owner" {
                                return Err(ApiError::Denied(
                                    "owner_only",
                                    "only the Owner can make a new business".into(),
                                ));
                            }
                            let name = p
                                .new_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|n| !n.is_empty())
                                .unwrap_or(open.name.trim())
                                .to_string();
                            let input = WorkspaceInput { name: name.clone(), ..Default::default() };
                            input.validate()?;
                            let id = insert_workspace(tx, &org, &input, &ctx.auth.user_id, &ctx.auth.device_id)?;
                            (id, name, true)
                        }
                    };
                    if !seen_ws.insert(ws.clone()) {
                        return Err(ApiError::BadRequest(format!(
                            "\"{ws_name}\" is chosen for two Tally companies; one business takes one company"
                        )));
                    }
                    // One Tally company feeds one business.
                    let others: Vec<(String, String, Option<String>, Option<String>)> = tx
                        .prepare(
                            "SELECT w.id, w.name, l.company_name, l.company_guid FROM tally_link l JOIN workspace w ON w.id = l.workspace_id
                             WHERE w.organisation_id = ?1 AND w.deleted_at IS NULL AND w.id <> ?2",
                        )?
                        .query_map(params![org, ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    if let Some(o) = others.iter().find(|o| match (&o.3, &o.2) {
                        (Some(g), _) if !g.is_empty() => *g == open.guid,
                        (_, Some(n)) => *n == open.name,
                        _ => false,
                    }) {
                        return Err(ApiError::Conflict(format!(
                            "\"{}\" already syncs into the business \"{}\"",
                            open.name, o.1
                        )));
                    }
                    // A business that already holds another company's data keeps it.
                    let old = load_link(tx, &ws)?;
                    let same = old.as_ref().is_some_and(|l| same_company(l, &open.name, &open.guid));
                    if let Some(l) = old.as_ref().filter(|l| !same && l.last_success_at.is_some()) {
                        return Err(ApiError::Conflict(format!(
                            "\"{}\" already holds data from the Tally company \"{}\"; choose another business or a new one",
                            ws_name,
                            l.company_name.clone().unwrap_or_default()
                        )));
                    }
                    if !same {
                        tx.execute(
                            "INSERT INTO tally_link (workspace_id, company_name, company_guid, created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?4)
                             ON CONFLICT (workspace_id) DO UPDATE SET
                                company_name = excluded.company_name, company_guid = excluded.company_guid,
                                enabled = 1, master_alter_id = 0, voucher_alter_id = 0, last_success_at = NULL,
                                last_full_at = NULL, last_error = NULL, last_error_code = NULL,
                                updated_at = excluded.updated_at, version = version + 1",
                            params![ws, open.name, open.guid, now],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE tally_link SET enabled = 1, company_guid = COALESCE(company_guid, ?2), updated_at = ?3, version = version + 1
                             WHERE workspace_id = ?1",
                            params![ws, open.guid, now],
                        )?;
                    }
                    // The PC joins the business unless it is already linked to it.
                    let joining = ws != ctx.workspace_id
                        && active_pc_name(tx, &ws)?.as_deref() != Some(pc.name.as_str());
                    if joining {
                        tx.execute("DELETE FROM tally_join WHERE workspace_id = ?1 AND done_at IS NULL", [&ws])?;
                        tx.execute(
                            "INSERT INTO tally_join (id, source_connector_id, workspace_id, created_by, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![new_id(), pc.id, ws, ctx.auth.user_id, now],
                        )?;
                    }
                    vk_store::audit::append(
                        tx,
                        &vk_store::audit::AuditEntry {
                            workspace_id: Some(&ws),
                            actor_user_id: Some(&ctx.auth.user_id),
                            actor_device_id: Some(&ctx.auth.device_id),
                            action: "tally.company_ticked",
                            entity_type: "tally_link",
                            entity_id: Some(&ws),
                            detail: json!({ "company": open.name, "pc": pc.name, "new_business": created, "joining": joining }),
                        },
                    )?;
                    woken.push(ws.clone());
                    results.push(json!({
                        "company": open.name,
                        "business_id": ws,
                        "business_name": ws_name,
                        "created": created,
                        "joining": joining,
                    }));
                }
                Ok::<_, ApiError>((Json(json!({ "results": results })), woken))
            })
        })
        .await?;
    for ws in woken {
        tally::wake(&state.0, &ws);
    }
    Ok(out)
}
