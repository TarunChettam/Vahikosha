//! Routes (beats), daily visit plans and field visits, kept in Vahikosha only.
//!
//! Tarun's answers (4 Dec 2026), binding here:
//! - Location is taken only at visit check-in: one reading, at that moment, with its accuracy.
//!   Never continuously, never in the background, never at check-out. The server stores what the
//!   phone read and works out the distance from the party's saved location; it never asks for more.
//! - Phones with no signal record visits. The phone makes the visit's ID, so a resend stores one
//!   visit, and says the India date it saved it (`written_at`). Late arrivals are accepted and the
//!   delay is kept in the audit log, like offline sales documents.
//! - No new roles. Owner and Administrator do everything; a Salesperson has routes.view (Own) and a
//!   Collection Executive routes.view and routes.edit (Own).
//! - Nothing in this module writes to Tally. Ever.
//!
//! Who may do what:
//! - Routes belong to one business. routes.view shows them (Own: routes assigned to me); creating
//!   needs routes.create, changing and archiving routes.edit at Branch or Workspace scope, choosing
//!   the person routes.assign. Stops are shown only for parties in the viewer's routes.view scope;
//!   stops a person cannot see are kept untouched when they replace the list.
//! - A visit plan is one person's day across the organisation. A person sees and changes their own
//!   plan (routes.view in the stop's business, party in their scope); routes.assign holders make
//!   and change plans for others (stops in businesses where they hold routes.assign, parties in
//!   the plan person's scope there).
//! - A person records visits for themselves at parties in their routes.view scope. Own visits are
//!   always visible; others' with routes.view at Branch or Workspace scope (for those parties).
//!   Changing a visit's outcome or cancelling it: the person on the same India day, or routes.edit
//!   (Own: their own visits; Branch/Workspace: visits at parties in that scope).
//! - Coordinates of a visit: only the visit's person and managers (routes.assign or routes.edit at
//!   Workspace scope in that business). Everyone else sees only whether it was far from the shop.
//!   A party's saved location is shown to parties.view holders.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use super::companies::{Company, companies};
use super::followups::{self, client_id};
use super::money::party_ledger_name;
use crate::error::{ApiError, ApiResult};
use crate::perms::Scope;
use crate::state::AppState;
use crate::ws::WsCtx;

pub const OUTCOMES: &[&str] = &["order_taken", "payment_collected", "follow_up", "no_order", "shop_closed", "not_met", "other"];
pub const LOCATION_STATUSES: &[&str] = &["ok", "denied", "unavailable", "timeout"];
pub const DAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
pub const LINK_KINDS: &[&str] = &["order", "money", "followup"];
/// A visit further than this from the party's saved location is flagged (shown, never blocks).
pub const FAR_M: f64 = 300.0;
/// "Set shop location from this visit" needs a reading at least this good.
pub const SET_LOCATION_MAX_ACCURACY_M: f64 = 100.0;
const MAX_STOPS: usize = 300;
const MAX_LINKS: usize = 20;
const MAX_LIST: usize = 500;
const MAX_PARTY_VISITS: usize = 200;
/// GET /visits with neither `from` nor `to` lists this many days, ending today.
const DEFAULT_LIST_DAYS: i64 = 30;
const PACK_PARTIES: usize = 3000;
/// A plan's date may be at most this many days before or after today.
const MAX_PLAN_DAYS: i64 = 365;
/// A check-in may be at most a day ahead of the server's clock (phone clocks drift).
const AHEAD_MS: i64 = 86_400_000;
/// Nothing before 1 Jan 2020 is a real check-in.
const EARLIEST_MS: i64 = 1_577_836_800_000;
/// Words that are routes under /visits/, so never a visit's ID.
const RESERVED_IDS: &[&str] = &["offline-pack"];
/// Audit detail keys that are safe to show anyone who can see the visit (never coordinates).
const SAFE_KEYS: &[&str] = &[
    "outcome", "note", "next_visit_on", "reason", "changed", "old", "new", "offline", "written_at", "delay_days", "far", "location_status",
    "links_added", "follow_up_id", "plan_stop_dropped", "checked_out_at",
];

// ---------- small helpers ----------

fn text(v: &Option<String>, max: usize) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.chars().count() > max => Err(ApiError::BadRequest(format!("keep it under {max} characters"))),
        Some(s) => Ok(Some(s.to_string())),
    }
}

fn date_opt(v: &Option<String>) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(d) if books::valid_date(d) => Ok(Some(d.to_string())),
        Some(_) => Err(ApiError::BadRequest("dates must be YYYY-MM-DD".into())),
    }
}

fn within_window(d: &str, what: &str) -> ApiResult<()> {
    let gap = books::days_between(&books::india_today(now_ms()), d).unwrap_or(i64::MAX);
    if gap.abs() > MAX_PLAN_DAYS {
        return Err(ApiError::BadRequest(format!("the {what} must be within {MAX_PLAN_DAYS} days of today")));
    }
    Ok(())
}

/// Start of an India day in ms.
fn day_start_ms(d: &str) -> Option<i64> {
    let date = books::parse_date(d)?;
    Some(date.midnight().assume_utc().unix_timestamp() * 1000 - 19_800_000)
}

/// IDs made by the server are safe to place in SQL text; anything else is refused.
fn safe_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn person(c: &Connection, id: Option<&str>) -> rusqlite::Result<Value> {
    let Some(id) = id else { return Ok(Value::Null) };
    let name: Option<String> = c.query_row("SELECT display_name FROM app_user WHERE id = ?1", [id], |r| r.get(0)).optional()?;
    Ok(json!({ "id": id, "name": name }))
}

/// A field that may be absent (keep), null (clear) or a value (set).
fn double<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Ok(Some(Option::deserialize(d)?))
}

/// Great-circle distance in metres (haversine, mean Earth radius).
pub fn distance_m(lat1: f64, lng1: f64, lat2: f64, lng2: f64) -> f64 {
    const R: f64 = 6_371_008.8;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lng2 - lng1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * R * a.sqrt().min(1.0).asin()
}

fn days_text(days: &[String]) -> ApiResult<Option<String>> {
    let mut set = HashSet::new();
    for d in days {
        let d = d.trim().to_ascii_lowercase();
        let d: String = d.chars().take(3).collect();
        if !DAYS.contains(&d.as_str()) {
            return Err(ApiError::BadRequest("days are mon, tue, wed, thu, fri, sat or sun".into()));
        }
        set.insert(d);
    }
    let ordered: Vec<&str> = DAYS.iter().copied().filter(|d| set.contains(*d)).collect();
    Ok((!ordered.is_empty()).then(|| ordered.join(",")))
}

fn days_json(days: &Option<String>) -> Value {
    json!(days.as_deref().map(|d| d.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>()).unwrap_or_default())
}

// ---------- who may do what, per company ----------

struct Access {
    me: String,
    org: String,
    anchor: String,
    cos: Vec<Company>,
}

impl Access {
    fn load(c: &Connection, ctx: &WsCtx) -> ApiResult<Access> {
        let (org, cos) = companies(c, ctx)?;
        Ok(Access { me: ctx.auth.user_id.clone(), org, anchor: ctx.workspace_id.clone(), cos })
    }

    fn co(&self, ws: &str) -> Option<&Company> {
        self.cos.iter().find(|c| c.ctx.workspace_id == ws)
    }

    fn scope(&self, ws: &str, module: &str, action: &str) -> Option<Scope> {
        self.co(ws).and_then(|c| c.ctx.perms.scope(module, action))
    }

    fn has(&self, ws: &str, module: &str, action: &str) -> bool {
        self.scope(ws, module, action).is_some()
    }

    fn any(&self, module: &str, action: &str) -> bool {
        self.cos.iter().any(|co| co.ctx.perms.allows(module, action))
    }

    fn party_scope(&self, ws: &str, module: &str, action: &str) -> Option<PartyScope> {
        let co = self.co(ws)?;
        co.ctx.perms.scope(module, action).map(|s| PartyScope::new(&co.ctx, s))
    }

    /// May this person do `module.action` for this party in this business (scope included)?
    fn allows(&self, c: &Connection, ws: &str, party: &str, module: &str, action: &str) -> rusqlite::Result<bool> {
        match self.party_scope(ws, module, action) {
            Some(ps) => ps.allows_party(c, ws, party),
            None => Ok(false),
        }
    }

    /// Managers see coordinates: routes.assign or routes.edit at Workspace scope.
    fn manager(&self, ws: &str) -> bool {
        self.scope(ws, "routes", "assign") == Some(Scope::Workspace) || self.scope(ws, "routes", "edit") == Some(Scope::Workspace)
    }

    /// Changing routes: routes.edit at Branch or Workspace scope (Own routes.edit is for visits).
    fn route_editor(&self, ws: &str) -> Option<PartyScope> {
        self.party_scope(ws, "routes", "edit").filter(|ps| ps.scope != Scope::Own)
    }

    fn company(&self, ws: &str) -> Value {
        json!({ "id": ws, "name": self.co(ws).map(|c| c.name.clone()) })
    }

    fn audit(&self, c: &Connection, ws: &str, action: &str, entity_type: &str, id: &str, detail: Value) -> ApiResult<()> {
        let co = self.co(ws).ok_or(ApiError::NotFound)?;
        co.ctx.audit(c, action, entity_type, Some(id), detail)
    }

    /// SQL condition on a visit `v` joined to its party `p`: visible to this person.
    fn visit_vis_sql(&self) -> String {
        let me = if safe_id(&self.me) { self.me.as_str() } else { "-" };
        let ors: Vec<String> = self
            .cos
            .iter()
            .filter(|co| safe_id(&co.ctx.workspace_id))
            .map(|co| {
                let ws = &co.ctx.workspace_id;
                match co.ctx.perms.scope("routes", "view") {
                    Some(s) if s != Scope::Own => {
                        format!("(v.workspace_id = '{ws}' AND (v.person_id = '{me}' OR {}))", PartyScope::new(&co.ctx, s).sql())
                    }
                    _ => format!("(v.workspace_id = '{ws}' AND v.person_id = '{me}')"),
                }
            })
            .collect();
        if ors.is_empty() { "0".into() } else { format!("({})", ors.join(" OR ")) }
    }
}

/// Another member's scope for `module.action` in one business (the plan person's, for stops).
fn member_scope(c: &Connection, ws: &str, user: &str, module: &str, action: &str) -> rusqlite::Result<Option<PartyScope>> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT m.id, rp.scope FROM workspace_member m JOIN workspace w ON w.id = m.workspace_id
             JOIN role_permission rp ON rp.role_id = m.role_id AND rp.module = ?3 AND rp.action = ?4
             WHERE m.workspace_id = ?1 AND m.user_id = ?2 AND m.status = 'active' AND w.deleted_at IS NULL",
            params![ws, user, module, action],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((member, scope)) = row else { return Ok(None) };
    let Some(scope) = Scope::parse(&scope) else { return Ok(None) };
    let branches: Vec<String> =
        c.prepare("SELECT branch_id FROM member_branch WHERE member_id = ?1")?.query_map([&member], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(PartyScope { scope, user_id: user.to_string(), branches }))
}

fn active_member(c: &Connection, ws: &str, user: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM workspace_member WHERE workspace_id = ?1 AND user_id = ?2 AND status = 'active')",
        params![ws, user],
        |r| r.get(0),
    )
}

fn in_org(c: &Connection, org: &str, user: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM workspace_member m JOIN workspace w ON w.id = m.workspace_id
                        WHERE w.organisation_id = ?1 AND m.user_id = ?2 AND m.status = 'active' AND w.deleted_at IS NULL)",
        params![org, user],
        |r| r.get(0),
    )
}

