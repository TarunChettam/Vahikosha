//! Prices: lists kept by Vahikosha, a party's own prices, the history of every change, the MRP
//! check, Excel in and out, the one-time bring-in of Tally's prices, and the previous billed
//! price of a product for a party.
//!
//! Vahikosha holds the master price list (Tarun's answer 1, 2 Dec 2026). Tally's own prices are
//! read for reference and brought in once on a press; nothing here is written into Tally.
//!
//! A price is never overwritten. Each change adds a dated row (`price_entry`); the price on a day
//! is the latest row that has started by then. A row with no price takes the product off the list
//! (or ends a party's own price) from its date.
//!
//! Which price a party gets, first found wins: the party's own price, the party's list, the
//! party group's list, then the business's default list.
//!
//! Permissions: prices.view to see prices, prices.edit to change them (Owner and Administrator;
//! the Owner can give it to others), prices.export for Excel. Party prices and the previous billed
//! price also need the party to be within the person's party scope.

use std::collections::HashMap;
use std::io::Cursor;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use base64::Engine;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use super::products::{self, Sees};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::tally::{freshness, load_link};
use crate::ws::WsCtx;

/// Days without a sale after which a product a party used to buy is flagged as "stopped".
pub const STOPPED_AFTER_DAYS: i64 = 60;
/// Most rows one Excel file may change.
const MAX_IMPORT_ROWS: usize = 5000;

// ---------- money with and before GST ----------

/// Round a / b to the nearest whole number, halves away from zero (b > 0).
fn div_round(a: i128, b: i128) -> i64 {
    let q = if a >= 0 {
        (2 * a + b) / (2 * b)
    } else {
        -((-2 * a + b) / (2 * b))
    };
    q as i64
}

/// The same price before and with GST. Either side is None when it cannot be worked out (the
/// GST rate is not known).
pub fn both_sides(price: i64, mode: &str, gst_bp: Option<i64>) -> (Option<i64>, Option<i64>) {
    match (mode, gst_bp) {
        ("with", Some(g)) => (
            Some(div_round(price as i128 * 10_000, 10_000 + g as i128)),
            Some(price),
        ),
        ("with", None) => (None, Some(price)),
        (_, Some(g)) => (
            Some(price),
            Some(div_round(price as i128 * (10_000 + g as i128), 10_000)),
        ),
        (_, None) => (Some(price), None),
    }
}

/// Indian grouping: 123456.5 rupees -> "₹1,23,456.50".
pub fn inr(paise: i64) -> String {
    let neg = paise < 0;
    let p = paise.unsigned_abs();
    let (r, ps) = (p / 100, p % 100);
    let s = r.to_string();
    let grouped = if s.len() <= 3 {
        s
    } else {
        let (head, tail) = s.split_at(s.len() - 3);
        let mut parts = Vec::new();
        let mut h = head;
        while h.len() > 2 {
            let (a, b) = h.split_at(h.len() - 2);
            parts.push(b.to_string());
            h = a;
        }
        if !h.is_empty() {
            parts.push(h.to_string());
        }
        parts.reverse();
        format!("{},{tail}", parts.join(","))
    };
    format!("{}₹{grouped}.{ps:02}", if neg { "-" } else { "" })
}

/// What the price checks need to know about a product.
#[derive(Debug, Clone)]
pub struct Tax {
    pub name: String,
    pub unit: Option<String>,
    pub gst_bp: Option<i64>,
    pub mrp: Option<i64>,
}

fn tax_of(c: &Connection, ws: &str, product: &str) -> ApiResult<Tax> {
    c.query_row(
        "SELECT p.name, COALESCE(i.unit, p.unit), COALESCE(i.gst_rate_bp, p.gst_rate_bp), p.mrp_paise
         FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
         WHERE p.workspace_id = ?1 AND p.id = ?2",
        params![ws, product],
        |r| Ok(Tax { name: r.get(0)?, unit: r.get(1)?, gst_bp: r.get(2)?, mrp: r.get(3)? }),
    )
    .optional()?
    .ok_or_else(|| ApiError::BadRequest("that product is not in this business".into()))
}

/// Why a price may not be used, or None. The MRP includes GST, so a price before GST is compared
/// after adding GST (when the rate is known).
pub fn mrp_problem(price: i64, mode: &str, t: &Tax) -> Option<String> {
    let mrp = t.mrp?;
    let (_, with) = both_sides(price, mode, t.gst_bp);
    let compared = with.unwrap_or(price);
    (compared > mrp).then(|| {
        if mode == "before" && t.gst_bp.is_some() {
            format!(
                "{}: {} before GST is {} with GST, above the MRP of {}",
                t.name,
                inr(price),
                inr(compared),
                inr(mrp)
            )
        } else {
            format!(
                "{}: {} is above the MRP of {}",
                t.name,
                inr(price),
                inr(mrp)
            )
        }
    })
}

// ---------- reading prices ----------

/// One dated price row.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: String,
    pub price: Option<i64>,
    pub gst_mode: String,
    pub starts_on: String,
    pub reason: Option<String>,
    pub source: String,
    pub created_at: i64,
    pub created_by: Option<String>,
}

impl Entry {
    fn json(&self, gst_bp: Option<i64>) -> Value {
        let (before, with) = self
            .price
            .map(|p| both_sides(p, &self.gst_mode, gst_bp))
            .unwrap_or((None, None));
        json!({
            "id": self.id, "price_paise": self.price, "gst_mode": self.gst_mode, "starts_on": self.starts_on,
            "before_gst_paise": before, "with_gst_paise": with,
            "reason": self.reason, "source": self.source, "set_at": self.created_at, "set_by": self.created_by,
        })
    }
}

const ENTRY_COLS: &str = "e.id, e.price_paise, e.gst_mode, e.starts_on, e.reason, e.source, e.created_at, u.display_name";

fn entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: r.get(0)?,
        price: r.get(1)?,
        gst_mode: r.get(2)?,
        starts_on: r.get(3)?,
        reason: r.get(4)?,
        source: r.get(5)?,
        created_at: r.get(6)?,
        created_by: r.get(7)?,
    })
}

/// The row in force on `day` and the next one waiting to start, for a list (`on` = "list_id")
/// or a party (`on` = "party_id").
fn in_force(
    c: &Connection,
    on: &str,
    owner: &str,
    product: &str,
    day: &str,
) -> rusqlite::Result<(Option<Entry>, Option<Entry>)> {
    let now = c
        .query_row(
            &format!(
                "SELECT {ENTRY_COLS} FROM price_entry e LEFT JOIN app_user u ON u.id = e.created_by
                 WHERE e.{on} = ?1 AND e.product_id = ?2 AND e.starts_on <= ?3
                 ORDER BY e.starts_on DESC, e.created_at DESC, e.rowid DESC LIMIT 1"
            ),
            params![owner, product, day],
            entry,
        )
        .optional()?;
    let next = c
        .query_row(
            &format!(
                "SELECT {ENTRY_COLS} FROM price_entry e LEFT JOIN app_user u ON u.id = e.created_by
                 WHERE e.{on} = ?1 AND e.product_id = ?2 AND e.starts_on > ?3
                 ORDER BY e.starts_on, e.created_at DESC, e.rowid DESC LIMIT 1"
            ),
            params![owner, product, day],
            entry,
        )
        .optional()?;
    Ok((now, next))
}

/// The price a party pays for a product today, and where it comes from.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub entry: Entry,
    /// "party" (the party's own price), "party_list", "group_list" or "default_list".
    pub source: &'static str,
    pub list: Option<(String, String)>,
}

impl Resolved {
    pub fn json(&self, gst_bp: Option<i64>) -> Value {
        let mut v = self.entry.json(gst_bp);
        v["from"] = json!(self.source);
        v["list"] = self
            .list
            .as_ref()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .unwrap_or(Value::Null);
        v
    }
}