fn party_name(c: &Connection, ws: &str, party: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT name FROM party WHERE id = ?1 AND workspace_id = ?2", params![party, ws], |r| r.get(0)).optional()
}

// =====================================================================================
// Routes
// =====================================================================================

#[derive(Debug, Clone)]
struct RouteRow {
    id: String,
    ws: String,
    name: String,
    days: Option<String>,
    assigned_to: Option<String>,
    assigned_name: Option<String>,
    notes: Option<String>,
    archived_at: Option<i64>,
    created_at: i64,
    created_by: String,
    updated_at: i64,
    updated_by: Option<String>,
    version: i64,
}

const ROUTE_SELECT: &str = "SELECT r.id, r.workspace_id, r.name, r.days, r.assigned_to, u.display_name, r.notes, r.archived_at, r.created_at, r.created_by,
    r.updated_at, r.updated_by, r.version FROM route r LEFT JOIN app_user u ON u.id = r.assigned_to";

fn route_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RouteRow> {
    Ok(RouteRow {
        id: r.get(0)?,
        ws: r.get(1)?,
        name: r.get(2)?,
        days: r.get(3)?,
        assigned_to: r.get(4)?,
        assigned_name: r.get(5)?,
        notes: r.get(6)?,
        archived_at: r.get(7)?,
        created_at: r.get(8)?,
        created_by: r.get(9)?,
        updated_at: r.get(10)?,
        updated_by: r.get(11)?,
        version: r.get(12)?,
    })
}

fn route_visible(acc: &Access, r: &RouteRow) -> bool {
    match acc.scope(&r.ws, "routes", "view") {
        Some(Scope::Own) => r.assigned_to.as_deref() == Some(acc.me.as_str()),
        Some(_) => true,
        None => false,
    }
}

fn load_route(c: &Connection, acc: &Access, id: &str) -> ApiResult<RouteRow> {
    let r = c.query_row(&format!("{ROUTE_SELECT} WHERE r.id = ?1"), [id], route_row).optional()?.ok_or(ApiError::NotFound)?;
    if !route_visible(acc, &r) {
        return Err(ApiError::NotFound);
    }
    Ok(r)
}

/// (party id, position, visible to this scope) for every stop of a route, in order.
fn route_stop_ids(c: &Connection, route: &str, ps: Option<&PartyScope>) -> rusqlite::Result<Vec<(String, bool)>> {
    let vis = ps.map(|p| p.sql()).unwrap_or_else(|| "0".into());
    c.prepare(&format!("SELECT s.party_id, IFNULL({vis}, 0) FROM route_stop s JOIN party p ON p.id = s.party_id WHERE s.route_id = ?1 ORDER BY s.position"))?
        .query_map([route], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

fn route_stops_json(c: &Connection, route: &str, ps: Option<&PartyScope>) -> rusqlite::Result<(Vec<Value>, i64)> {
    let vis = ps.map(|p| p.sql()).unwrap_or_else(|| "0".into());
    let rows: Vec<(Value, bool)> = c
        .prepare(&format!(
            "SELECT s.party_id, s.position, p.name, p.city, COALESCE(NULLIF(l.mobile, ''), NULLIF(l.phone, ''), p.phone), p.lat IS NOT NULL,
                    p.archived_at IS NOT NULL, IFNULL({vis}, 0)
             FROM route_stop s JOIN party p ON p.id = s.party_id
             LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
             WHERE s.route_id = ?1 ORDER BY s.position"
        ))?
        .query_map([route], |r| {
            Ok((
                json!({
                    "party_id": r.get::<_, String>(0)?,
                    "position": r.get::<_, i64>(1)?,
                    "party": { "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(2)?, "city": r.get::<_, Option<String>>(3)?,
                               "phone": r.get::<_, Option<String>>(4)?, "archived": r.get::<_, bool>(6)? },
                    "location_set": r.get::<_, bool>(5)?,
                }),
                r.get::<_, bool>(7)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let hidden = rows.iter().filter(|(_, v)| !v).count() as i64;
    Ok((rows.into_iter().filter(|(_, v)| *v).map(|(j, _)| j).collect(), hidden))
}

fn route_json(c: &Connection, acc: &Access, r: &RouteRow, with_stops: bool) -> ApiResult<Value> {
    let ps = acc.party_scope(&r.ws, "routes", "view");
    let (stops, hidden) = route_stops_json(c, &r.id, ps.as_ref())?;
    let live = r.archived_at.is_none();
    let editor = acc.route_editor(&r.ws).is_some();
    let mut v = json!({
        "id": r.id,
        "workspace_id": r.ws,
        "company": acc.company(&r.ws),
        "name": r.name,
        "days": days_json(&r.days),
        "assigned_to": r.assigned_to.as_ref().map(|id| json!({ "id": id, "name": r.assigned_name })),
        "notes": r.notes,
        "archived": !live,
        "archived_at": r.archived_at,
        "stops_count": stops.len(),
        "hidden_stops": hidden,
        "updated_at": r.updated_at,
        "version": r.version,
        "can": { "edit": editor && live, "archive": editor && live, "assign": live && acc.has(&r.ws, "routes", "assign") },
    });
    if with_stops {
        v["stops"] = json!(stops);
        v["created_at"] = json!(r.created_at);
        v["created_by"] = person(c, Some(&r.created_by))?;
        v["updated_by"] = person(c, r.updated_by.as_deref())?;
    }
    Ok(v)
}

#[derive(Deserialize, Default)]
pub struct RouteListQuery {
    workspace_id: Option<String>,
    archived: Option<String>,
    assigned_to: Option<String>,
    day: Option<String>,
    q: Option<String>,
}

pub async fn list_routes(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<RouteListQuery>) -> ApiResult<Json<Value>> {
    let day = match q.day.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        None => None,
        Some(d) if DAYS.contains(&d.to_ascii_lowercase().as_str()) => Some(d.to_ascii_lowercase()),
        Some(_) => return Err(ApiError::BadRequest("day is mon, tue, wed, thu, fri, sat or sun".into())),
    };
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                if !acc.any("routes", "view") {
                    return Err(ApiError::Forbidden);
                }
                let with_archived = matches!(q.archived.as_deref(), Some("1" | "true" | "yes"));
                let needle = q.q.as_deref().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty());
                let mut out = Vec::new();
                for co in &acc.cos {
                    let ws = &co.ctx.workspace_id;
                    if q.workspace_id.as_deref().is_some_and(|w| !w.is_empty() && w != ws) || !co.ctx.perms.allows("routes", "view") {
                        continue;
                    }
                    let rows: Vec<RouteRow> = c
                        .prepare(&format!(
                            "{ROUTE_SELECT} WHERE r.workspace_id = ?1 AND (?2 OR r.archived_at IS NULL) AND (?3 = '' OR r.assigned_to = ?3)
                             ORDER BY r.archived_at IS NOT NULL, r.name COLLATE NOCASE"
                        ))?
                        .query_map(params![ws, with_archived, q.assigned_to.clone().unwrap_or_default()], route_row)?
                        .collect::<rusqlite::Result<_>>()?;
                    for r in rows {
                        if !route_visible(&acc, &r) {
                            continue;
                        }
                        if let Some(d) = &day
                            && r.days.as_deref().is_some_and(|ds| !ds.split(',').any(|x| x == d))
                        {
                            continue;
                        }
                        if let Some(t) = &needle
                            && !r.name.to_lowercase().contains(t.as_str())
                        {
                            continue;
                        }
                        out.push(route_json(c, &acc, &r, false)?);
                    }
                }
                Ok(Json(json!({ "routes": out, "can_create": acc.any("routes", "create") })))
            })
        })
        .await
}

pub async fn get_route(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let r = load_route(c, &acc, &id)?;
                Ok(Json(route_json(c, &acc, &r, true)?))
            })
        })
        .await
}

/// Ordered parties for a route: each a party of this business in the writer's scope, once.
fn clean_route_stops(c: &Connection, ws: &str, ps: &PartyScope, stops: &[String]) -> ApiResult<Vec<String>> {
    if stops.len() > MAX_STOPS {
        return Err(ApiError::BadRequest(format!("a route holds at most {MAX_STOPS} parties")));
    }
    let mut seen = HashSet::new();
    for p in stops {
        if !seen.insert(p.as_str()) {
            return Err(ApiError::BadRequest("a party can appear only once on a route".into()));
        }
        if p.len() > 64 || !ps.allows_party(c, ws, p)? {
            return Err(ApiError::BadRequest("choose parties of this company that you can see".into()));
        }
    }
    Ok(stops.to_vec())
}

fn write_route_stops(c: &Connection, route: &str, stops: &[String]) -> rusqlite::Result<()> {
    c.execute("DELETE FROM route_stop WHERE route_id = ?1", [route])?;
    for (i, p) in stops.iter().enumerate() {
        c.execute("INSERT INTO route_stop (route_id, party_id, position) VALUES (?1, ?2, ?3)", params![route, p, i as i64])?;
    }
    Ok(())
}

fn check_assignee(c: &Connection, ws: &str, user: &str) -> ApiResult<()> {
    if user.len() > 64 || !active_member(c, ws, user)? {
        return Err(ApiError::BadRequest("that person is not in this company".into()));
    }
    Ok(())
}

fn name_taken(c: &Connection, ws: &str, name: &str, except: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM route WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND archived_at IS NULL AND id <> ?3)",
        params![ws, name, except],
        |r| r.get(0),
    )
}

#[derive(Deserialize)]
pub struct RouteInput {
    workspace_id: Option<String>,
    name: Option<String>,
    #[serde(default)]
    days: Vec<String>,
    assigned_to: Option<String>,
    notes: Option<String>,
    #[serde(default)]
    stops: Vec<String>,
}