/// The lists a party buys on, in the order they are tried: its own list, its group's list, the
/// default list. Archived lists are skipped.
pub fn lists_for_party(
    c: &Connection,
    ws: &str,
    party: Option<&str>,
) -> rusqlite::Result<Vec<(&'static str, String, String)>> {
    let mut out = Vec::new();
    if let Some(pid) = party {
        let row: Option<(Option<String>, Option<String>)> = c
            .query_row(
                "SELECT p.price_list_id, g.price_list_id FROM party p LEFT JOIN party_group g ON g.id = p.group_id
                 WHERE p.workspace_id = ?1 AND p.id = ?2",
                params![ws, pid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((own, group)) = row {
            for (src, id) in [("party_list", own), ("group_list", group)] {
                if let Some(id) = id
                    && let Some(name) = live_list_name(c, ws, &id)?
                {
                    out.push((src, id, name));
                }
            }
        }
    }
    if let Some((id, name)) = c
        .query_row(
            "SELECT id, name FROM price_list WHERE workspace_id = ?1 AND is_default = 1 AND archived_at IS NULL",
            [ws],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        out.push(("default_list", id, name));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|(_, id, _)| seen.insert(id.clone()));
    Ok(out)
}

fn live_list_name(c: &Connection, ws: &str, id: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT name FROM price_list WHERE workspace_id = ?1 AND id = ?2 AND archived_at IS NULL",
        params![ws, id],
        |r| r.get(0),
    )
    .optional()
}

pub fn resolve(
    c: &Connection,
    ws: &str,
    party: Option<&str>,
    product: &str,
    day: &str,
) -> rusqlite::Result<Option<Resolved>> {
    if let Some(pid) = party
        && let (Some(e), _) = in_force(c, "party_id", pid, product, day)?
        && e.price.is_some()
    {
        return Ok(Some(Resolved {
            entry: e,
            source: "party",
            list: None,
        }));
    }
    for (src, id, name) in lists_for_party(c, ws, party)? {
        if let (Some(e), _) = in_force(c, "list_id", &id, product, day)?
            && e.price.is_some()
        {
            return Ok(Some(Resolved {
                entry: e,
                source: src,
                list: Some((id, name)),
            }));
        }
    }
    Ok(None)
}

/// Tally's standard selling price of the product's stock item in force today (for reference).
fn tally_standard(
    c: &Connection,
    ws: &str,
    product: &str,
    day: &str,
) -> rusqlite::Result<Option<(i64, Option<String>, String)>> {
    c.query_row(
        "SELECT t.rate_paise, t.unit, t.starts_on FROM tally_item_price t
         JOIN product p ON p.workspace_id = t.workspace_id AND p.tally_item_guid = t.item_guid
         WHERE t.workspace_id = ?1 AND p.id = ?2 AND t.level = '' AND t.starts_on <= ?3
         ORDER BY t.starts_on DESC LIMIT 1",
        params![ws, product, day],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
}

// ---------- price lists ----------

fn list_json(
    c: &Connection,
    ws: &str,
    r: &rusqlite::Row<'_>,
    today: &str,
) -> rusqlite::Result<Value> {
    let id: String = r.get(0)?;
    let priced: i64 = c.query_row(
        "SELECT COUNT(*) FROM product p WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL AND (
            SELECT e.price_paise FROM price_entry e WHERE e.list_id = ?2 AND e.product_id = p.id AND e.starts_on <= ?3
            ORDER BY e.starts_on DESC, e.created_at DESC, e.rowid DESC LIMIT 1) IS NOT NULL",
        params![ws, id, today],
        |r| r.get(0),
    )?;
    let parties: i64 = c.query_row("SELECT COUNT(*) FROM party WHERE workspace_id = ?1 AND price_list_id = ?2 AND archived_at IS NULL", params![ws, id], |r| r.get(0))?;
    let groups: i64 = c.query_row("SELECT COUNT(*) FROM party_group WHERE workspace_id = ?1 AND price_list_id = ?2 AND archived_at IS NULL", params![ws, id], |r| r.get(0))?;
    Ok(json!({
        "id": id, "name": r.get::<_, String>(1)?, "gst_mode": r.get::<_, String>(2)?, "is_default": r.get::<_, bool>(3)?,
        "note": r.get::<_, Option<String>>(4)?, "archived": r.get::<_, Option<i64>>(5)?.is_some(),
        "updated_at": r.get::<_, i64>(6)?, "version": r.get::<_, i64>(7)?,
        "priced_products": priced, "parties": parties, "groups": groups,
    }))
}

const LIST_COLS: &str = "id, name, gst_mode, is_default, note, archived_at, updated_at, version";

fn load_list(c: &Connection, ws: &str, id: &str) -> ApiResult<Value> {
    let today = books::india_today(now_ms());
    c.query_row(
        &format!("SELECT {LIST_COLS} FROM price_list WHERE workspace_id = ?1 AND id = ?2"),
        params![ws, id],
        |r| list_json(c, ws, r, &today),
    )
    .optional()?
    .ok_or(ApiError::NotFound)
}

pub async fn list_price_lists(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("prices", "view")?;
    let ws = ctx.workspace_id.clone();
    let can_edit = ctx.perms.allows("prices", "edit");
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let today = books::india_today(now_ms());
                let lists: Vec<Value> = c
                    .prepare(&format!(
                        "SELECT {LIST_COLS} FROM price_list WHERE workspace_id = ?1 ORDER BY archived_at IS NOT NULL, is_default DESC, name COLLATE NOCASE"
                    ))?
                    .query_map([&ws], |r| list_json(c, &ws, r, &today))?
                    .collect::<rusqlite::Result<_>>()?;
                let levels: Vec<(String, i64)> = c
                    .prepare(
                        "SELECT level, COUNT(DISTINCT item_guid) FROM tally_item_price WHERE workspace_id = ?1
                         GROUP BY level ORDER BY level <> '', level COLLATE NOCASE",
                    )?
                    .query_map([&ws], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                let (at, by): (Option<i64>, Option<String>) = c.query_row(
                    "SELECT w.prices_from_tally_at, u.display_name FROM workspace w LEFT JOIN app_user u ON u.id = w.prices_from_tally_by WHERE w.id = ?1",
                    [&ws],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                Ok::<_, ApiError>(json!({
                    "lists": lists,
                    "can_edit": can_edit,
                    "tally": {
                        "brought_in_at": at, "brought_in_by": by,
                        "levels": levels.iter().map(|(l, n)| json!({ "level": if l.is_empty() { None } else { Some(l) }, "name": tally_list_name(l), "items": n })).collect::<Vec<_>>(),
                    },
                }))
            })?))
        })
        .await
}

fn tally_list_name(level: &str) -> String {
    if level.is_empty() {
        "Standard price (from Tally)".into()
    } else {
        level.chars().take(60).collect()
    }
}

#[derive(Deserialize, Default)]
pub struct ListInput {
    name: Option<String>,
    gst_mode: Option<String>,
    is_default: Option<bool>,
    note: Option<String>,
    archived: Option<bool>,
    version: Option<i64>,
}

fn check_mode(m: &str) -> ApiResult<()> {
    if matches!(m, "with" | "before") {
        Ok(())
    } else {
        Err(ApiError::BadRequest(
            "prices are either with GST or before GST".into(),
        ))
    }
}

fn clean(v: &Option<String>, max: usize, what: &str) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.chars().count() > max => Err(ApiError::BadRequest(format!(
            "keep the {what} under {max} characters"
        ))),
        Some(s) => Ok(Some(s.to_string())),
    }
}

fn make_default(tx: &Transaction<'_>, ws: &str, id: &str, now: i64) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE price_list SET is_default = 0, updated_at = ?3, version = version + 1 WHERE workspace_id = ?1 AND is_default = 1 AND id <> ?2",
        params![ws, id, now],
    )?;
    tx.execute(
        "UPDATE price_list SET is_default = 1 WHERE workspace_id = ?1 AND id = ?2",
        params![ws, id],
    )?;
    Ok(())
}

fn insert_list(
    tx: &Transaction<'_>,
    ws: &str,
    name: &str,
    mode: &str,
    default: bool,
    note: Option<&str>,
    me: &str,
) -> ApiResult<String> {
    let taken: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM price_list WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE)", params![ws, name], |r| r.get(0))?;
    if taken {
        return Err(ApiError::Conflict(format!(
            "there is already a price list called \"{name}\""
        )));
    }
    let first: bool = tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM price_list WHERE workspace_id = ?1 AND archived_at IS NULL)", [ws], |r| r.get(0))?;
    let (id, now) = (new_id(), now_ms());
    tx.execute(
        "INSERT INTO price_list (id, workspace_id, name, gst_mode, is_default, note, created_at, created_by, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7, ?6, ?7)",
        params![id, ws, name, mode, note, now, me],
    )?;
    // The first list is the default until the business picks another.
    if default || first {
        make_default(tx, ws, &id, now)?;
    }
    Ok(id)
}