pub async fn create_route(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<RouteInput>) -> ApiResult<Json<Value>> {
    let name = text(&b.name, 120)?.ok_or_else(|| ApiError::BadRequest("give the route a name".into()))?;
    let days = days_text(&b.days)?;
    let notes = text(&b.notes, 2000)?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let ws = b.workspace_id.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| ctx.workspace_id.clone());
                if acc.co(&ws).is_none() {
                    return Err(ApiError::NotFound);
                }
                let Some(ps) = acc.party_scope(&ws, "routes", "create") else { return Err(ApiError::Forbidden) };
                let assigned = b.assigned_to.clone().filter(|a| !a.is_empty());
                if let Some(a) = &assigned {
                    if !acc.has(&ws, "routes", "assign") {
                        return Err(ApiError::Forbidden);
                    }
                    check_assignee(tx, &ws, a)?;
                }
                if name_taken(tx, &ws, &name, "")? {
                    return Err(ApiError::Conflict(format!("{name} is already a route here")));
                }
                let stops = clean_route_stops(tx, &ws, &ps, &b.stops)?;
                let id = new_id();
                let now = now_ms();
                tx.execute(
                    "INSERT INTO route (id, workspace_id, name, days, assigned_to, notes, created_at, created_by, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?7, ?8)",
                    params![id, ws, name, days, assigned, notes, now, acc.me],
                )?;
                write_route_stops(tx, &id, &stops)?;
                acc.audit(tx, &ws, "route.created", "route", &id, json!({
                    "name": name, "days": days, "assigned_to": assigned, "stops": stops,
                }))?;
                let r = load_route(tx, &acc, &id).or_else(|_| tx.query_row(&format!("{ROUTE_SELECT} WHERE r.id = ?1"), [&id], route_row).map_err(ApiError::from))?;
                Ok(Json(route_json(tx, &acc, &r, true)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct RoutePatch {
    version: Option<i64>,
    name: Option<String>,
    days: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double")]
    assigned_to: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    notes: Option<Option<String>>,
    stops: Option<Vec<String>>,
}

pub async fn update_route(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>, Json(b): Json<RoutePatch>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let r = load_route(tx, &acc, &id)?;
                let Some(ps) = acc.route_editor(&r.ws) else { return Err(ApiError::Forbidden) };
                match b.version {
                    None => return Err(ApiError::BadRequest("send the version you are changing".into())),
                    Some(v) if v != r.version => return Err(ApiError::Conflict("someone else changed this route. Open it again to see the latest.".into())),
                    _ => {}
                }
                if r.archived_at.is_some() {
                    return Err(ApiError::Conflict("this route is archived".into()));
                }
                let mut changed: Vec<&str> = Vec::new();
                let mut old = serde_json::Map::new();
                let mut new = serde_json::Map::new();
                let mut name = r.name.clone();
                if let Some(n) = &b.name {
                    let n = text(&Some(n.clone()), 120)?.ok_or_else(|| ApiError::BadRequest("give the route a name".into()))?;
                    if n != r.name {
                        if name_taken(tx, &r.ws, &n, &r.id)? {
                            return Err(ApiError::Conflict(format!("{n} is already a route here")));
                        }
                        changed.push("name");
                        old.insert("name".into(), json!(r.name));
                        new.insert("name".into(), json!(n));
                        name = n;
                    }
                }
                let mut days = r.days.clone();
                if let Some(d) = &b.days {
                    let d = days_text(d)?;
                    if d != r.days {
                        changed.push("days");
                        old.insert("days".into(), json!(r.days));
                        new.insert("days".into(), json!(d));
                        days = d;
                    }
                }
                let mut assigned = r.assigned_to.clone();
                if let Some(a) = &b.assigned_to {
                    let a = a.clone().filter(|a| !a.is_empty());
                    if a != r.assigned_to {
                        if !acc.has(&r.ws, "routes", "assign") {
                            return Err(ApiError::Forbidden);
                        }
                        if let Some(u) = &a {
                            check_assignee(tx, &r.ws, u)?;
                        }
                        changed.push("assigned_to");
                        old.insert("assigned_to".into(), json!(r.assigned_to));
                        new.insert("assigned_to".into(), json!(a));
                        assigned = a;
                    }
                }
                let mut notes = r.notes.clone();
                if let Some(n) = &b.notes {
                    let n = text(n, 2000)?;
                    if n != r.notes {
                        changed.push("notes");
                        old.insert("notes".into(), json!(r.notes));
                        new.insert("notes".into(), json!(n));
                        notes = n;
                    }
                }
                let mut detail = json!({ "name": name });
                if let Some(stops) = &b.stops {
                    let wanted = clean_route_stops(tx, &r.ws, &ps, stops)?;
                    // Stops this editor cannot see stay, after the ones they set.
                    let current = route_stop_ids(tx, &r.id, Some(&ps))?;
                    let kept: Vec<String> = current.iter().filter(|(_, v)| !v).map(|(p, _)| p.clone()).collect();
                    let mut all = wanted.clone();
                    all.extend(kept.iter().cloned());
                    let before: Vec<String> = current.iter().map(|(p, _)| p.clone()).collect();
                    if all != before {
                        changed.push("stops");
                        // The whole old list is kept in the audit log.
                        detail["old_stops"] = json!(before);
                        detail["new_stops"] = json!(all);
                        write_route_stops(tx, &r.id, &all)?;
                    }
                }
                if changed.is_empty() {
                    return Ok(Json(route_json(tx, &acc, &r, true)?));
                }
                detail["changed"] = json!(changed);
                detail["old"] = Value::Object(old);
                detail["new"] = Value::Object(new);
                tx.execute(
                    "UPDATE route SET name = ?2, days = ?3, assigned_to = ?4, notes = ?5, updated_at = ?6, updated_by = ?7, version = version + 1 WHERE id = ?1",
                    params![r.id, name, days, assigned, notes, now_ms(), acc.me],
                )?;
                acc.audit(tx, &r.ws, "route.changed", "route", &r.id, detail)?;
                let r2 = tx.query_row(&format!("{ROUTE_SELECT} WHERE r.id = ?1"), [&r.id], route_row)?;
                Ok(Json(route_json(tx, &acc, &r2, true)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct VersionOnly {
    version: Option<i64>,
}

pub async fn archive_route(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    body: Option<Json<VersionOnly>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let r = load_route(tx, &acc, &id)?;
                if acc.route_editor(&r.ws).is_none() {
                    return Err(ApiError::Forbidden);
                }
                if b.version.is_some_and(|v| v != r.version) {
                    return Err(ApiError::Conflict("someone else changed this route. Open it again to see the latest.".into()));
                }
                if r.archived_at.is_some() {
                    return Err(ApiError::Conflict(format!("{} is already archived", r.name)));
                }
                let now = now_ms();
                tx.execute(
                    "UPDATE route SET archived_at = ?2, archived_by = ?3, updated_at = ?2, updated_by = ?3, version = version + 1 WHERE id = ?1",
                    params![r.id, now, acc.me],
                )?;
                acc.audit(tx, &r.ws, "route.archived", "route", &r.id, json!({ "name": r.name }))?;
                let r2 = tx.query_row(&format!("{ROUTE_SELECT} WHERE r.id = ?1"), [&r.id], route_row)?;
                Ok(Json(route_json(tx, &acc, &r2, true)?))
            })
        })
        .await
}

// =====================================================================================
// Visits (read side first: plans show their visits)
// =====================================================================================

#[derive(Debug, Clone)]
struct VisitRow {
    id: String,
    org: String,
    ws: String,
    party_id: String,
    party_name: String,
    person_id: String,
    person_name: Option<String>,
    plan_stop_id: Option<String>,
    checked_in_at: i64,
    written_at: Option<String>,
    lat: Option<f64>,
    lng: Option<f64>,
    accuracy_m: Option<f64>,
    location_status: String,
    distance_m: Option<f64>,
    outcome: Option<String>,
    note: Option<String>,
    next_visit_on: Option<String>,
    checked_out_at: Option<i64>,
    status: String,
    cancel_reason: Option<String>,
    cancelled_at: Option<i64>,
    cancelled_by: Option<String>,
    offline: bool,
    created_at: i64,
    updated_at: i64,
    updated_by: Option<String>,
    version: i64,
}

impl VisitRow {
    fn day(&self) -> String {
        books::india_today(self.checked_in_at)
    }
}

const VISIT_SELECT: &str = "SELECT v.id, v.organisation_id, v.workspace_id, v.party_id, p.name, v.person_id, u.display_name, v.plan_stop_id,
    v.checked_in_at, v.written_at, v.lat, v.lng, v.accuracy_m, v.location_status, v.distance_m, v.outcome, v.note, v.next_visit_on,
    v.checked_out_at, v.status, v.cancel_reason, v.cancelled_at, v.cancelled_by, v.offline, v.created_at, v.updated_at, v.updated_by, v.version
    FROM visit v JOIN party p ON p.id = v.party_id LEFT JOIN app_user u ON u.id = v.person_id";

fn visit_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<VisitRow> {
    Ok(VisitRow {
        id: r.get(0)?,
        org: r.get(1)?,
        ws: r.get(2)?,
        party_id: r.get(3)?,
        party_name: r.get(4)?,
        person_id: r.get(5)?,
        person_name: r.get(6)?,
        plan_stop_id: r.get(7)?,
        checked_in_at: r.get(8)?,
        written_at: r.get(9)?,
        lat: r.get(10)?,
        lng: r.get(11)?,
        accuracy_m: r.get(12)?,
        location_status: r.get(13)?,
        distance_m: r.get(14)?,
        outcome: r.get(15)?,
        note: r.get(16)?,
        next_visit_on: r.get(17)?,
        checked_out_at: r.get(18)?,
        status: r.get(19)?,
        cancel_reason: r.get(20)?,
        cancelled_at: r.get(21)?,
        cancelled_by: r.get(22)?,
        offline: r.get(23)?,
        created_at: r.get(24)?,
        updated_at: r.get(25)?,
        updated_by: r.get(26)?,
        version: r.get(27)?,
    })
}

fn load_visit(c: &Connection, id: &str) -> rusqlite::Result<Option<VisitRow>> {
    c.query_row(&format!("{VISIT_SELECT} WHERE v.id = ?1"), [id], visit_row).optional()
}

fn visit_visible(c: &Connection, acc: &Access, v: &VisitRow) -> rusqlite::Result<bool> {
    if v.org != acc.org || acc.co(&v.ws).is_none() {
        return Ok(false);
    }
    if v.person_id == acc.me {
        return Ok(true);
    }
    match acc.party_scope(&v.ws, "routes", "view") {
        Some(ps) if ps.scope != Scope::Own => ps.allows_party(c, &v.ws, &v.party_id),
        _ => Ok(false),
    }
}

fn visible_visit(c: &Connection, acc: &Access, id: &str) -> ApiResult<VisitRow> {
    let v = load_visit(c, id)?.ok_or(ApiError::NotFound)?;
    if !visit_visible(c, acc, &v)? {
        return Err(ApiError::NotFound);
    }
    Ok(v)
}

fn coords_visible(acc: &Access, v: &VisitRow) -> bool {
    v.person_id == acc.me || acc.manager(&v.ws)
}

/// routes.edit for this visit: Own covers the person's own visits, Branch/Workspace the parties
/// in that scope.
fn edit_right(c: &Connection, acc: &Access, v: &VisitRow) -> rusqlite::Result<bool> {
    match acc.party_scope(&v.ws, "routes", "edit") {
        Some(ps) if ps.scope == Scope::Own => Ok(v.person_id == acc.me),
        Some(ps) => ps.allows_party(c, &v.ws, &v.party_id),
        None => Ok(false),
    }
}

/// The person may change their own visit on the India day of the visit. `on` is the day the
/// change was made: today, or for an offline change the day the phone saved it (not before the
/// visit, not after today).
fn may_change(c: &Connection, acc: &Access, v: &VisitRow, on: &str) -> rusqlite::Result<bool> {
    Ok(v.status == "ok" && (edit_right(c, acc, v)? || (v.person_id == acc.me && on == v.day())))
}

fn links_of(c: &Connection, id: &str) -> rusqlite::Result<Vec<Value>> {
    c.prepare("SELECT kind, target_id FROM visit_link WHERE visit_id = ?1 ORDER BY kind, target_id")?
        .query_map([id], |r| Ok(json!({ "kind": r.get::<_, String>(0)?, "target_id": r.get::<_, String>(1)? })))?
        .collect()
}

fn visit_json(c: &Connection, acc: &Access, v: &VisitRow) -> ApiResult<Value> {
    let show = coords_visible(acc, v);
    let has_fix = v.location_status == "ok";
    let location = match (show && has_fix, v.lat, v.lng) {
        (true, Some(lat), Some(lng)) => json!({ "lat": lat, "lng": lng, "accuracy_m": v.accuracy_m }),
        _ => Value::Null,
    };
    let today = books::india_today(now_ms());
    let can_change = may_change(c, acc, v, &today)?;
    let can_set = v.status == "ok"
        && has_fix
        && show
        && v.accuracy_m.is_some_and(|a| a <= SET_LOCATION_MAX_ACCURACY_M)
        && acc.allows(c, &v.ws, &v.party_id, "parties", "edit")?;
    Ok(json!({
        "id": v.id,
        "workspace_id": v.ws,
        "company": acc.company(&v.ws),
        "party": { "id": v.party_id, "name": v.party_name },
        "person": { "id": v.person_id, "name": v.person_name },
        "plan_stop_id": v.plan_stop_id,
        "checked_in_at": v.checked_in_at,
        "checked_out_at": v.checked_out_at,
        "visit_date": v.day(),
        "written_at": v.written_at,
        "location_status": v.location_status,
        "location": location,
        "location_hidden": has_fix && !show,
        "distance_m": if show { json!(v.distance_m.map(f64::round)) } else { Value::Null },
        "far": v.distance_m.map(|d| d > FAR_M),
        "outcome": v.outcome,
        "note": v.note,
        "next_visit_on": v.next_visit_on,
        "links": links_of(c, &v.id)?,
        "status": v.status,
        "cancel_reason": v.cancel_reason,
        "cancelled_at": v.cancelled_at,
        "cancelled_by": person(c, v.cancelled_by.as_deref())?,
        "offline": v.offline,
        // Photos arrive with Phase 5d attachments.
        "attachments": [],
        "created_at": v.created_at,
        "updated_at": v.updated_at,
        "updated_by": person(c, v.updated_by.as_deref())?,
        "version": v.version,
        "can": { "edit": can_change, "cancel": can_change, "set_party_location": can_set },
    }))
}

fn history_json(c: &Connection, id: &str) -> rusqlite::Result<Vec<Value>> {
    let rows: Vec<(String, i64, Option<String>, String)> = c
        .prepare(
            "SELECT a.action, a.at, u.display_name, a.detail FROM audit_log a LEFT JOIN app_user u ON u.id = a.actor_user_id
             WHERE a.entity_type = 'visit' AND a.entity_id = ?1 ORDER BY a.seq",
        )?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .map(|(action, at, by, detail)| {
            let detail: Value = serde_json::from_str(&detail).unwrap_or(Value::Null);
            let mut safe = serde_json::Map::new();
            for k in SAFE_KEYS {
                if let Some(v) = detail.get(*k) {
                    safe.insert((*k).to_string(), v.clone());
                }
            }
            json!({ "action": action, "at": at, "by": by, "detail": safe })
        })
        .collect())
}

fn visit_detail(c: &Connection, acc: &Access, v: &VisitRow) -> ApiResult<Value> {
    let mut out = visit_json(c, acc, v)?;
    out["history"] = json!(history_json(c, &v.id)?);
    Ok(out)
}

// =====================================================================================
// Visit plans
// =====================================================================================

#[derive(Debug, Clone)]
struct PlanRow {
    id: String,
    person_id: String,
    date: String,
    notes: Option<String>,
    updated_at: i64,
    updated_by: Option<String>,
    version: i64,
}

fn load_plan(c: &Connection, org: &str, person_id: &str, date: &str) -> rusqlite::Result<Option<PlanRow>> {
    c.query_row(
        "SELECT id, person_id, plan_date, notes, updated_at, updated_by, version FROM visit_plan WHERE organisation_id = ?1 AND person_id = ?2 AND plan_date = ?3",
        params![org, person_id, date],
        plan_row,
    )
    .optional()
}

fn plan_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PlanRow> {
    Ok(PlanRow { id: r.get(0)?, person_id: r.get(1)?, date: r.get(2)?, notes: r.get(3)?, updated_at: r.get(4)?, updated_by: r.get(5)?, version: r.get(6)? })
}

/// Whose plan, and may this person look at it: their own (routes.view somewhere) or anyone's in
/// the organisation with routes.assign somewhere.
fn plan_person(c: &Connection, acc: &Access, person_id: &Option<String>) -> ApiResult<String> {
    let person = person_id.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| acc.me.clone());
    if person == acc.me {
        if !acc.any("routes", "view") {
            return Err(ApiError::Forbidden);
        }
        return Ok(person);
    }
    if !acc.any("routes", "assign") {
        return Err(ApiError::Forbidden);
    }
    if person.len() > 64 || !in_org(c, &acc.org, &person)? {
        return Err(ApiError::NotFound);
    }
    Ok(person)
}

/// May this viewer see and change stops of this person's plan in this business?
fn manages_stops(acc: &Access, plan_person: &str, ws: &str) -> bool {
    if plan_person == acc.me { acc.has(ws, "routes", "view") } else { acc.has(ws, "routes", "assign") }
}

/// Is a stop shown to this viewer? Own plan: routes.view there and the party in their scope.
/// Someone else's: routes.assign there.
fn stop_visible(c: &Connection, acc: &Access, plan_person: &str, ws: &str, party: &str) -> rusqlite::Result<bool> {
    if plan_person == acc.me { acc.allows(c, ws, party, "routes", "view") } else { Ok(acc.has(ws, "routes", "assign")) }
}

/// The plan person's routes.view scope in a business (the viewer's own, for their own plan).
fn owner_scope(c: &Connection, acc: &Access, plan_person: &str, ws: &str) -> rusqlite::Result<Option<PartyScope>> {
    if plan_person == acc.me {
        return Ok(acc.party_scope(ws, "routes", "view"));
    }
    member_scope(c, ws, plan_person, "routes", "view")
}

fn receivable_paise(c: &Connection, ws: &str, party: &str) -> rusqlite::Result<Option<i64>> {
    let Some(ledger) = party_ledger_name(c, ws, party)? else { return Ok(None) };
    c.query_row(
        "SELECT IFNULL(SUM(-pending_paise), 0) FROM tally_outstanding WHERE workspace_id = ?1 AND ledger = ?2 AND pending_paise < 0",
        params![ws, ledger],
        |r| r.get(0),
    )
    .map(Some)
}

struct StopRow {
    id: String,
    ws: String,
    party_id: String,
    position: i64,
    route_id: Option<String>,
    route_name: Option<String>,
    status: String,
    skip_reason: Option<String>,
    party_name: String,
    address: Option<String>,
    city: Option<String>,
    phone: Option<String>,
    location_set: bool,
    archived: bool,
}

fn plan_stops(c: &Connection, plan_id: &str) -> rusqlite::Result<Vec<StopRow>> {
    c.prepare(
        "SELECT s.id, s.workspace_id, s.party_id, s.position, s.route_id, r.name, s.status, s.skip_reason, p.name,
                COALESCE(l.address, p.address), p.city, COALESCE(NULLIF(l.mobile, ''), NULLIF(l.phone, ''), p.phone), p.lat IS NOT NULL,
                p.archived_at IS NOT NULL
         FROM visit_plan_stop s JOIN party p ON p.id = s.party_id LEFT JOIN route r ON r.id = s.route_id
         LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
         WHERE s.plan_id = ?1 ORDER BY s.position",
    )?
    .query_map([plan_id], |r| {
        Ok(StopRow {
            id: r.get(0)?,
            ws: r.get(1)?,
            party_id: r.get(2)?,
            position: r.get(3)?,
            route_id: r.get(4)?,
            route_name: r.get(5)?,
            status: r.get(6)?,
            skip_reason: r.get(7)?,
            party_name: r.get(8)?,
            address: r.get(9)?,
            city: r.get(10)?,
            phone: r.get(11)?,
            location_set: r.get(12)?,
            archived: r.get(13)?,
        })
    })?
    .collect()
}

/// The latest visit (not cancelled) at a party by anyone: when, the outcome and who. Never the
/// coordinates or the note, so it may be shown to anyone who sees the party on a plan or its page.
fn last_visit(c: &Connection, ws: &str, party: &str) -> rusqlite::Result<Value> {
    Ok(c.query_row(
        "SELECT v.checked_in_at, v.outcome, v.person_id, u.display_name FROM visit v LEFT JOIN app_user u ON u.id = v.person_id
         WHERE v.workspace_id = ?1 AND v.party_id = ?2 AND v.status = 'ok' ORDER BY v.checked_in_at DESC LIMIT 1",
        params![ws, party],
        |r| {
            let at: i64 = r.get(0)?;
            Ok(json!({
                "at": at, "date": books::india_today(at), "outcome": r.get::<_, Option<String>>(1)?,
                "person": { "id": r.get::<_, String>(2)?, "name": r.get::<_, Option<String>>(3)? },
            }))
        },
    )
    .optional()?
    .unwrap_or(Value::Null))
}

fn plan_json(c: &Connection, acc: &Access, person_id: &str, date: &str, plan: Option<&PlanRow>) -> ApiResult<Value> {
    let mut stops = Vec::new();
    let mut hidden = 0i64;
    let (mut visited, mut skipped) = (0i64, 0i64);
    if let Some(p) = plan {
        for s in plan_stops(c, &p.id)? {
            if !stop_visible(c, acc, person_id, &s.ws, &s.party_id)? {
                hidden += 1;
                continue;
            }
            let visits: Vec<VisitRow> = c
                .prepare(&format!("{VISIT_SELECT} WHERE v.plan_stop_id = ?1 ORDER BY v.checked_in_at"))?
                .query_map([&s.id], visit_row)?
                .collect::<rusqlite::Result<_>>()?;
            let mut vj = Vec::new();
            for v in &visits {
                if visit_visible(c, acc, v)? {
                    vj.push(visit_json(c, acc, v)?);
                }
            }
            let is_visited = visits.iter().any(|v| v.status == "ok");
            let status = if is_visited {
                visited += 1;
                "visited"
            } else if s.status == "skipped" {
                skipped += 1;
                "skipped"
            } else {
                "planned"
            };
            let balance = if acc.allows(c, &s.ws, &s.party_id, "receivables", "view")? { json!(receivable_paise(c, &s.ws, &s.party_id)?) } else { Value::Null };
            let pending = if acc.allows(c, &s.ws, &s.party_id, "sales", "view")? {
                json!(c.query_row(
                    "SELECT COUNT(DISTINCT d.id) FROM sales_doc d JOIN sales_doc_part pt ON pt.doc_id = d.id
                     WHERE pt.workspace_id = ?1 AND pt.party_id = ?2 AND d.organisation_id = ?3 AND d.kind = 'order' AND d.status IN ('waiting_approval', 'confirmed')",
                    params![s.ws, s.party_id, acc.org],
                    |r| r.get::<_, i64>(0),
                )?)
            } else {
                Value::Null
            };
            let last = last_visit(c, &s.ws, &s.party_id)?;
            stops.push(json!({
                "id": s.id,
                "position": s.position,
                "status": status,
                "skip_reason": if s.status == "skipped" { json!(s.skip_reason) } else { Value::Null },
                "route": s.route_id.as_ref().map(|id| json!({ "id": id, "name": s.route_name })),
                "workspace_id": s.ws,
                "company": acc.company(&s.ws),
                "party": { "id": s.party_id, "name": s.party_name, "address": s.address, "city": s.city, "phone": s.phone, "archived": s.archived },
                "location_set": s.location_set,
                "balance_receivable_paise": balance,
                "pending_orders": pending,
                "last_visit": last,
                "visits": vj,
            }));
        }
    }
    let total = stops.len() as i64;
    let can_edit = if person_id == acc.me { acc.any("routes", "view") } else { acc.any("routes", "assign") };
    Ok(json!({
        "id": plan.map(|p| p.id.clone()),
        "date": date,
        "person": person(c, Some(person_id))?,
        "notes": plan.and_then(|p| p.notes.clone()),
        "version": plan.map(|p| p.version),
        "updated_at": plan.map(|p| p.updated_at),
        "updated_by": person(c, plan.and_then(|p| p.updated_by.as_deref()))?,
        "stops": stops,
        "hidden_stops": hidden,
        "progress": { "visited": visited, "skipped": skipped, "planned": total - visited - skipped, "total": total },
        "can": { "edit": can_edit },
        "today": books::india_today(now_ms()),
    }))
}

#[derive(Deserialize, Default)]
pub struct PlanQuery {
    date: Option<String>,
    person_id: Option<String>,
}

pub async fn get_plan(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<PlanQuery>) -> ApiResult<Json<Value>> {
    let date = date_opt(&q.date)?.unwrap_or_else(|| books::india_today(now_ms()));
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let person = plan_person(c, &acc, &q.person_id)?;
                let plan = load_plan(c, &acc.org, &person, &date)?;
                Ok(Json(plan_json(c, &acc, &person, &date, plan.as_ref())?))
            })
        })
        .await
}