pub async fn create_price_list(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<ListInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    let name = clean(&b.name, 60, "name")?.ok_or_else(|| {
        ApiError::BadRequest("give the list a name, for example Retail or Dealer".into())
    })?;
    let mode = b.gst_mode.clone().ok_or_else(|| {
        ApiError::BadRequest("say whether prices on this list include GST".into())
    })?;
    check_mode(&mode)?;
    let note = clean(&b.note, 300, "note")?;
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            let id = s.store.write(|tx| {
                let id = insert_list(
                    tx,
                    &ws,
                    &name,
                    &mode,
                    b.is_default.unwrap_or(false),
                    note.as_deref(),
                    &me,
                )?;
                ctx.audit(
                    tx,
                    "price_list.created",
                    "price_list",
                    Some(&id),
                    json!({ "name": name, "gst_mode": mode }),
                )?;
                Ok::<_, ApiError>(id)
            })?;
            Ok(Json(s.store.read(|c| load_list(c, &ws, &id))?))
        })
        .await
}

pub async fn update_price_list(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<ListInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let before = load_list(tx, &ws, &id)?;
                if let Some(v) = b.version
                    && before["version"].as_i64() != Some(v)
                {
                    return Err(ApiError::Conflict("someone else changed this list; reload and try again".into()));
                }
                let now = now_ms();
                if let Some(name) = clean(&b.name, 60, "name")?
                    && Some(name.as_str()) != before["name"].as_str()
                {
                    let taken: bool = tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM price_list WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND id <> ?3)",
                        params![ws, name, id],
                        |r| r.get(0),
                    )?;
                    if taken {
                        return Err(ApiError::Conflict(format!("there is already a price list called \"{name}\"")));
                    }
                    tx.execute("UPDATE price_list SET name = ?2 WHERE id = ?1", params![id, name])?;
                }
                if let Some(mode) = &b.gst_mode
                    && Some(mode.as_str()) != before["gst_mode"].as_str()
                {
                    check_mode(mode)?;
                    let used: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM price_entry WHERE list_id = ?1)", [&id], |r| r.get(0))?;
                    if used {
                        return Err(ApiError::Conflict(
                            "this list already has prices, so whether they include GST cannot change. Make a new list instead.".into(),
                        ));
                    }
                    tx.execute("UPDATE price_list SET gst_mode = ?2 WHERE id = ?1", params![id, mode])?;
                }
                if b.note.is_some() {
                    tx.execute("UPDATE price_list SET note = ?2 WHERE id = ?1", params![id, clean(&b.note, 300, "note")?])?;
                }
                match b.archived {
                    Some(true) if !before["archived"].as_bool().unwrap_or(false) => {
                        if before["is_default"].as_bool() == Some(true) {
                            return Err(ApiError::Conflict("this is the default list. Make another list the default first.".into()));
                        }
                        let (p, g) = (before["parties"].as_i64().unwrap_or(0), before["groups"].as_i64().unwrap_or(0));
                        if p + g > 0 {
                            return Err(ApiError::Conflict(format!(
                                "{p} parties and {g} party groups buy on this list. Move them to another list first."
                            )));
                        }
                        tx.execute("UPDATE price_list SET archived_at = ?2 WHERE id = ?1", params![id, now])?;
                    }
                    Some(false) => {
                        tx.execute("UPDATE price_list SET archived_at = NULL WHERE id = ?1", [&id])?;
                    }
                    _ => {}
                }
                if b.is_default == Some(true) {
                    if b.archived == Some(true) || (before["archived"].as_bool() == Some(true) && b.archived != Some(false)) {
                        return Err(ApiError::BadRequest("an archived list cannot be the default".into()));
                    }
                    make_default(tx, &ws, &id, now)?;
                }
                tx.execute(
                    "UPDATE price_list SET updated_at = ?2, updated_by = ?3, version = version + 1 WHERE id = ?1",
                    params![id, now, me],
                )?;
                let after = load_list(tx, &ws, &id)?;
                ctx.audit(tx, "price_list.updated", "price_list", Some(&id), json!({ "before": before, "after": after }))?;
                Ok(())
            })?;
            Ok(Json(s.store.read(|c| load_list(c, &ws, &id))?))
        })
        .await
}

/// id, name, unit, hsn, GST rate, MRP, linked to Tally.
type ListProduct = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    bool,
);

#[derive(Deserialize, Default)]
pub struct PricesQuery {
    q: Option<String>,
    category_id: Option<String>,
    /// "missing" (no price on this list), "priced", "upcoming".
    show: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

/// Every product with its price on one list: in force today, the next change waiting to start,
/// and Tally's standard price for reference.
pub async fn list_prices(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Query(q): Query<PricesQuery>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let list = load_list(c, &ws, &id)?;
                let today = books::india_today(now_ms());
                let rows = list_rows(
                    c,
                    &ws,
                    &id,
                    &today,
                    q.q.as_deref(),
                    q.category_id.as_deref(),
                )?;
                let rows: Vec<Value> = rows
                    .into_iter()
                    .filter(|r| match q.show.as_deref() {
                        Some("missing") => r["current"]["price_paise"].is_null(),
                        Some("priced") => !r["current"]["price_paise"].is_null(),
                        Some("upcoming") => !r["upcoming"].is_null(),
                        _ => true,
                    })
                    .collect();
                let total = rows.len();
                let limit = q.limit.unwrap_or(200).clamp(1, 1000) as usize;
                let offset = q.offset.unwrap_or(0).max(0) as usize;
                Ok::<_, ApiError>(json!({
                    "list": list,
                    "today": today,
                    "products": rows.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),
                    "total": total,
                }))
            })?))
        })
        .await
}

fn list_rows(
    c: &Connection,
    ws: &str,
    list: &str,
    today: &str,
    q: Option<&str>,
    category: Option<&str>,
) -> ApiResult<Vec<Value>> {
    let like = format!("%{}%", q.unwrap_or("").trim().replace(['%', '_'], ""));
    let prods: Vec<ListProduct> = c
        .prepare(
            "SELECT p.id, p.name, COALESCE(i.unit, p.unit), COALESCE(i.hsn, p.hsn), COALESCE(i.gst_rate_bp, p.gst_rate_bp), p.mrp_paise,
                    p.tally_item_guid IS NOT NULL
             FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
             WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL
               AND (p.name LIKE ?2 OR IFNULL(p.other_names, '') LIKE ?2 OR IFNULL(p.barcode, '') LIKE ?2 OR IFNULL(p.brand, '') LIKE ?2)
               AND (?3 = '' OR p.category_id = ?3)
             ORDER BY p.name COLLATE NOCASE",
        )?
        .query_map(params![ws, like, category.unwrap_or("")], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(prods.len());
    for (pid, name, unit, hsn, gst, mrp, linked) in prods {
        let (now, next) = in_force(c, "list_id", list, &pid, today)?;
        let tally = tally_standard(c, ws, &pid, today)?;
        out.push(json!({
            "product_id": pid, "name": name, "unit": unit, "hsn": hsn, "gst_rate_bp": gst, "mrp_paise": mrp, "in_tally": linked,
            "current": now.map(|e| e.json(gst)).unwrap_or(Value::Null),
            "upcoming": next.map(|e| e.json(gst)).unwrap_or(Value::Null),
            "tally_price": tally.map(|(p, u, d)| json!({ "price_paise": p, "unit": u, "starts_on": d, "gst_mode": "before" })),
        }));
    }
    Ok(out)
}

#[derive(Deserialize, Clone)]
pub struct PriceItem {
    product_id: String,
    /// None takes the product off the list from the start date.
    price_paise: Option<i64>,
}

#[derive(Deserialize)]
pub struct SetPrices {
    items: Vec<PriceItem>,
    /// YYYY-MM-DD; today when left out.
    starts_on: Option<String>,
    reason: Option<String>,
    /// Check and report what would change, without saving.
    #[serde(default)]
    check_only: bool,
}

/// What a set of price changes would do: rows to add, rows that change nothing, and problems that
/// stop the whole set.
struct Plan {
    adds: Vec<(String, Option<i64>)>,
    changes: Vec<Value>,
    unchanged: usize,
    problems: Vec<String>,
}

fn check_starts_on(s: &Option<String>, today: &str) -> ApiResult<String> {
    match s.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(today.to_string()),
        Some(d) if books::valid_date(d) => {
            if books::days_between(today, d).is_some_and(|n| n < -366) {
                return Err(ApiError::BadRequest(
                    "a price can start at most a year back".into(),
                ));
            }
            Ok(d.to_string())
        }
        Some(_) => Err(ApiError::BadRequest(
            "the start date is not a real date".into(),
        )),
    }
}