#[derive(Deserialize, Clone)]
pub struct StopIn {
    workspace_id: String,
    party_id: String,
}

#[derive(Deserialize)]
pub struct PlanInput {
    date: Option<String>,
    person_id: Option<String>,
    #[serde(default)]
    stops: Vec<StopIn>,
    notes: Option<String>,
    version: Option<i64>,
}

/// The plan for this person and day, made now if there is none.
fn ensure_plan(c: &Connection, acc: &Access, person: &str, date: &str, now: i64) -> rusqlite::Result<(PlanRow, bool)> {
    if let Some(p) = load_plan(c, &acc.org, person, date)? {
        return Ok((p, false));
    }
    let id = new_id();
    c.execute(
        "INSERT INTO visit_plan (id, organisation_id, person_id, plan_date, created_at, created_by, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5, ?6)",
        params![id, acc.org, person, date, now, acc.me],
    )?;
    Ok((load_plan(c, &acc.org, person, date)?.expect("just made"), true))
}

/// Check a stop the writer wants on a plan: a business the writer manages for this plan, and a
/// party of it in the plan person's scope.
fn check_stop(c: &Connection, acc: &Access, plan_person: &str, ws: &str, party: &str) -> ApiResult<()> {
    if acc.co(ws).is_none() || party.len() > 64 {
        return Err(ApiError::NotFound);
    }
    if !manages_stops(acc, plan_person, ws) {
        return Err(ApiError::Forbidden);
    }
    if party_name(c, ws, party)?.is_none() {
        return Err(ApiError::NotFound);
    }
    let ok = match owner_scope(c, acc, plan_person, ws)? {
        Some(ps) => ps.allows_party(c, ws, party)?,
        None => false,
    };
    if !ok {
        return Err(if plan_person == acc.me {
            ApiError::NotFound
        } else {
            ApiError::BadRequest("that party is not one of this person's parties in that company".into())
        });
    }
    Ok(())
}

fn stop_has_visits(c: &Connection, stop: &str) -> rusqlite::Result<bool> {
    c.query_row("SELECT EXISTS (SELECT 1 FROM visit WHERE plan_stop_id = ?1)", [stop], |r| r.get(0))
}

fn bump_plan(c: &Connection, plan: &str, me: &str, now: i64) -> rusqlite::Result<()> {
    c.execute("UPDATE visit_plan SET updated_at = ?2, updated_by = ?3, version = version + 1 WHERE id = ?1", params![plan, now, me])?;
    Ok(())
}

fn stop_keys(c: &Connection, plan: &str) -> rusqlite::Result<Vec<Value>> {
    c.prepare("SELECT workspace_id, party_id, status FROM visit_plan_stop WHERE plan_id = ?1 ORDER BY position")?
        .query_map([plan], |r| Ok(json!({ "workspace_id": r.get::<_, String>(0)?, "party_id": r.get::<_, String>(1)?, "status": r.get::<_, String>(2)? })))?
        .collect()
}

/// Create or replace a plan. Stops the writer cannot see stay as they are, after the given ones;
/// a stop that has a visit cannot be taken off.
pub async fn put_plan(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<PlanInput>) -> ApiResult<Json<Value>> {
    let date = date_opt(&b.date)?.ok_or_else(|| ApiError::BadRequest("choose the day of the plan".into()))?;
    within_window(&date, "plan's date")?;
    let notes = text(&b.notes, 2000)?;
    if b.stops.len() > MAX_STOPS {
        return Err(ApiError::BadRequest(format!("a plan holds at most {MAX_STOPS} stops")));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let person = plan_person(tx, &acc, &b.person_id)?;
                let mut seen = HashSet::new();
                for st in &b.stops {
                    if !seen.insert((st.workspace_id.as_str(), st.party_id.as_str())) {
                        return Err(ApiError::BadRequest("a party can appear only once on a plan".into()));
                    }
                    check_stop(tx, &acc, &person, &st.workspace_id, &st.party_id)?;
                }
                let now = now_ms();
                let existing = load_plan(tx, &acc.org, &person, &date)?;
                if let Some(p) = &existing {
                    match b.version {
                        Some(v) if v == p.version => {}
                        _ => return Err(ApiError::Conflict("this plan was changed or already exists. Open it again to see the latest.".into())),
                    }
                }
                let (plan, created) = ensure_plan(tx, &acc, &person, &date, now)?;
                let before = stop_keys(tx, &plan.id)?;
                let current = plan_stops(tx, &plan.id)?;
                let wanted: HashMap<(String, String), usize> =
                    b.stops.iter().enumerate().map(|(i, s)| ((s.workspace_id.clone(), s.party_id.clone()), i)).collect();
                let mut kept_hidden = Vec::new();
                let mut by_key: HashMap<(String, String), String> = HashMap::new();
                for s in &current {
                    if !stop_visible(tx, &acc, &person, &s.ws, &s.party_id)? {
                        kept_hidden.push(s.id.clone());
                        continue;
                    }
                    let key = (s.ws.clone(), s.party_id.clone());
                    if wanted.contains_key(&key) {
                        by_key.insert(key, s.id.clone());
                    } else if stop_has_visits(tx, &s.id)? {
                        return Err(ApiError::Conflict(format!("{} has a visit on this plan and stays on it", s.party_name)));
                    } else {
                        tx.execute("DELETE FROM visit_plan_stop WHERE id = ?1", [&s.id])?;
                    }
                }
                // Positions: the given order, then the stops this writer cannot see. Move every
                // stop out of the way first so positions never clash mid-way (none are unique, but
                // the order stays plain).
                for (i, st) in b.stops.iter().enumerate() {
                    let key = (st.workspace_id.clone(), st.party_id.clone());
                    match by_key.get(&key) {
                        Some(id) => {
                            tx.execute("UPDATE visit_plan_stop SET position = ?2 WHERE id = ?1", params![id, i as i64])?;
                        }
                        None => {
                            tx.execute(
                                "INSERT INTO visit_plan_stop (id, plan_id, workspace_id, party_id, position) VALUES (?1, ?2, ?3, ?4, ?5)",
                                params![new_id(), plan.id, st.workspace_id, st.party_id, i as i64],
                            )?;
                        }
                    }
                }
                for (j, id) in kept_hidden.iter().enumerate() {
                    tx.execute("UPDATE visit_plan_stop SET position = ?2 WHERE id = ?1", params![id, (b.stops.len() + j) as i64])?;
                }
                tx.execute("UPDATE visit_plan SET notes = ?2 WHERE id = ?1", params![plan.id, notes])?;
                if !created {
                    bump_plan(tx, &plan.id, &acc.me, now)?;
                }
                let after = stop_keys(tx, &plan.id)?;
                acc.audit(tx, &acc.anchor, "visit_plan.saved", "visit_plan", &plan.id, json!({
                    "person_id": person, "date": date, "created": created, "old_stops": before, "new_stops": after,
                    "old_notes": plan.notes, "notes": notes,
                }))?;
                let p = load_plan(tx, &acc.org, &person, &date)?;
                Ok(Json(plan_json(tx, &acc, &person, &date, p.as_ref())?))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct LoadRouteInput {
    date: Option<String>,
    person_id: Option<String>,
    route_id: String,
    version: Option<i64>,
}

/// Add a route's stops to the plan (made if there is none), after the stops already on it.
/// Parties already planned, archived or outside the plan person's scope are left out and counted.
pub async fn load_route_into_plan(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<LoadRouteInput>) -> ApiResult<Json<Value>> {
    let date = date_opt(&b.date)?.unwrap_or_else(|| books::india_today(now_ms()));
    within_window(&date, "plan's date")?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let person = plan_person(tx, &acc, &b.person_id)?;
                let r = load_route(tx, &acc, &b.route_id)?;
                if r.archived_at.is_some() {
                    return Err(ApiError::Conflict("this route is archived".into()));
                }
                if !manages_stops(&acc, &person, &r.ws) {
                    return Err(ApiError::Forbidden);
                }
                let now = now_ms();
                if let (Some(v), Some(p)) = (b.version, load_plan(tx, &acc.org, &person, &date)?)
                    && v != p.version
                {
                    return Err(ApiError::Conflict("someone else changed this plan. Open it again to see the latest.".into()));
                }
                let (plan, created) = ensure_plan(tx, &acc, &person, &date, now)?;
                let scope = owner_scope(tx, &acc, &person, &r.ws)?;
                let have: HashSet<(String, String)> = plan_stops(tx, &plan.id)?.into_iter().map(|s| (s.ws, s.party_id)).collect();
                let mut next: i64 = tx.query_row("SELECT IFNULL(MAX(position) + 1, 0) FROM visit_plan_stop WHERE plan_id = ?1", [&plan.id], |r| r.get(0))?;
                let (mut added, mut already, mut out_of_scope, mut archived) = (Vec::new(), 0, 0, 0);
                let stops: Vec<(String, bool)> = tx
                    .prepare("SELECT s.party_id, p.archived_at IS NOT NULL FROM route_stop s JOIN party p ON p.id = s.party_id WHERE s.route_id = ?1 ORDER BY s.position")?
                    .query_map([&r.id], |x| Ok((x.get(0)?, x.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                for (party, is_archived) in stops {
                    if have.contains(&(r.ws.clone(), party.clone())) {
                        already += 1;
                        continue;
                    }
                    if is_archived {
                        archived += 1;
                        continue;
                    }
                    let in_scope = match &scope {
                        Some(ps) => ps.allows_party(tx, &r.ws, &party)?,
                        None => false,
                    };
                    if !in_scope {
                        out_of_scope += 1;
                        continue;
                    }
                    tx.execute(
                        "INSERT INTO visit_plan_stop (id, plan_id, workspace_id, party_id, position, route_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![new_id(), plan.id, r.ws, party, next, r.id],
                    )?;
                    next += 1;
                    added.push(party);
                }
                if !created {
                    bump_plan(tx, &plan.id, &acc.me, now)?;
                }
                acc.audit(tx, &acc.anchor, "visit_plan.saved", "visit_plan", &plan.id, json!({
                    "person_id": person, "date": date, "created": created, "route_id": r.id, "route": r.name, "workspace_id": r.ws,
                    "added": added, "already_planned": already, "not_in_scope": out_of_scope, "archived": archived,
                }))?;
                let p = load_plan(tx, &acc.org, &person, &date)?;
                let mut v = plan_json(tx, &acc, &person, &date, p.as_ref())?;
                v["loaded"] = json!({ "added": added.len(), "already_planned": already, "not_in_scope": out_of_scope, "archived": archived });
                Ok(Json(v))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct SkipInput {
    reason: Option<String>,
}

/// skip | unskip a planned stop.
pub async fn stop_action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id, action)): Path<(String, String, String)>,
    body: Option<Json<SkipInput>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    if !matches!(action.as_str(), "skip" | "unskip") {
        return Err(ApiError::NotFound);
    }
    let reason = text(&b.reason, 500)?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let row: Option<(String, String, String, String, String, String)> = tx
                    .query_row(
                        "SELECT s.plan_id, s.workspace_id, s.party_id, s.status, pl.person_id, pl.organisation_id
                         FROM visit_plan_stop s JOIN visit_plan pl ON pl.id = s.plan_id WHERE s.id = ?1",
                        [&id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                    )
                    .optional()?;
                let (plan_id, ws, party, status, person, org) = row.ok_or(ApiError::NotFound)?;
                if org != acc.org || (person != acc.me && !acc.any("routes", "assign")) || !stop_visible(tx, &acc, &person, &ws, &party)? {
                    return Err(ApiError::NotFound);
                }
                if !manages_stops(&acc, &person, &ws) {
                    return Err(ApiError::Forbidden);
                }
                let now = now_ms();
                let visited: bool =
                    tx.query_row("SELECT EXISTS (SELECT 1 FROM visit WHERE plan_stop_id = ?1 AND status = 'ok')", [&id], |r| r.get(0))?;
                if action == "skip" {
                    let reason = reason.ok_or_else(|| ApiError::BadRequest("say why this stop is skipped".into()))?;
                    if visited {
                        return Err(ApiError::Conflict("this stop was already visited".into()));
                    }
                    if status == "skipped" {
                        return Err(ApiError::Conflict("this stop is already skipped".into()));
                    }
                    tx.execute(
                        "UPDATE visit_plan_stop SET status = 'skipped', skip_reason = ?2, skipped_at = ?3, skipped_by = ?4 WHERE id = ?1",
                        params![id, reason, now, acc.me],
                    )?;
                    acc.audit(tx, &acc.anchor, "visit_plan.stop_skipped", "visit_plan", &plan_id, json!({ "stop_id": id, "party_id": party, "workspace_id": ws, "reason": reason }))?;
                } else {
                    if status != "skipped" {
                        return Err(ApiError::Conflict("this stop is not skipped".into()));
                    }
                    tx.execute("UPDATE visit_plan_stop SET status = 'planned', skip_reason = NULL, skipped_at = NULL, skipped_by = NULL WHERE id = ?1", [&id])?;
                    acc.audit(tx, &acc.anchor, "visit_plan.stop_unskipped", "visit_plan", &plan_id, json!({ "stop_id": id, "party_id": party, "workspace_id": ws }))?;
                }
                bump_plan(tx, &plan_id, &acc.me, now)?;
                let p = tx.query_row(
                    "SELECT id, person_id, plan_date, notes, updated_at, updated_by, version FROM visit_plan WHERE id = ?1",
                    [&plan_id],
                    plan_row,
                )?;
                Ok(Json(plan_json(tx, &acc, &p.person_id, &p.date, Some(&p))?))
            })
        })
        .await
}