/// `on` is "list_id" or "party_id".
fn plan(
    c: &Connection,
    ws: &str,
    on: &str,
    owner: &str,
    mode: &str,
    items: &[PriceItem],
    starts_on: &str,
) -> ApiResult<Plan> {
    let mut p = Plan {
        adds: Vec::new(),
        changes: Vec::new(),
        unchanged: 0,
        problems: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for it in items {
        if !seen.insert(it.product_id.clone()) {
            p.problems
                .push("the same product is in the list twice".into());
            continue;
        }
        let t = match tax_of(c, ws, &it.product_id) {
            Ok(t) => t,
            Err(_) => {
                p.problems
                    .push(format!("product {} is not in this business", it.product_id));
                continue;
            }
        };
        if let Some(price) = it.price_paise {
            if price <= 0 {
                p.problems
                    .push(format!("{}: a price must be more than zero", t.name));
                continue;
            }
            if price > 100_000_000_000 {
                p.problems
                    .push(format!("{}: that price is too large", t.name));
                continue;
            }
            if let Some(why) = mrp_problem(price, mode, &t) {
                p.problems.push(why);
                continue;
            }
        }
        let (now, _) = in_force(c, on, owner, &it.product_id, starts_on)?;
        let old = now.as_ref().and_then(|e| e.price);
        let same_day_later: bool = c.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM price_entry WHERE {on} = ?1 AND product_id = ?2 AND starts_on > ?3)"),
            params![owner, it.product_id, starts_on],
            |r| r.get(0),
        )?;
        if old == it.price_paise && !same_day_later {
            p.unchanged += 1;
            continue;
        }
        p.changes.push(json!({ "product_id": it.product_id, "name": t.name, "unit": t.unit, "old_paise": old, "new_paise": it.price_paise }));
        p.adds.push((it.product_id.clone(), it.price_paise));
    }
    Ok(p)
}

fn problems_error(problems: &[String]) -> ApiError {
    let more = if problems.len() > 3 {
        format!(" (and {} more)", problems.len() - 3)
    } else {
        String::new()
    };
    ApiError::BadRequest(format!(
        "Nothing was saved. {}{more}",
        problems
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("; ")
    ))
}

#[allow(clippy::too_many_arguments)]
fn save_plan(
    tx: &Transaction<'_>,
    ctx: &WsCtx,
    on: &str,
    owner: &str,
    mode: &str,
    p: &Plan,
    starts_on: &str,
    reason: Option<&str>,
    source: &str,
) -> ApiResult<()> {
    let now = now_ms();
    let (list_id, party_id) = if on == "list_id" {
        (Some(owner), None)
    } else {
        (None, Some(owner))
    };
    for (product, price) in &p.adds {
        tx.execute(
            "INSERT INTO price_entry (id, workspace_id, list_id, party_id, product_id, price_paise, gst_mode, starts_on, reason, source, created_at, created_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![new_id(), ctx.workspace_id, list_id, party_id, product, price, mode, starts_on, reason, source, now, ctx.auth.user_id],
        )?;
    }
    if !p.adds.is_empty() {
        ctx.audit(
            tx,
            if on == "list_id" { "prices.set" } else { "party_prices.set" },
            if on == "list_id" { "price_list" } else { "party" },
            Some(owner),
            json!({ "starts_on": starts_on, "reason": reason, "source": source, "changes": p.changes }),
        )?;
    }
    Ok(())
}

pub async fn set_prices(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<SetPrices>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    if b.items.is_empty() || b.items.len() > MAX_IMPORT_ROWS {
        return Err(ApiError::BadRequest(format!(
            "send between 1 and {MAX_IMPORT_ROWS} prices at a time"
        )));
    }
    let reason = clean(&b.reason, 300, "reason")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.write(|tx| {
                let list = load_list(tx, &ws, &id)?;
                if list["archived"].as_bool() == Some(true) {
                    return Err(ApiError::Conflict(
                        "this list is archived; bring it back before changing prices".into(),
                    ));
                }
                let today = books::india_today(now_ms());
                let starts_on = check_starts_on(&b.starts_on, &today)?;
                let mode = list["gst_mode"].as_str().unwrap_or("before").to_string();
                let p = plan(tx, &ws, "list_id", &id, &mode, &b.items, &starts_on)?;
                if !b.check_only {
                    if !p.problems.is_empty() {
                        return Err(problems_error(&p.problems));
                    }
                    save_plan(
                        tx,
                        &ctx,
                        "list_id",
                        &id,
                        &mode,
                        &p,
                        &starts_on,
                        reason.as_deref(),
                        "manual",
                    )?;
                }
                Ok::<_, ApiError>(json!({
                    "saved": !b.check_only, "starts_on": starts_on, "changes": p.changes,
                    "unchanged": p.unchanged, "problems": p.problems,
                }))
            })?))
        })
        .await
}

/// A product's prices: on every list (with history), each party's own price the person may see,
/// and Tally's prices for reference.
pub async fn product_prices(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "view")?;
    let party_scope = ctx
        .require("parties", "view")
        .ok()
        .map(|sc| PartyScope::new(&ctx, sc));
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let t = tax_of(c, &ws, &id).map_err(|_| ApiError::NotFound)?;
                let today = books::india_today(now_ms());
                let lists: Vec<(String, String, String, bool, bool)> = c
                    .prepare("SELECT id, name, gst_mode, is_default, archived_at IS NOT NULL FROM price_list WHERE workspace_id = ?1 ORDER BY archived_at IS NOT NULL, is_default DESC, name COLLATE NOCASE")?
                    .query_map([&ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                let mut out = Vec::new();
                for (lid, name, mode, def, archived) in lists {
                    let (now, next) = in_force(c, "list_id", &lid, &id, &today)?;
                    let history: Vec<Value> = c
                        .prepare(&format!(
                            "SELECT {ENTRY_COLS} FROM price_entry e LEFT JOIN app_user u ON u.id = e.created_by
                             WHERE e.list_id = ?1 AND e.product_id = ?2 ORDER BY e.starts_on DESC, e.created_at DESC, e.rowid DESC LIMIT 50"
                        ))?
                        .query_map(params![lid, id], entry)?
                        .map(|e| e.map(|e| e.json(t.gst_bp)))
                        .collect::<rusqlite::Result<_>>()?;
                    out.push(json!({
                        "list": { "id": lid, "name": name, "gst_mode": mode, "is_default": def, "archived": archived },
                        "current": now.map(|e| e.json(t.gst_bp)), "upcoming": next.map(|e| e.json(t.gst_bp)), "history": history,
                    }));
                }
                let mut party_prices = Vec::new();
                if let Some(sc) = &party_scope {
                    let parties: Vec<(String, String)> = c
                        .prepare(&format!(
                            "SELECT DISTINCT p.id, p.name FROM price_entry e JOIN party p ON p.id = e.party_id
                             WHERE e.workspace_id = ?1 AND e.product_id = ?2 AND {} ORDER BY p.name COLLATE NOCASE",
                            sc.sql()
                        ))?
                        .query_map(params![ws, id], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    for (pid, pname) in parties {
                        let (now, next) = in_force(c, "party_id", &pid, &id, &today)?;
                        if now.as_ref().and_then(|e| e.price).is_none() && next.is_none() {
                            continue;
                        }
                        party_prices.push(json!({
                            "party": { "id": pid, "name": pname },
                            "current": now.map(|e| e.json(t.gst_bp)), "upcoming": next.map(|e| e.json(t.gst_bp)),
                        }));
                    }
                }
                let tally: Vec<Value> = c
                    .prepare(
                        "SELECT t.level, t.starts_on, t.from_qty, t.rate_paise, t.unit, t.discount_bp FROM tally_item_price t
                         JOIN product p ON p.workspace_id = t.workspace_id AND p.tally_item_guid = t.item_guid
                         WHERE t.workspace_id = ?1 AND p.id = ?2 ORDER BY t.level <> '', t.level, t.starts_on DESC, t.from_qty",
                    )?
                    .query_map(params![ws, id], |r| {
                        let level: String = r.get(0)?;
                        Ok(json!({
                            "level": if level.is_empty() { None } else { Some(level) }, "starts_on": r.get::<_, String>(1)?,
                            "from_qty": r.get::<_, i64>(2)?, "price_paise": r.get::<_, i64>(3)?, "unit": r.get::<_, Option<String>>(4)?,
                            "discount_bp": r.get::<_, Option<i64>>(5)?, "gst_mode": "before",
                        }))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                Ok::<_, ApiError>(json!({
                    "product": { "id": id, "name": t.name, "unit": t.unit, "gst_rate_bp": t.gst_bp, "mrp_paise": t.mrp },
                    "lists": out, "party_prices": party_prices, "tally": tally, "today": today,
                    "can_edit": ctx.perms.allows("prices", "edit"),
                }))
            })?))
        })
        .await
}

// ---------- parties ----------