// =====================================================================================
// Visits (writing)
// =====================================================================================

#[derive(Deserialize, Clone, Copy)]
pub struct LocIn {
    lat: f64,
    lng: f64,
    accuracy_m: f64,
}

#[derive(Deserialize, Clone)]
pub struct LinkIn {
    kind: String,
    target_id: String,
}

#[derive(Deserialize)]
pub struct VisitInput {
    id: Option<String>,
    workspace_id: Option<String>,
    party_id: String,
    plan_stop_id: Option<String>,
    checked_in_at: Option<i64>,
    written_at: Option<String>,
    location: Option<LocIn>,
    location_status: Option<String>,
    outcome: Option<String>,
    note: Option<String>,
    next_visit_on: Option<String>,
    #[serde(default)]
    links: Vec<LinkIn>,
    #[serde(default)]
    offline: bool,
}

fn clean_location(loc: Option<LocIn>, status: &Option<String>) -> ApiResult<(Option<LocIn>, String)> {
    let status = match (status.as_deref().map(str::trim).filter(|s| !s.is_empty()), loc.is_some()) {
        (Some(s), _) => s.to_string(),
        (None, true) => "ok".into(),
        (None, false) => return Err(ApiError::BadRequest("say whether the location was taken (location_status)".into())),
    };
    if !LOCATION_STATUSES.contains(&status.as_str()) {
        return Err(ApiError::BadRequest("location_status is ok, denied, unavailable or timeout".into()));
    }
    match (status.as_str(), loc) {
        ("ok", None) => Err(ApiError::BadRequest("a location marked ok needs lat, lng and accuracy_m".into())),
        ("ok", Some(l)) => {
            if !l.lat.is_finite() || !(-90.0..=90.0).contains(&l.lat) {
                return Err(ApiError::BadRequest("lat must be between -90 and 90".into()));
            }
            if !l.lng.is_finite() || !(-180.0..=180.0).contains(&l.lng) {
                return Err(ApiError::BadRequest("lng must be between -180 and 180".into()));
            }
            if !l.accuracy_m.is_finite() || l.accuracy_m < 0.0 || l.accuracy_m > 1_000_000.0 {
                return Err(ApiError::BadRequest("accuracy_m must be zero or more metres".into()));
            }
            Ok((Some(l), status))
        }
        (_, Some(_)) => Err(ApiError::BadRequest("send a location only when location_status is ok".into())),
        (_, None) => Ok((None, status)),
    }
}

fn clean_outcome(v: &Option<String>) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(o) if OUTCOMES.contains(&o) => Ok(Some(o.to_string())),
        Some(_) => Err(ApiError::BadRequest(format!("outcome is one of: {}", OUTCOMES.join(", ")))),
    }
}

fn clean_next(v: &Option<String>) -> ApiResult<Option<String>> {
    let d = date_opt(v)?;
    if let Some(d) = &d {
        within_window(d, "next visit date")?;
    }
    Ok(d)
}

fn check_time(ms: i64, what: &str) -> ApiResult<()> {
    if ms < EARLIEST_MS || ms > now_ms() + AHEAD_MS {
        return Err(ApiError::BadRequest(format!("the {what} time is not valid (more than a day ahead, or before 2020)")));
    }
    Ok(())
}

/// Each link must be an order, receipt or follow-up of the visit's business and party.
fn clean_links(c: &Connection, org: &str, ws: &str, party: &str, links: &[LinkIn]) -> ApiResult<Vec<(String, String)>> {
    if links.len() > MAX_LINKS {
        return Err(ApiError::BadRequest(format!("a visit holds at most {MAX_LINKS} links at a time")));
    }
    let mut out = Vec::new();
    for l in links {
        if !LINK_KINDS.contains(&l.kind.as_str()) {
            return Err(ApiError::BadRequest("a link is an order, money or followup".into()));
        }
        if l.target_id.is_empty() || l.target_id.len() > 64 {
            return Err(ApiError::BadRequest(format!("that {} is not of this party", l.kind)));
        }
        let found: bool = match l.kind.as_str() {
            "order" => c.query_row(
                "SELECT EXISTS (SELECT 1 FROM sales_doc d JOIN sales_doc_part pt ON pt.doc_id = d.id
                                WHERE d.id = ?1 AND d.organisation_id = ?2 AND pt.workspace_id = ?3 AND pt.party_id = ?4)",
                params![l.target_id, org, ws, party],
                |r| r.get(0),
            )?,
            "money" => c.query_row(
                "SELECT EXISTS (SELECT 1 FROM money_entry WHERE id = ?1 AND workspace_id = ?2 AND party_id = ?3)",
                params![l.target_id, ws, party],
                |r| r.get(0),
            )?,
            _ => c.query_row(
                "SELECT EXISTS (SELECT 1 FROM follow_up WHERE id = ?1 AND workspace_id = ?2 AND party_id = ?3)",
                params![l.target_id, ws, party],
                |r| r.get(0),
            )?,
        };
        if !found {
            return Err(ApiError::BadRequest(format!("that {} is not of this party", l.kind)));
        }
        let pair = (l.kind.clone(), l.target_id.clone());
        if !out.contains(&pair) {
            out.push(pair);
        }
    }
    Ok(out)
}

/// Add links not already on the visit; returns the ones added.
fn add_links(c: &Connection, visit: &str, links: &[(String, String)]) -> rusqlite::Result<Vec<Value>> {
    let mut added = Vec::new();
    for (k, t) in links {
        if c.execute("INSERT OR IGNORE INTO visit_link (visit_id, kind, target_id) VALUES (?1, ?2, ?3)", params![visit, k, t])? > 0 {
            added.push(json!({ "kind": k, "target_id": t }));
        }
    }
    Ok(added)
}

/// Late offline writes: the India date the phone saved it, and the days until it reached the
/// server (from the visit's own day when an older phone does not say). Never refused for age.
fn lateness(offline: bool, written_at: &Option<String>, fallback_day: &str, today: &str) -> ApiResult<(Option<String>, Option<i64>)> {
    if !offline {
        return Ok((None, None));
    }
    let bad = || ApiError::Denied("bad_written_at", "the day this was saved on the phone is not valid".into());
    match written_at.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        None => Ok((None, books::days_between(fallback_day, today))),
        Some(w) => {
            if !books::valid_date(w) {
                return Err(bad());
            }
            let delay = books::days_between(w, today).ok_or_else(bad)?;
            if delay < -1 {
                return Err(bad());
            }
            Ok((Some(w.to_string()), Some(delay)))
        }
    }
}

/// A follow-up for the next visit, when the outcome is "follow up" and a date is set.
fn make_follow_up(c: &Connection, acc: &Access, v: &VisitRow, offline: bool, now: i64) -> ApiResult<Option<String>> {
    let (Some("follow_up"), Some(next)) = (v.outcome.as_deref(), v.next_visit_on.as_deref()) else { return Ok(None) };
    let has: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM visit_link WHERE visit_id = ?1 AND kind = 'followup')", [&v.id], |r| r.get(0))?;
    if has {
        return Ok(None);
    }
    let fid = new_id();
    let note = v.note.clone().unwrap_or_else(|| "Next visit".into());
    followups::insert_visit_follow_up(c, &fid, &v.ws, &v.party_id, Some(&note), next, &acc.me, offline, now)?;
    c.execute("INSERT INTO visit_link (visit_id, kind, target_id) VALUES (?1, 'followup', ?2)", params![v.id, fid])?;
    acc.audit(c, &v.ws, "follow_up.created", "follow_up", &fid, json!({ "party": v.party_id, "kind": "visit", "offline": offline, "visit_id": v.id }))?;
    Ok(Some(fid))
}

/// Check in at a party. Idempotent on the phone-made ID for the same person, business and party.
pub async fn create_visit(state: State<AppState>, ctx: WsCtx, b: Json<VisitInput>) -> Result<Json<Value>, VisitError> {
    Ok(create_visit_inner(state, ctx, b).await?)
}