/// May this person see this party? (parties.view within their scope)
fn party_in_scope(c: &Connection, ctx: &WsCtx, party: &str) -> ApiResult<PartyScope> {
    let sc = PartyScope::new(ctx, ctx.require("parties", "view")?);
    if !sc.allows_party(c, &ctx.workspace_id, party)? {
        return Err(ApiError::NotFound);
    }
    Ok(sc)
}

#[derive(Deserialize)]
pub struct AssignList {
    list_id: Option<String>,
}

fn check_list(c: &Connection, ws: &str, list: &Option<String>) -> ApiResult<()> {
    if let Some(l) = list
        && live_list_name(c, ws, l)?.is_none()
    {
        return Err(ApiError::BadRequest(
            "that price list is not available".into(),
        ));
    }
    Ok(())
}

pub async fn set_party_list(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, party)): Path<(String, String)>,
    Json(b): Json<AssignList>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.write(|tx| {
                party_in_scope(tx, &ctx, &party)?;
                check_list(tx, &ws, &b.list_id)?;
                let old: Option<String> = tx.query_row("SELECT price_list_id FROM party WHERE id = ?1", [&party], |r| r.get(0))?;
                tx.execute(
                    "UPDATE party SET price_list_id = ?2, updated_at = ?3, updated_by = ?4, version = version + 1 WHERE id = ?1",
                    params![party, b.list_id, now_ms(), ctx.auth.user_id],
                )?;
                ctx.audit(tx, "party.price_list", "party", Some(&party), json!({ "before": old, "after": b.list_id }))?;
                Ok::<_, ApiError>(json!({ "ok": true }))
            })?))
        })
        .await
}

pub async fn set_group_list(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, group)): Path<(String, String)>,
    Json(b): Json<AssignList>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    ctx.require("parties", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.write(|tx| {
                let old: Option<Option<String>> = tx
                    .query_row(
                        "SELECT price_list_id FROM party_group WHERE workspace_id = ?1 AND id = ?2",
                        params![ws, group],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(old) = old else {
                    return Err(ApiError::NotFound);
                };
                check_list(tx, &ws, &b.list_id)?;
                tx.execute(
                    "UPDATE party_group SET price_list_id = ?2 WHERE id = ?1",
                    params![group, b.list_id],
                )?;
                ctx.audit(
                    tx,
                    "party_group.price_list",
                    "party_group",
                    Some(&group),
                    json!({ "before": old, "after": b.list_id }),
                )?;
                Ok::<_, ApiError>(json!({ "ok": true }))
            })?))
        })
        .await
}

#[derive(Deserialize)]
pub struct PartyPrice {
    product_id: String,
    price_paise: Option<i64>,
    gst_mode: String,
    starts_on: Option<String>,
    reason: Option<String>,
}

/// Set (or end, with no price) a party's own price for one product.
pub async fn set_party_price(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, party)): Path<(String, String)>,
    Json(b): Json<PartyPrice>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    check_mode(&b.gst_mode)?;
    let reason = clean(&b.reason, 300, "reason")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.write(|tx| {
                party_in_scope(tx, &ctx, &party)?;
                let today = books::india_today(now_ms());
                let starts_on = check_starts_on(&b.starts_on, &today)?;
                let items = [PriceItem {
                    product_id: b.product_id.clone(),
                    price_paise: b.price_paise,
                }];
                let p = plan(tx, &ws, "party_id", &party, &b.gst_mode, &items, &starts_on)?;
                if !p.problems.is_empty() {
                    return Err(problems_error(&p.problems));
                }
                save_plan(
                    tx,
                    &ctx,
                    "party_id",
                    &party,
                    &b.gst_mode,
                    &p,
                    &starts_on,
                    reason.as_deref(),
                    "manual",
                )?;
                Ok::<_, ApiError>(
                    json!({ "saved": true, "changes": p.changes, "unchanged": p.unchanged }),
                )
            })?))
        })
        .await
}

/// The party's price setup: which list it buys on and why, and its own prices.
pub async fn party_pricing(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, party)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                party_in_scope(c, &ctx, &party)?;
                let today = books::india_today(now_ms());
                let (own, group, group_name): (Option<String>, Option<String>, Option<String>) = c.query_row(
                    "SELECT p.price_list_id, g.price_list_id, g.name FROM party p LEFT JOIN party_group g ON g.id = p.group_id WHERE p.id = ?1",
                    [&party],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                let lists = lists_for_party(c, &ws, Some(&party))?;
                let products: Vec<(String, String, Option<String>, Option<i64>)> = c
                    .prepare(
                        "SELECT DISTINCT p.id, p.name, COALESCE(i.unit, p.unit), COALESCE(i.gst_rate_bp, p.gst_rate_bp)
                         FROM price_entry e JOIN product p ON p.id = e.product_id
                         LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
                         WHERE e.party_id = ?1 ORDER BY p.name COLLATE NOCASE",
                    )?
                    .query_map([&party], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                let mut own_prices = Vec::new();
                for (pid, name, unit, gst) in products {
                    let (now, next) = in_force(c, "party_id", &party, &pid, &today)?;
                    if now.as_ref().and_then(|e| e.price).is_none() && next.is_none() {
                        continue;
                    }
                    own_prices.push(json!({
                        "product": { "id": pid, "name": name, "unit": unit },
                        "current": now.map(|e| e.json(gst)), "upcoming": next.map(|e| e.json(gst)),
                    }));
                }
                Ok::<_, ApiError>(json!({
                    "own_list_id": own, "group_list_id": group, "group": group_name,
                    "buys_on": lists.first().map(|(src, id, name)| json!({ "from": src, "id": id, "name": name })),
                    "own_prices": own_prices,
                    "can_edit": ctx.perms.allows("prices", "edit"),
                }))
            })?))
        })
        .await
}

// ---------- previous billed price ----------

/// Voucher types that are sales: "Sales" and the types made under it.
const SALES_TYPES: &str = "SELECT 'Sales' AS name UNION SELECT name FROM tally_master
    WHERE workspace_id = ?1 AND kind = 'voucher_type' AND parent = 'Sales' AND deleted_in_tally = 0";