async fn create_visit_inner(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<VisitInput>) -> ApiResult<Json<Value>> {
    let id = client_id(&b.id)?;
    if RESERVED_IDS.iter().any(|w| id.eq_ignore_ascii_case(w)) {
        return Err(ApiError::BadRequest("the ID made on this device is not valid".into()));
    }
    if b.party_id.is_empty() || b.party_id.len() > 64 {
        return Err(ApiError::NotFound);
    }
    let (loc, location_status) = clean_location(b.location, &b.location_status)?;
    let outcome = clean_outcome(&b.outcome)?;
    let note = text(&b.note, 2000)?;
    let next = clean_next(&b.next_visit_on)?;
    let checked_in_at = b.checked_in_at.unwrap_or_else(now_ms);
    check_time(checked_in_at, "check-in")?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let ws = b.workspace_id.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| ctx.workspace_id.clone());
                // Sent again by a phone that did not hear the answer: the same visit, once.
                let found: Option<(String, String, String, String)> = tx
                    .query_row("SELECT person_id, organisation_id, workspace_id, party_id FROM visit WHERE id = ?1", [&id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })
                    .optional()?;
                if let Some((p, org, w, party)) = &found
                    && *p == acc.me
                    && *org == acc.org
                    && *w == ws
                    && *party == b.party_id
                    && let Some(v) = load_visit(tx, &id)?
                    && visit_visible(tx, &acc, &v)?
                {
                    return Ok(Json(visit_detail(tx, &acc, &v)?));
                }
                if acc.co(&ws).is_none() {
                    return Err(ApiError::NotFound);
                }
                if !acc.allows(tx, &ws, &b.party_id, "routes", "view")? {
                    return Err(if acc.has(&ws, "routes", "view") { ApiError::NotFound } else { ApiError::Forbidden });
                }
                if found.is_some() {
                    return Err(ApiError::Conflict("this ID is already used".into()));
                }
                let now = now_ms();
                let today = books::india_today(now);
                let (written_at, delay) = lateness(b.offline, &b.written_at, &books::india_today(checked_in_at), &today)?;
                // A planned stop of this person's own plan, for this very party; anything else is
                // kept as an unplanned visit rather than refused (the plan may have changed while
                // the phone was offline).
                let mut stop_dropped = false;
                let stop = match b.plan_stop_id.as_deref().filter(|s| !s.is_empty()) {
                    None => None,
                    Some(sid) => {
                        let ok: bool = tx.query_row(
                            "SELECT EXISTS (SELECT 1 FROM visit_plan_stop s JOIN visit_plan pl ON pl.id = s.plan_id
                                            WHERE s.id = ?1 AND pl.person_id = ?2 AND pl.organisation_id = ?3 AND s.workspace_id = ?4 AND s.party_id = ?5)",
                            params![sid, acc.me, acc.org, ws, b.party_id],
                            |r| r.get(0),
                        )?;
                        stop_dropped = !ok;
                        ok.then(|| sid.to_string())
                    }
                };
                let links = clean_links(tx, &acc.org, &ws, &b.party_id, &b.links)?;
                let shop: (Option<f64>, Option<f64>) =
                    tx.query_row("SELECT lat, lng FROM party WHERE id = ?1", [&b.party_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let distance = match (loc, shop) {
                    (Some(l), (Some(plat), Some(plng))) => Some(distance_m(l.lat, l.lng, plat, plng).round()),
                    _ => None,
                };
                tx.execute(
                    "INSERT INTO visit (id, organisation_id, workspace_id, party_id, person_id, plan_stop_id, checked_in_at, written_at, lat, lng, accuracy_m,
                        location_status, distance_m, outcome, note, next_visit_on, offline, created_at, created_by, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?5, ?18, ?5)",
                    params![
                        id, acc.org, ws, b.party_id, acc.me, stop, checked_in_at, written_at, loc.map(|l| l.lat), loc.map(|l| l.lng),
                        loc.map(|l| l.accuracy_m), location_status, distance, outcome, note, next, b.offline, now
                    ],
                )?;
                let added = add_links(tx, &id, &links)?;
                let v = load_visit(tx, &id)?.ok_or(ApiError::NotFound)?;
                let fid = make_follow_up(tx, &acc, &v, b.offline, now)?;
                // Coordinates stay on the visit only; the audit keeps how good the reading was.
                acc.audit(tx, &ws, "visit.checked_in", "visit", &id, json!({
                    "party_id": b.party_id, "plan_stop_id": stop, "plan_stop_dropped": stop_dropped, "checked_in_at": checked_in_at,
                    "offline": b.offline, "written_at": written_at, "delay_days": delay, "location_status": location_status,
                    "accuracy_m": loc.map(|l| l.accuracy_m), "distance_m": distance, "far": distance.map(|d| d > FAR_M),
                    "outcome": outcome, "next_visit_on": next, "links_added": added, "follow_up_id": fid,
                }))?;
                Ok(Json(visit_detail(tx, &acc, &v)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct VisitPatch {
    version: Option<i64>,
    #[serde(default, deserialize_with = "double")]
    outcome: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    note: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    next_visit_on: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    checked_out_at: Option<Option<i64>>,
    /// Added to the visit's links (links are never removed here).
    #[serde(default)]
    links: Vec<LinkIn>,
    #[serde(default)]
    offline: bool,
    written_at: Option<String>,
}

/// The day a change counts as made on: today, or for an offline change the day the phone saved it
/// (not before the visit's day, not after today).
fn change_day(offline: bool, written_at: &Option<String>, v: &VisitRow, today: &str) -> ApiResult<(String, Option<String>, Option<i64>)> {
    let (w, delay) = lateness(offline, written_at, today, today)?;
    let day = match &w {
        Some(w) if w.as_str() <= today && w.as_str() >= v.day().as_str() => w.clone(),
        _ => today.to_string(),
    };
    Ok((day, w, delay))
}

fn check_visit_version(given: Option<i64>, v: &VisitRow) -> ApiResult<()> {
    match given {
        None => Err(ApiError::BadRequest("send the version you are changing".into())),
        Some(x) if x != v.version => Err(ApiError::Conflict("someone else changed this visit. Open it again to see the latest.".into())),
        _ => Ok(()),
    }
}

pub async fn update_visit(state: State<AppState>, ctx: WsCtx, path: Path<(String, String)>, b: Json<VisitPatch>) -> Result<Json<Value>, VisitError> {
    Ok(update_visit_inner(state, ctx, path, b).await?)
}

async fn update_visit_inner(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>, Json(b): Json<VisitPatch>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let v = visible_visit(tx, &acc, &id)?;
                let now = now_ms();
                let today = books::india_today(now);
                let (day, written_at, delay) = change_day(b.offline, &b.written_at, &v, &today)?;
                if v.status != "ok" {
                    return Err(ApiError::Conflict("this visit was cancelled".into()));
                }
                if !may_change(tx, &acc, &v, &day)? {
                    return Err(ApiError::Forbidden);
                }
                check_visit_version(b.version, &v)?;
                let mut nv = v.clone();
                let mut changed: Vec<&str> = Vec::new();
                let mut old = serde_json::Map::new();
                let mut new = serde_json::Map::new();
                if let Some(o) = &b.outcome {
                    let o = clean_outcome(o)?;
                    if o != v.outcome {
                        changed.push("outcome");
                        old.insert("outcome".into(), json!(v.outcome));
                        new.insert("outcome".into(), json!(o));
                        nv.outcome = o;
                    }
                }
                if let Some(n) = &b.note {
                    let n = text(n, 2000)?;
                    if n != v.note {
                        changed.push("note");
                        old.insert("note".into(), json!(v.note));
                        new.insert("note".into(), json!(n));
                        nv.note = n;
                    }
                }
                if let Some(n) = &b.next_visit_on {
                    let n = clean_next(n)?;
                    if n != v.next_visit_on {
                        changed.push("next_visit_on");
                        old.insert("next_visit_on".into(), json!(v.next_visit_on));
                        new.insert("next_visit_on".into(), json!(n));
                        nv.next_visit_on = n;
                    }
                }
                if let Some(t) = b.checked_out_at {
                    if let Some(t) = t {
                        check_time(t, "check-out")?;
                        if t < v.checked_in_at {
                            return Err(ApiError::BadRequest("check-out cannot be before check-in".into()));
                        }
                    }
                    if t != v.checked_out_at {
                        changed.push("checked_out_at");
                        old.insert("checked_out_at".into(), json!(v.checked_out_at));
                        new.insert("checked_out_at".into(), json!(t));
                        nv.checked_out_at = t;
                    }
                }
                let links = clean_links(tx, &acc.org, &v.ws, &v.party_id, &b.links)?;
                let added = add_links(tx, &v.id, &links)?;
                if changed.is_empty() && added.is_empty() {
                    return Ok(Json(visit_detail(tx, &acc, &v)?));
                }
                tx.execute(
                    "UPDATE visit SET outcome = ?2, note = ?3, next_visit_on = ?4, checked_out_at = ?5, updated_at = ?6, updated_by = ?7, version = version + 1
                     WHERE id = ?1",
                    params![v.id, nv.outcome, nv.note, nv.next_visit_on, nv.checked_out_at, now, acc.me],
                )?;
                let fid = make_follow_up(tx, &acc, &nv, b.offline, now)?;
                acc.audit(tx, &v.ws, "visit.changed", "visit", &v.id, json!({
                    "changed": changed, "old": old, "new": new, "links_added": added, "follow_up_id": fid,
                    "offline": b.offline, "written_at": written_at, "delay_days": delay,
                }))?;
                let v2 = load_visit(tx, &v.id)?.ok_or(ApiError::NotFound)?;
                Ok(Json(visit_detail(tx, &acc, &v2)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct CancelInput {
    version: Option<i64>,
    reason: Option<String>,
    #[serde(default)]
    offline: bool,
    written_at: Option<String>,
}

pub async fn cancel_visit(state: State<AppState>, ctx: WsCtx, path: Path<(String, String)>, b: Json<CancelInput>) -> Result<Json<Value>, VisitError> {
    Ok(cancel_visit_inner(state, ctx, path, b).await?)
}

async fn cancel_visit_inner(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>, Json(b): Json<CancelInput>) -> ApiResult<Json<Value>> {
    let reason = text(&b.reason, 500)?.ok_or_else(|| ApiError::BadRequest("say why this visit is cancelled".into()))?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let v = visible_visit(tx, &acc, &id)?;
                let now = now_ms();
                let today = books::india_today(now);
                let (day, written_at, delay) = change_day(b.offline, &b.written_at, &v, &today)?;
                if v.status != "ok" {
                    return Err(ApiError::Conflict("this visit is already cancelled".into()));
                }
                if !may_change(tx, &acc, &v, &day)? {
                    return Err(ApiError::Forbidden);
                }
                check_visit_version(b.version, &v)?;
                tx.execute(
                    "UPDATE visit SET status = 'cancelled', cancel_reason = ?2, cancelled_at = ?3, cancelled_by = ?4, updated_at = ?3, updated_by = ?4,
                        version = version + 1 WHERE id = ?1",
                    params![v.id, reason, now, acc.me],
                )?;
                acc.audit(tx, &v.ws, "visit.cancelled", "visit", &v.id, json!({
                    "reason": reason, "offline": b.offline, "written_at": written_at, "delay_days": delay,
                }))?;
                let v2 = load_visit(tx, &v.id)?.ok_or(ApiError::NotFound)?;
                Ok(Json(visit_detail(tx, &acc, &v2)?))
            })
        })
        .await
}

pub async fn get_visit(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let v = visible_visit(c, &acc, &id)?;
                Ok(Json(visit_detail(c, &acc, &v)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct VisitListQuery {
    from: Option<String>,
    to: Option<String>,
    person_id: Option<String>,
    party_id: Option<String>,
    workspace_id: Option<String>,
    outcome: Option<String>,
    /// ok (default) | cancelled | all
    status: Option<String>,
}

pub async fn list_visits(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<VisitListQuery>) -> ApiResult<Json<Value>> {
    let from = date_opt(&q.from)?;
    let to = date_opt(&q.to)?;
    let outcome = clean_outcome(&q.outcome)?;
    let status = match q.status.as_deref().unwrap_or("ok") {
        "" | "ok" => Some("ok"),
        "cancelled" => Some("cancelled"),
        "all" => None,
        _ => return Err(ApiError::BadRequest("status is ok, cancelled or all".into())),
    };
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                if !acc.any("routes", "view") {
                    return Err(ApiError::Forbidden);
                }
                let mut cond = vec![format!("v.organisation_id = ?1 AND {}", acc.visit_vis_sql())];
                let mut args: Vec<rusqlite::types::Value> = vec![acc.org.clone().into()];
                let mut arg = |v: rusqlite::types::Value, cond: &mut Vec<String>, sql: &str| {
                    args.push(v);
                    cond.push(sql.replace('?', &format!("?{}", args.len())));
                };
                // Neither end given: the last 30 days (today and the 29 before).
                let from = match (&from, &to) {
                    (None, None) => books::add_days(&books::india_today(now_ms()), -(DEFAULT_LIST_DAYS - 1)),
                    _ => from.clone(),
                };
                if let Some(f) = from.as_deref().and_then(day_start_ms) {
                    arg(f.into(), &mut cond, "v.checked_in_at >= ?");
                }
                if let Some(t) = to.as_deref().and_then(|t| books::add_days(t, 1)).as_deref().and_then(day_start_ms) {
                    arg(t.into(), &mut cond, "v.checked_in_at < ?");
                }
                if let Some(p) = q.person_id.clone().filter(|p| !p.is_empty()) {
                    arg(p.into(), &mut cond, "v.person_id = ?");
                }
                if let Some(p) = q.party_id.clone().filter(|p| !p.is_empty()) {
                    arg(p.into(), &mut cond, "v.party_id = ?");
                }
                if let Some(w) = q.workspace_id.clone().filter(|w| !w.is_empty()) {
                    arg(w.into(), &mut cond, "v.workspace_id = ?");
                }
                if let Some(o) = outcome.clone() {
                    arg(o.into(), &mut cond, "v.outcome = ?");
                }
                if let Some(st) = status {
                    arg(st.to_string().into(), &mut cond, "v.status = ?");
                }
                let sql = format!("{VISIT_SELECT} WHERE {} ORDER BY v.checked_in_at DESC LIMIT {}", cond.join(" AND "), MAX_LIST + 1);
                let mut rows: Vec<VisitRow> = c.prepare(&sql)?.query_map(rusqlite::params_from_iter(args.iter()), visit_row)?.collect::<rusqlite::Result<_>>()?;
                let truncated = rows.len() > MAX_LIST;
                rows.truncate(MAX_LIST);
                let mut out = Vec::new();
                for v in &rows {
                    out.push(visit_json(c, &acc, v)?);
                }
                let team = acc.cos.iter().any(|co| co.ctx.perms.scope("routes", "view").is_some_and(|s| s != Scope::Own));
                Ok(Json(json!({ "visits": out, "from": from, "to": to, "truncated": truncated, "can_see_team": team, "far_m": FAR_M })))
            })
        })
        .await
}

// ---------- the party page ----------

fn party_location(c: &Connection, ws: &str, party: &str) -> rusqlite::Result<(Value, i64)> {
    let (lat, lng, at, by, version): (Option<f64>, Option<f64>, Option<i64>, Option<String>, i64) = c.query_row(
        "SELECT lat, lng, location_set_at, location_set_by, version FROM party WHERE id = ?1 AND workspace_id = ?2",
        params![party, ws],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    let loc = match (lat, lng) {
        (Some(lat), Some(lng)) => json!({ "lat": lat, "lng": lng, "set_at": at, "set_by": person(c, by.as_deref())? }),
        _ => Value::Null,
    };
    Ok((loc, version))
}

/// GET /parties/{id}/visits: the party page's Visits tab (parties.view for the party; visits as
/// the viewer may see them).
pub async fn party_visits(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let ws = ctx.workspace_id.clone();
                if !acc.allows(c, &ws, &id, "parties", "view")? {
                    return Err(ApiError::NotFound);
                }
                let name = party_name(c, &ws, &id)?.ok_or(ApiError::NotFound)?;
                let rows: Vec<VisitRow> = c
                    .prepare(&format!(
                        "{VISIT_SELECT} WHERE v.workspace_id = ?1 AND v.party_id = ?2 AND v.organisation_id = ?3 AND {} ORDER BY v.checked_in_at DESC LIMIT {MAX_PARTY_VISITS}",
                        acc.visit_vis_sql()
                    ))?
                    .query_map(params![ws, id, acc.org], visit_row)?
                    .collect::<rusqlite::Result<_>>()?;
                let mut out = Vec::new();
                for v in &rows {
                    out.push(visit_json(c, &acc, v)?);
                }
                let (loc, _) = party_location(c, &ws, &id)?;
                Ok(Json(json!({
                    "party": { "id": id, "name": name, "location": loc },
                    "last_visit": last_visit(c, &ws, &id)?,
                    "visits": out,
                    "can_set_location": acc.allows(c, &ws, &id, "parties", "edit")?,
                    "far_m": FAR_M,
                })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct SetLocationInput {
    visit_id: String,
}

/// POST /parties/{id}/location: "Set shop location from this visit". parties.edit for the party;
/// the visit must be at this party with a good reading the writer may see.
pub async fn set_party_location(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<SetLocationInput>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let ws = ctx.workspace_id.clone();
                if !acc.allows(tx, &ws, &id, "parties", "edit")? {
                    return Err(if acc.allows(tx, &ws, &id, "parties", "view")? { ApiError::Forbidden } else { ApiError::NotFound });
                }
                let v = visible_visit(tx, &acc, &b.visit_id)?;
                if v.ws != ws || v.party_id != id {
                    return Err(ApiError::BadRequest("that visit is not at this party".into()));
                }
                if v.status != "ok" {
                    return Err(ApiError::Conflict("that visit was cancelled".into()));
                }
                if !coords_visible(&acc, &v) {
                    return Err(ApiError::Forbidden);
                }
                let (Some(lat), Some(lng), Some(acc_m)) = (v.lat, v.lng, v.accuracy_m) else {
                    return Err(ApiError::Conflict("that visit has no location".into()));
                };
                if v.location_status != "ok" {
                    return Err(ApiError::Conflict("that visit has no location".into()));
                }
                if acc_m > SET_LOCATION_MAX_ACCURACY_M {
                    return Err(ApiError::Conflict(format!(
                        "that reading was accurate only to {} m; a shop location needs {} m or better",
                        acc_m.round(),
                        SET_LOCATION_MAX_ACCURACY_M
                    )));
                }
                let (old, _) = party_location(tx, &ws, &id)?;
                let now = now_ms();
                tx.execute(
                    "UPDATE party SET lat = ?3, lng = ?4, location_set_at = ?5, location_set_by = ?6, updated_at = ?5, updated_by = ?6, version = version + 1
                     WHERE id = ?1 AND workspace_id = ?2",
                    params![id, ws, lat, lng, now, acc.me],
                )?;
                acc.audit(tx, &ws, "party.location_set", "party", &id, json!({
                    "visit_id": v.id, "accuracy_m": acc_m, "old": old, "new": { "lat": lat, "lng": lng },
                }))?;
                let (loc, version) = party_location(tx, &ws, &id)?;
                Ok(Json(json!({ "party_id": id, "location": loc, "version": version })))
            })
        })
        .await
}

// ---------- the phone's offline pack ----------

/// GET /visits/offline-pack: today's and tomorrow's plan for me, my parties for unplanned visits,
/// and my routes, for the phone's encrypted store. No one else's coordinates; party locations are
/// only "set or not". Everything is checked again when the visits reach the server.
pub async fn offline_pack(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                if !acc.any("routes", "view") {
                    return Err(ApiError::Forbidden);
                }
                let now = now_ms();
                let today = books::india_today(now);
                let tomorrow = books::add_days(&today, 1).unwrap_or_else(|| today.clone());
                let mut plans = Vec::new();
                for d in [&today, &tomorrow] {
                    let p = load_plan(c, &acc.org, &acc.me, d)?;
                    plans.push(plan_json(c, &acc, &acc.me, d, p.as_ref())?);
                }
                let mut cos = Vec::new();
                let mut routes = Vec::new();
                for co in &acc.cos {
                    let ws = &co.ctx.workspace_id;
                    let Some(scope) = co.ctx.perms.scope("routes", "view") else { continue };
                    let ps = PartyScope::new(&co.ctx, scope);
                    let parties: Vec<Value> = c
                        .prepare(&format!(
                            "SELECT p.id, p.name, p.city, COALESCE(l.address, p.address), COALESCE(NULLIF(l.mobile, ''), NULLIF(l.phone, ''), p.phone), p.lat IS NOT NULL
                             FROM party p LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
                             WHERE p.workspace_id = ?1 AND p.archived_at IS NULL AND {} ORDER BY p.name COLLATE NOCASE LIMIT {PACK_PARTIES}",
                            ps.sql()
                        ))?
                        .query_map([ws], |r| {
                            Ok(json!({
                                "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "city": r.get::<_, Option<String>>(2)?,
                                "address": r.get::<_, Option<String>>(3)?, "phone": r.get::<_, Option<String>>(4)?, "location_set": r.get::<_, bool>(5)?,
                            }))
                        })?
                        .collect::<rusqlite::Result<_>>()?;
                    let mine: Vec<RouteRow> = c
                        .prepare(&format!("{ROUTE_SELECT} WHERE r.workspace_id = ?1 AND r.assigned_to = ?2 AND r.archived_at IS NULL ORDER BY r.name COLLATE NOCASE"))?
                        .query_map(params![ws, acc.me], route_row)?
                        .collect::<rusqlite::Result<_>>()?;
                    for r in &mine {
                        let stops: Vec<String> = route_stop_ids(c, &r.id, Some(&ps))?.into_iter().filter(|(_, v)| *v).map(|(p, _)| p).collect();
                        routes.push(json!({ "id": r.id, "workspace_id": ws, "name": r.name, "days": days_json(&r.days), "party_ids": stops }));
                    }
                    cos.push(json!({ "id": ws, "name": co.name, "parties": parties }));
                }
                Ok(Json(json!({
                    "generated_at": now, "today": today, "tomorrow": tomorrow, "me": person(c, Some(&acc.me))?,
                    "plans": plans, "companies": cos, "routes": routes,
                    "outcomes": OUTCOMES, "location_statuses": LOCATION_STATUSES, "far_m": FAR_M,
                })))
            })
        })
        .await
}