/// The last prices a product was billed at to a party, from the Tally copy. Tally's rates on
/// sales lines are before GST. Each missing case says plainly why there is nothing to show.
pub fn previous_price(c: &Connection, ws: &str, party: &str, product: &str) -> ApiResult<Value> {
    let item: Option<Option<String>> = c
        .query_row(
            "SELECT i.name FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
             WHERE p.workspace_id = ?1 AND p.id = ?2",
            params![ws, product],
            |r| r.get(0),
        )
        .optional()?;
    let Some(item) = item else {
        return Err(ApiError::NotFound);
    };
    let ledger: Option<Option<String>> = c
        .query_row(
            "SELECT l.name FROM party p LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
             WHERE p.workspace_id = ?1 AND p.id = ?2",
            params![ws, party],
            |r| r.get(0),
        )
        .optional()?;
    let Some(ledger) = ledger else {
        return Err(ApiError::NotFound);
    };
    let link = load_link(c, ws)?;
    let fresh = freshness(link.as_ref(), now_ms());
    let stale = serde_json::to_value(&fresh)?;
    let base = |state: &str, message: &str| json!({ "state": state, "message": message, "freshness": stale, "gst_mode": "before" });
    let Some(item) = item else {
        return Ok(base(
            "product_not_in_tally",
            "This product is not linked to a Tally stock item yet, so there are no Tally bills for it.",
        ));
    };
    let Some(ledger) = ledger else {
        return Ok(base(
            "party_not_in_tally",
            "This party is not linked to a Tally ledger yet, so there are no Tally bills for it.",
        ));
    };
    let rows: Vec<Value> = c
        .prepare(&format!(
            "WITH stypes AS ({SALES_TYPES})
             SELECT v.guid, v.vdate, v.voucher_type, v.number, ABS(vi.qty), vi.unit, vi.rate_paise, vi.discount_bp, ABS(vi.amount_paise)
             FROM tally_voucher_item vi JOIN tally_voucher v ON v.workspace_id = vi.workspace_id AND v.guid = vi.voucher_guid
             WHERE vi.workspace_id = ?1 AND vi.item = ?2 AND v.party = ?3 AND v.voucher_type IN (SELECT name FROM stypes)
               AND v.is_cancelled = 0 AND v.is_optional = 0 AND v.deleted_in_tally = 0
             ORDER BY v.vdate DESC, v.master_id DESC, vi.line_no LIMIT 200"
        ))?
        .query_map(params![ws, item, ledger], |r| {
            let qty: i64 = r.get(4)?;
            let amount: i64 = r.get(8)?;
            let rate: Option<i64> = r.get(6)?;
            // A line without a rate (amount only) still has a price per unit: amount / quantity.
            let rate = rate.filter(|r| *r != 0).map(i64::abs).or_else(|| (qty > 0).then(|| div_round(amount as i128 * 1000, qty as i128)));
            Ok(json!({
                "voucher_guid": r.get::<_, String>(0)?, "date": r.get::<_, String>(1)?, "voucher_type": r.get::<_, String>(2)?,
                "number": r.get::<_, Option<String>>(3)?, "qty": qty, "unit": r.get::<_, Option<String>>(5)?,
                "rate_paise": rate, "discount_bp": r.get::<_, Option<i64>>(7)?, "amount_paise": amount,
            }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        let msg = if matches!(fresh.state, "live" | "cached") {
            "This product has never been billed to this party in Tally."
        } else {
            "No bill found for this product to this party. The Tally copy is not up to date, so a recent bill may be missing."
        };
        return Ok(base("never_sold", msg));
    }
    let rates: Vec<i64> = rows
        .iter()
        .filter_map(|r| r["rate_paise"].as_i64())
        .collect();
    let mut v = base("ok", "");
    v["message"] = Value::Null;
    v["last"] = rows[0].clone();
    v["recent"] = json!(rows.iter().take(3).collect::<Vec<_>>());
    v["range"] = json!({
        "low_paise": rates.iter().min(), "high_paise": rates.iter().max(),
        "bills": rows.len(), "since": rows.last().map(|r| r["date"].clone()),
    });
    if !(matches!(fresh.state, "live" | "cached")) {
        v["stale_note"] =
            json!("The Tally copy is not up to date, so a more recent bill may be missing.");
    }
    Ok(v)
}

#[derive(Deserialize)]
pub struct PriceCheckQuery {
    party_id: Option<String>,
    product_id: String,
}

/// One screen for a salesperson: the party's price, stock and the previous billed price.
pub async fn price_check(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<PriceCheckQuery>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let sees = Sees::of(&ctx);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let product = products::load_product(c, &ws, &q.product_id, sees)?;
                let party = match &q.party_id {
                    Some(pid) => {
                        party_in_scope(c, &ctx, pid)?;
                        Some(c.query_row("SELECT id, name FROM party WHERE id = ?1", [pid], |r| {
                            Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)? }))
                        })?)
                    }
                    None => None,
                };
                let today = books::india_today(now_ms());
                let mut out = json!({ "product": product, "party": party, "today": today, "sees_prices": sees.prices });
                if sees.prices {
                    let gst = product["gst_rate_bp"].as_i64();
                    let r = resolve(c, &ws, q.party_id.as_deref(), &q.product_id, &today)?;
                    out["price"] = r.map(|r| r.json(gst)).unwrap_or(Value::Null);
                    out["previous"] = match &q.party_id {
                        Some(pid) => previous_price(c, &ws, pid, &q.product_id)?,
                        None => Value::Null,
                    };
                    let mut lists = Vec::new();
                    for (lid, name, mode) in c
                        .prepare("SELECT id, name, gst_mode FROM price_list WHERE workspace_id = ?1 AND archived_at IS NULL ORDER BY is_default DESC, name COLLATE NOCASE")?
                        .query_map([&ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?
                    {
                        let (now, _) = in_force(c, "list_id", &lid, &q.product_id, &today)?;
                        lists.push(json!({ "id": lid, "name": name, "gst_mode": mode, "current": now.map(|e| e.json(gst)) }));
                    }
                    out["lists"] = json!(lists);
                }
                Ok::<_, ApiError>(out)
            })?))
        })
        .await
}

/// What a party buys: each product billed to it in Tally, the last price and date, quantity this
/// financial year, and whether the party seems to have stopped buying it.
pub async fn party_products(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, party)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let sees = Sees::of(&ctx);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                party_in_scope(c, &ctx, &party)?;
                let ledger: Option<String> = c.query_row(
                    "SELECT l.name FROM party p LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid WHERE p.id = ?1",
                    [&party],
                    |r| r.get(0),
                )?;
                let link = load_link(c, &ws)?;
                let fresh = freshness(link.as_ref(), now_ms());
                let today = books::india_today(now_ms());
                let fy_start = financial_year_start(&today);
                let Some(ledger) = ledger else {
                    return Ok::<_, ApiError>(json!({ "linked": false, "products": [], "freshness": fresh, "fy_start": fy_start, "today": today, "sees_prices": sees.prices }));
                };
                type Row = (String, String, String, i64, i64, i64, Option<String>, Option<String>, Option<String>, Option<String>);
                let rows: Vec<Row> = c
                    .prepare(&format!(
                        "WITH stypes AS ({SALES_TYPES}),
                         lines AS (
                           SELECT vi.item, v.vdate, v.guid, ABS(vi.qty) AS qty, vi.unit, vi.rate_paise, ABS(vi.amount_paise) AS amount, v.master_id, vi.line_no
                           FROM tally_voucher_item vi JOIN tally_voucher v ON v.workspace_id = vi.workspace_id AND v.guid = vi.voucher_guid
                           WHERE vi.workspace_id = ?1 AND v.party = ?2 AND v.voucher_type IN (SELECT name FROM stypes)
                             AND v.is_cancelled = 0 AND v.is_optional = 0 AND v.deleted_in_tally = 0)
                         SELECT l.item, MIN(l.vdate), MAX(l.vdate), COUNT(DISTINCT l.guid),
                                SUM(CASE WHEN l.vdate >= ?3 THEN l.qty ELSE 0 END), SUM(CASE WHEN l.vdate >= ?3 THEN l.amount ELSE 0 END),
                                (SELECT x.unit FROM lines x WHERE x.item = l.item ORDER BY x.vdate DESC, x.master_id DESC LIMIT 1),
                                (SELECT CAST(COALESCE(NULLIF(ABS(x.rate_paise), 0), CASE WHEN x.qty > 0 THEN (x.amount * 1000 + x.qty / 2) / x.qty END) AS TEXT)
                                   FROM lines x WHERE x.item = l.item ORDER BY x.vdate DESC, x.master_id DESC, x.line_no LIMIT 1),
                                p.id, p.name
                         FROM lines l
                         LEFT JOIN tally_stock_item i ON i.workspace_id = ?1 AND i.name = l.item AND i.deleted_in_tally = 0
                         LEFT JOIN product p ON p.workspace_id = ?1 AND p.tally_item_guid = i.guid
                         GROUP BY l.item ORDER BY MAX(l.vdate) DESC, l.item COLLATE NOCASE LIMIT 500"
                    ))?
                    .query_map(params![ws, ledger, fy_start], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let out: Vec<Value> = rows
                    .into_iter()
                    .map(|(item, first, last, bills, qty_fy, amount_fy, unit, last_rate, pid, pname)| {
                        let since_last = books::days_between(&last, &today).unwrap_or(0);
                        let span = books::days_between(&first, &last).unwrap_or(0);
                        let avg_gap = if bills > 1 { span / (bills - 1) } else { 0 };
                        // Overdue by half again their usual gap, and at least two months.
                        let stopped = bills >= 2 && since_last > STOPPED_AFTER_DAYS.max(avg_gap * 3 / 2);
                        let mut v = json!({
                            "item": item, "product_id": pid, "product": pname, "unit": unit,
                            "first_date": first, "last_date": last, "bills": bills, "days_since_last": since_last,
                            "usual_gap_days": if bills > 1 { Some(avg_gap) } else { None }, "stopped": stopped, "qty_this_year": qty_fy,
                        });
                        if sees.prices {
                            v["last_rate_paise"] = json!(last_rate.and_then(|r| r.parse::<i64>().ok()));
                            v["amount_this_year_paise"] = json!(amount_fy);
                        }
                        v
                    })
                    .collect();
                Ok(json!({ "linked": true, "products": out, "freshness": fresh, "fy_start": fy_start, "today": today, "sees_prices": sees.prices, "gst_mode": "before" }))
            })?))
        })
        .await
}

/// 1 April of the financial year that `today` falls in.
pub fn financial_year_start(today: &str) -> String {
    let y: i32 = today.get(0..4).and_then(|s| s.parse().ok()).unwrap_or(2026);
    let m: u32 = today.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(4);
    format!("{}-04-01", if m >= 4 { y } else { y - 1 })
}

// ---------- bringing in Tally's prices, once ----------

#[derive(Deserialize)]
pub struct FromTally {
    /// Must be true: the press of "Bring in prices from Tally".
    confirm: bool,
}

/// Make a list for Tally's standard selling price and one for each price level, and fill them
/// with Tally's prices in force today (the first quantity slab). Prices above MRP are left out
/// and reported. Running it again only adds prices that differ from what the lists hold now.
pub async fn bring_in_from_tally(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<FromTally>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    if !b.confirm {
        return Err(ApiError::BadRequest("press Bring in to confirm".into()));
    }
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.write(|tx| {
                let today = books::india_today(now_ms());
                // For each item and level: the price in force today, first slab.
                let rows: Vec<(String, String, i64)> = tx
                    .prepare(
                        "SELECT p.id, t.level, t.rate_paise FROM tally_item_price t
                         JOIN product p ON p.workspace_id = t.workspace_id AND p.tally_item_guid = t.item_guid
                         WHERE t.workspace_id = ?1 AND t.starts_on <= ?2
                           AND t.starts_on = (SELECT MAX(x.starts_on) FROM tally_item_price x WHERE x.workspace_id = t.workspace_id
                                              AND x.item_guid = t.item_guid AND x.level = t.level AND x.starts_on <= ?2)
                           AND t.from_qty = (SELECT MIN(x.from_qty) FROM tally_item_price x WHERE x.workspace_id = t.workspace_id
                                              AND x.item_guid = t.item_guid AND x.level = t.level AND x.starts_on = t.starts_on)
                         ORDER BY t.level, p.name",
                    )?
                    .query_map(params![ws, today], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                if rows.is_empty() {
                    return Err(ApiError::Conflict(
                        "Tally has no selling prices to bring in. Set prices in Tally first, or make a list here.".into(),
                    ));
                }
                let mut by_level: HashMap<String, Vec<PriceItem>> = HashMap::new();
                for (pid, level, rate) in rows {
                    by_level.entry(level).or_default().push(PriceItem { product_id: pid, price_paise: Some(rate) });
                }
                let mut levels: Vec<_> = by_level.into_iter().collect();
                levels.sort_by(|a, b| (!a.0.is_empty(), &a.0).cmp(&(!b.0.is_empty(), &b.0)));
                let mut report = Vec::new();
                for (level, items) in levels {
                    let name = tally_list_name(&level);
                    let existing: Option<(String, String)> = tx
                        .query_row("SELECT id, gst_mode FROM price_list WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE", params![ws, name], |r| {
                            Ok((r.get(0)?, r.get(1)?))
                        })
                        .optional()?;
                    let (lid, mode, made) = match existing {
                        Some((id, mode)) => (id, mode, false),
                        None => (insert_list(tx, &ws, &name, "before", level.is_empty(), Some("Brought in from Tally"), &me)?, "before".to_string(), true),
                    };
                    // Tally's prices are before GST; a list kept with GST gets them converted.
                    let items: Vec<PriceItem> = items
                        .into_iter()
                        .map(|mut it| {
                            if mode == "with" {
                                let gst = tax_of(tx, &ws, &it.product_id).ok().and_then(|t| t.gst_bp);
                                it.price_paise = it.price_paise.map(|p| both_sides(p, "before", gst).1.unwrap_or(p));
                            }
                            it
                        })
                        .collect();
                    // Prices above MRP are left out, not refused: the rest still come in.
                    let mut p = plan(tx, &ws, "list_id", &lid, &mode, &items, &today)?;
                    let skipped = std::mem::take(&mut p.problems);
                    save_plan(tx, &ctx, "list_id", &lid, &mode, &p, &today, Some("Brought in from Tally"), "tally")?;
                    report.push(json!({
                        "list": { "id": lid, "name": name, "made": made }, "added": p.adds.len(), "unchanged": p.unchanged, "left_out": skipped,
                    }));
                }
                tx.execute("UPDATE workspace SET prices_from_tally_at = ?2, prices_from_tally_by = ?3 WHERE id = ?1", params![ws, now_ms(), me])?;
                ctx.audit(tx, "prices.from_tally", "workspace", Some(&ws), json!({ "lists": report }))?;
                Ok::<_, ApiError>(json!({ "lists": report }))
            })?))
        })
        .await
}

// ---------- Excel ----------