// ---------- errors ----------

/// What the visit endpoints answer when they fail: the usual error, except a bad `written_at` is a
/// 400 with its own code (like sales), so the phone can tell it from a permission refusal.
pub struct VisitError(ApiError);

impl From<ApiError> for VisitError {
    fn from(e: ApiError) -> Self {
        VisitError(e)
    }
}

impl axum::response::IntoResponse for VisitError {
    fn into_response(self) -> axum::response::Response {
        match self.0 {
            ApiError::Denied(code @ "bad_written_at", message) => {
                (axum::http::StatusCode::BAD_REQUEST, Json(json!({ "error": code, "message": message }))).into_response()
            }
            e => e.into_response(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_and_days_read_plainly() {
        // Two points in Mysuru about 1.6 km apart.
        let d = distance_m(12.3052, 76.6552, 12.3163, 76.6457);
        assert!((1500.0..2000.0).contains(&d), "{d}");
        assert_eq!(distance_m(12.0, 77.0, 12.0, 77.0), 0.0);
        // 0.001 degree of latitude is about 111 m.
        assert!((distance_m(12.0, 77.0, 12.001, 77.0) - 111.2).abs() < 1.0);
        assert_eq!(days_text(&["Thu".into(), "mon".into(), "thursday".into()]).unwrap().as_deref(), Some("mon,thu"));
        assert!(days_text(&["xyz".into()]).is_err());
        assert_eq!(days_text(&[]).unwrap(), None);
        assert_eq!(day_start_ms("1970-01-02"), Some(86_400_000 - 19_800_000));
    }

    #[test]
    fn locations_must_be_real_readings() {
        let ok = LocIn { lat: 12.3, lng: 76.6, accuracy_m: 25.0 };
        assert_eq!(clean_location(Some(ok), &None).unwrap().1, "ok");
        assert_eq!(clean_location(None, &Some("denied".into())).unwrap().1, "denied");
        assert!(clean_location(None, &None).is_err());
        assert!(clean_location(None, &Some("ok".into())).is_err());
        assert!(clean_location(Some(ok), &Some("timeout".into())).is_err());
        assert!(clean_location(Some(LocIn { lat: 91.0, ..ok }), &None).is_err());
        assert!(clean_location(Some(LocIn { lng: -181.0, ..ok }), &None).is_err());
        assert!(clean_location(Some(LocIn { accuracy_m: -1.0, ..ok }), &None).is_err());
        assert!(clean_location(Some(LocIn { lat: f64::NAN, ..ok }), &None).is_err());
        assert!(clean_location(None, &Some("somewhere".into())).is_err());
    }
}