const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// The list as an Excel file: one row per product with today's price, and an empty "New price"
/// column to fill in and bring back.
pub async fn export_list(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
) -> ApiResult<impl IntoResponse> {
    ctx.require("prices", "view")?;
    ctx.require("prices", "export")?;
    let ws = ctx.workspace_id.clone();
    let (name, bytes) = state
        .db(move |s| {
            s.store.write(|tx| {
                let list = load_list(tx, &ws, &id)?;
                let today = books::india_today(now_ms());
                let rows = list_rows(tx, &ws, &id, &today, None, None)?;
                let name = list["name"].as_str().unwrap_or("Prices").to_string();
                let bytes = build_xlsx(
                    &name,
                    list["gst_mode"].as_str() == Some("with"),
                    &today,
                    &rows,
                )
                .map_err(|e| ApiError::Internal(format!("excel: {e}")))?;
                ctx.audit(
                    tx,
                    "prices.exported",
                    "price_list",
                    Some(&id),
                    json!({ "rows": rows.len() }),
                )?;
                Ok::<_, ApiError>((name, bytes))
            })
        })
        .await?;
    let file: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Ok((
        [
            (header::CONTENT_TYPE, XLSX.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"vahikosha-prices-{file}.xlsx\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes,
    ))
}

/// Column headings. "Vahikosha ID" is how a row finds its product when the file comes back.
const HEAD: [&str; 9] = [
    "Vahikosha ID",
    "Product",
    "Unit",
    "HSN",
    "GST %",
    "MRP",
    "Price now",
    "Price since",
    "New price",
];

fn build_xlsx(
    list: &str,
    with_gst: bool,
    today: &str,
    rows: &[Value],
) -> Result<Vec<u8>, rust_xlsxwriter::XlsxError> {
    use rust_xlsxwriter::{Format, FormatBorder, Workbook};
    let mut wb = Workbook::new();
    let bold = Format::new()
        .set_bold()
        .set_background_color("FFF5DF")
        .set_border_bottom(FormatBorder::Thin);
    let money = Format::new().set_num_format("#,##0.00");
    let input = Format::new()
        .set_num_format("#,##0.00")
        .set_background_color("FFFDE7")
        .set_unlocked();
    let muted = Format::new().set_font_color("6B7280");
    let sh = wb.add_worksheet();
    let title: String = list
        .chars()
        .filter(|c| !"[]:*?/\\".contains(*c))
        .take(31)
        .collect();
    sh.set_name(if title.trim().is_empty() {
        "Prices".to_string()
    } else {
        title
    })?;
    sh.write_string_with_format(
        0,
        0,
        format!(
            "Price list: {list} ({}). Made {today}. Fill in \"New price\" only for the prices you want to change; leave the rest empty. Write REMOVE to take a product off the list.",
            if with_gst { "prices include GST" } else { "prices before GST" }
        ),
        &muted,
    )?;
    for (i, h) in HEAD.iter().enumerate() {
        sh.write_string_with_format(2, i as u16, *h, &bold)?;
    }
    for (n, r) in rows.iter().enumerate() {
        let row = (n + 3) as u32;
        sh.write_string(row, 0, r["product_id"].as_str().unwrap_or(""))?;
        sh.write_string(row, 1, r["name"].as_str().unwrap_or(""))?;
        sh.write_string(row, 2, r["unit"].as_str().unwrap_or(""))?;
        sh.write_string(row, 3, r["hsn"].as_str().unwrap_or(""))?;
        if let Some(g) = r["gst_rate_bp"].as_i64() {
            sh.write_number(row, 4, g as f64 / 100.0)?;
        }
        if let Some(m) = r["mrp_paise"].as_i64() {
            sh.write_number_with_format(row, 5, m as f64 / 100.0, &money)?;
        }
        if let Some(p) = r["current"]["price_paise"].as_i64() {
            sh.write_number_with_format(row, 6, p as f64 / 100.0, &money)?;
            sh.write_string(row, 7, r["current"]["starts_on"].as_str().unwrap_or(""))?;
        }
        sh.write_blank(row, 8, &input)?;
    }
    for (col, w) in [
        (0u16, 12.0),
        (1, 40.0),
        (2, 8.0),
        (3, 10.0),
        (4, 7.0),
        (5, 12.0),
        (6, 12.0),
        (7, 12.0),
        (8, 12.0),
    ] {
        sh.set_column_width(col, w)?;
    }
    sh.set_freeze_panes(3, 2)?;
    wb.save_to_buffer()
}

#[derive(Deserialize)]
pub struct ImportBody {
    /// The .xlsx file, base64.
    data: String,
    starts_on: Option<String>,
    reason: Option<String>,
    #[serde(default)]
    check_only: bool,
}

/// What one row of a returned Excel file asks for.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Price(i64),
    Remove,
}

/// Read an Excel file made by `export_list` (or one with the same headings): rows with a "New
/// price" become changes. Rows find their product by "Vahikosha ID", else by exact name.
pub fn read_xlsx(bytes: &[u8]) -> Result<Vec<(Option<String>, String, Ask)>, String> {
    use calamine::{Data, Reader, Xlsx};
    let mut wb: Xlsx<_> = Xlsx::new(Cursor::new(bytes))
        .map_err(|_| "this is not an Excel (.xlsx) file".to_string())?;
    let range = wb
        .worksheet_range_at(0)
        .ok_or("the file has no sheets")?
        .map_err(|e| format!("the sheet could not be read: {e}"))?;
    let cell = |d: &Data| -> String {
        match d {
            Data::String(s) => s.trim().to_string(),
            Data::Float(f) => format!("{f}"),
            Data::Int(i) => i.to_string(),
            _ => String::new(),
        }
    };
    let rows: Vec<&[Data]> = range.rows().collect();
    let head_at = rows
        .iter()
        .position(|r| r.iter().any(|c| cell(c).eq_ignore_ascii_case("New price")))
        .ok_or("no \"New price\" column found. Start from a file exported from Vahikosha.")?;
    let col = |name: &str| {
        rows[head_at]
            .iter()
            .position(|c| cell(c).eq_ignore_ascii_case(name))
    };
    let (id_col, name_col, new_col) = (
        col("Vahikosha ID"),
        col("Product"),
        col("New price").unwrap_or(8),
    );
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate().skip(head_at + 1) {
        let new = r.get(new_col).map(&cell).unwrap_or_default();
        if new.is_empty() {
            continue;
        }
        let id = id_col
            .and_then(|c| r.get(c))
            .map(&cell)
            .filter(|s| !s.is_empty());
        let name = name_col
            .and_then(|c| r.get(c))
            .map(&cell)
            .unwrap_or_default();
        let ask = if new.eq_ignore_ascii_case("remove") {
            Ask::Remove
        } else {
            let paise = match r.get(new_col) {
                Some(Data::Float(f)) if f.is_finite() && *f > 0.0 => {
                    Some((f * 100.0).round() as i64)
                }
                Some(Data::Int(n)) if *n > 0 => Some(n * 100),
                _ => vk_tally::value::amount(&new.replace(['₹', ','], "")).filter(|p| *p > 0),
            };
            match paise {
                Some(p) => Ask::Price(p),
                None => return Err(format!("row {}: \"{new}\" is not a price", i + 1)),
            }
        };
        out.push((id, name, ask));
    }
    Ok(out)
}

pub async fn import_list(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<ImportBody>,
) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b.data.trim())
        .map_err(|_| ApiError::BadRequest("the file did not arrive whole; try again".into()))?;
    let asks = read_xlsx(&bytes).map_err(ApiError::BadRequest)?;
    if asks.is_empty() {
        return Err(ApiError::BadRequest(
            "no row has a New price filled in".into(),
        ));
    }
    if asks.len() > MAX_IMPORT_ROWS {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_IMPORT_ROWS} rows at a time"
        )));
    }
    let reason = clean(&b.reason, 300, "reason")?.or_else(|| Some("Excel file".into()));
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.write(|tx| {
                let list = load_list(tx, &ws, &id)?;
                if list["archived"].as_bool() == Some(true) {
                    return Err(ApiError::Conflict("this list is archived; bring it back before changing prices".into()));
                }
                let today = books::india_today(now_ms());
                let starts_on = check_starts_on(&b.starts_on, &today)?;
                let mode = list["gst_mode"].as_str().unwrap_or("before").to_string();
                let mut items = Vec::new();
                let mut problems = Vec::new();
                for (pid, name, ask) in asks {
                    let found: Option<String> = match &pid {
                        Some(p) => tx
                            .query_row("SELECT id FROM product WHERE workspace_id = ?1 AND id = ?2", params![ws, p], |r| r.get(0))
                            .optional()?,
                        None => tx
                            .query_row("SELECT id FROM product WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE", params![ws, name], |r| r.get(0))
                            .optional()?,
                    };
                    match found {
                        Some(product_id) => items.push(PriceItem {
                            product_id,
                            price_paise: match ask {
                                Ask::Price(p) => Some(p),
                                Ask::Remove => None,
                            },
                        }),
                        None => problems.push(format!("\"{name}\" is not a product in this business")),
                    }
                }
                let mut p = plan(tx, &ws, "list_id", &id, &mode, &items, &starts_on)?;
                p.problems.splice(0..0, problems);
                if !b.check_only {
                    if !p.problems.is_empty() {
                        return Err(problems_error(&p.problems));
                    }
                    save_plan(tx, &ctx, "list_id", &id, &mode, &p, &starts_on, reason.as_deref(), "excel")?;
                }
                Ok::<_, ApiError>(json!({
                    "saved": !b.check_only, "starts_on": starts_on, "changes": p.changes, "unchanged": p.unchanged, "problems": p.problems,
                }))
            })?))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_and_before_gst_round_to_the_paisa() {
        assert_eq!(
            both_sides(10_000, "before", Some(1800)),
            (Some(10_000), Some(11_800))
        );
        assert_eq!(
            both_sides(11_800, "with", Some(1800)),
            (Some(10_000), Some(11_800))
        );
        assert_eq!(both_sides(999, "with", Some(1200)), (Some(892), Some(999)));
        assert_eq!(both_sides(500, "before", None), (Some(500), None));
    }

    #[test]
    fn indian_grouping() {
        assert_eq!(inr(12_345_650), "₹1,23,456.50");
        assert_eq!(inr(99_900), "₹999.00");
        assert_eq!(inr(1_000_000_000), "₹1,00,00,000.00");
        assert_eq!(inr(-5), "-₹0.05");
    }

    #[test]
    fn mrp_includes_gst() {
        let t = Tax {
            name: "Fan".into(),
            unit: None,
            gst_bp: Some(1800),
            mrp: Some(118_000),
        };
        assert!(mrp_problem(100_000, "before", &t).is_none());
        assert!(
            mrp_problem(100_100, "before", &t)
                .unwrap()
                .contains("above the MRP")
        );
        assert!(mrp_problem(118_000, "with", &t).is_none());
        assert!(mrp_problem(118_001, "with", &t).is_some());
    }

    #[test]
    fn financial_year() {
        assert_eq!(financial_year_start("2026-12-02"), "2026-04-01");
        assert_eq!(financial_year_start("2027-03-31"), "2026-04-01");
        assert_eq!(financial_year_start("2027-04-01"), "2027-04-01");
    }

    #[test]
    fn excel_round_trip() {
        let rows = vec![
            json!({ "product_id": "p1", "name": "Fan", "unit": "Nos", "gst_rate_bp": 1800, "mrp_paise": 300_000, "current": { "price_paise": 250_000, "starts_on": "2026-04-01" } }),
            json!({ "product_id": "p2", "name": "Bulb", "unit": "Nos", "current": null }),
        ];
        let bytes = build_xlsx("Retail", false, "2026-12-02", &rows).unwrap();
        // Nothing filled in: nothing to change.
        assert!(read_xlsx(&bytes).unwrap().is_empty());
        // A file with prices filled in, as a person would send it back.
        let mut wb = rust_xlsxwriter::Workbook::new();
        let sh = wb.add_worksheet();
        for (i, h) in HEAD.iter().enumerate() {
            sh.write_string(2, i as u16, *h).unwrap();
        }
        sh.write_string(3, 0, "p1").unwrap();
        sh.write_string(3, 1, "Fan").unwrap();
        sh.write_number(3, 8, 2600.5).unwrap();
        sh.write_string(4, 1, "Bulb").unwrap();
        sh.write_string(4, 8, "Remove").unwrap();
        sh.write_string(5, 1, "Switch").unwrap();
        sh.write_string(5, 8, "₹1,250").unwrap();
        let back = read_xlsx(&wb.save_to_buffer().unwrap()).unwrap();
        assert_eq!(
            back[0],
            (Some("p1".into()), "Fan".into(), Ask::Price(260_050))
        );
        assert_eq!(back[1], (None, "Bulb".into(), Ask::Remove));
        assert_eq!(back[2], (None, "Switch".into(), Ask::Price(125_000)));
        assert!(read_xlsx(b"not a spreadsheet").is_err());
    }
}
