//! The catalogue outside the office: kept on the phone for offline use, shared as a link that can
//! be switched off, and printed as a PDF (Tarun's answer 6, 2 Dec 2026).
//!
//! A shared catalogue is a chosen set of products. Prices are shown from one list, for one party,
//! or not at all, worked out on the day it is opened. Stock is shown only as "in stock", "low" or
//! "out", never as quantities, and never cost. Whoever has the link can open it until it is
//! switched off or its end date passes.
//!
//! Permissions: inventory.view for the phone copy; inventory.export to share. Showing a list's
//! prices needs prices.export; showing a party's prices needs prices.view and the party within
//! the person's scope.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use base64::Engine;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use super::prices::{self, both_sides, inr};
use super::products::stock_state;
use crate::error::{ApiError, ApiResult};
use crate::pdf::{A4, Pdf, hex};
use crate::state::AppState;
use crate::tally::{freshness, load_link};
use crate::ws::WsCtx;

/// Most products in one shared catalogue.
pub const MAX_SHARE_PRODUCTS: usize = 500;

/// One product as a catalogue shows it.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub unit: Option<String>,
    pub gst_bp: Option<i64>,
    pub brand: Option<String>,
    pub pack_size: Option<String>,
    pub mrp: Option<i64>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub qty: Option<i64>,
    pub min: Option<i64>,
    pub image: Option<String>,
    pub other_names: Option<String>,
    pub barcode: Option<String>,
    pub group: Option<String>,
}

const ITEM_SQL: &str = "SELECT p.id, p.name, COALESCE(i.unit, p.unit), COALESCE(i.gst_rate_bp, p.gst_rate_bp), p.brand, p.pack_size,
        p.mrp_paise, p.description, c.name, i.closing_qty, p.min_stock_qty,
        (SELECT x.id FROM product_image x WHERE x.product_id = p.id AND x.removed_at IS NULL ORDER BY x.sort, x.created_at LIMIT 1),
        p.other_names, p.barcode, i.parent
    FROM product p
    LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
    LEFT JOIN product_category c ON c.id = p.category_id";

fn item(r: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        name: r.get(1)?,
        unit: r.get(2)?,
        gst_bp: r.get(3)?,
        brand: r.get(4)?,
        pack_size: r.get(5)?,
        mrp: r.get(6)?,
        description: r.get(7)?,
        category: r.get(8)?,
        qty: r.get(9)?,
        min: r.get(10)?,
        image: r.get(11)?,
        other_names: r.get(12)?,
        barcode: r.get(13)?,
        group: r.get(14)?,
    })
}

// ---------- the phone's offline copy ----------

/// Everything the phone keeps to browse the catalogue with no signal: products with their stock
/// state, every list's prices, and for each party the person may see, the list it buys on and
/// its own prices. Photos are fetched separately (small copies only).
pub async fn offline_pack(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let sees_prices = ctx.perms.allows("prices", "view");
    let party_scope = ctx
        .require("parties", "view")
        .ok()
        .map(|sc| PartyScope::new(&ctx, sc));
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let today = books::india_today(now_ms());
                let items: Vec<Item> = c
                    .prepare(&format!("{ITEM_SQL} WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL ORDER BY p.name COLLATE NOCASE"))?
                    .query_map([&ws], item)?
                    .collect::<rusqlite::Result<_>>()?;
                let products: Vec<Value> = items
                    .iter()
                    .map(|i| {
                        json!({
                            "id": i.id, "name": i.name, "unit": i.unit, "gst_rate_bp": i.gst_bp, "brand": i.brand, "pack_size": i.pack_size,
                            "mrp_paise": i.mrp, "description": i.description, "category": i.category, "group": i.group,
                            "qty": i.qty, "stock": stock_state(i.qty, i.min), "image_id": i.image, "barcode": i.barcode,
                            "other_names": i.other_names.as_deref().map(|s| s.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>()).unwrap_or_default(),
                        })
                    })
                    .collect();
                let mut out = json!({ "made_at": now_ms(), "today": today, "products": products, "sees_prices": sees_prices });
                if sees_prices {
                    let mut lists = Vec::new();
                    let rows: Vec<(String, String, String, bool)> = c
                        .prepare("SELECT id, name, gst_mode, is_default FROM price_list WHERE workspace_id = ?1 AND archived_at IS NULL ORDER BY is_default DESC, name COLLATE NOCASE")?
                        .query_map([&ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    for (id, name, mode, def) in rows {
                        lists.push(json!({ "id": id, "name": name, "gst_mode": mode, "is_default": def, "prices": prices_in_force(c, "list_id", &id, &today)? }));
                    }
                    out["lists"] = json!(lists);
                    let mut parties = Vec::new();
                    if let Some(sc) = &party_scope {
                        let rows: Vec<(String, String)> = c
                            .prepare(&format!("SELECT p.id, p.name FROM party p WHERE p.workspace_id = ?1 AND p.archived_at IS NULL AND {} ORDER BY p.name COLLATE NOCASE LIMIT 5000", sc.sql()))?
                            .query_map([&ws], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<rusqlite::Result<_>>()?;
                        for (id, name) in rows {
                            let lists: Vec<String> = prices::lists_for_party(c, &ws, Some(&id))?.into_iter().map(|(_, l, _)| l).collect();
                            let own = prices_in_force(c, "party_id", &id, &today)?;
                            parties.push(json!({ "id": id, "name": name, "lists": lists, "own_prices": own }));
                        }
                    }
                    out["parties"] = json!(parties);
                }
                let link = load_link(c, &ws)?;
                out["freshness"] = serde_json::to_value(freshness(link.as_ref(), now_ms()))?;
                Ok::<_, ApiError>(out)
            })?))
        })
        .await
}

/// product id -> { price_paise, gst_mode } in force today, for a list or a party.
fn prices_in_force(c: &Connection, on: &str, owner: &str, today: &str) -> rusqlite::Result<Value> {
    let mut map = serde_json::Map::new();
    let mut st = c.prepare(&format!(
        "SELECT e.product_id, e.price_paise, e.gst_mode FROM price_entry e
         WHERE e.{on} = ?1 AND e.starts_on <= ?2
           AND e.rowid = (SELECT x.rowid FROM price_entry x WHERE x.{on} = e.{on} AND x.product_id = e.product_id AND x.starts_on <= ?2
                          ORDER BY x.starts_on DESC, x.created_at DESC, x.rowid DESC LIMIT 1)"
    ))?;
    let rows = st.query_map(params![owner, today], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<i64>>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (pid, price, mode) = row?;
        if let Some(p) = price {
            map.insert(pid, json!({ "price_paise": p, "gst_mode": mode }));
        }
    }
    Ok(Value::Object(map))
}

// ---------- shared catalogues ----------

#[derive(Deserialize, Default)]
pub struct ShareInput {
    title: Option<String>,
    note: Option<String>,
    product_ids: Option<Vec<String>>,
    /// "none", "list" or "party".
    price_mode: Option<String>,
    list_id: Option<String>,
    party_id: Option<String>,
    show_stock: Option<bool>,
    link_on: Option<bool>,
    /// YYYY-MM-DD; the link stops working after this day. Empty string clears it.
    expires_on: Option<String>,
}

fn new_token() -> String {
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// Can this person show these prices to people outside the business?
fn check_price_choice(
    c: &Connection,
    ctx: &WsCtx,
    mode: &str,
    list: &Option<String>,
    party: &Option<String>,
) -> ApiResult<()> {
    match mode {
        "none" => Ok(()),
        "list" => {
            ctx.require("prices", "export")?;
            let id = list
                .as_deref()
                .ok_or_else(|| ApiError::BadRequest("pick the price list to show".into()))?;
            let ok: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM price_list WHERE workspace_id = ?1 AND id = ?2 AND archived_at IS NULL)",
                params![ctx.workspace_id, id],
                |r| r.get(0),
            )?;
            if ok {
                Ok(())
            } else {
                Err(ApiError::BadRequest(
                    "that price list is not available".into(),
                ))
            }
        }
        "party" => {
            ctx.require("prices", "view")?;
            let id = party.as_deref().ok_or_else(|| {
                ApiError::BadRequest("pick the party whose prices to show".into())
            })?;
            let sc = PartyScope::new(ctx, ctx.require("parties", "view")?);
            if sc.allows_party(c, &ctx.workspace_id, id)? {
                Ok(())
            } else {
                Err(ApiError::BadRequest(
                    "that party is not one you can see".into(),
                ))
            }
        }
        _ => Err(ApiError::BadRequest(
            "show prices from a list, for a party, or not at all".into(),
        )),
    }
}

fn check_products(c: &Connection, ws: &str, ids: &[String]) -> ApiResult<Vec<String>> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        let ok: bool = c.query_row(
            "SELECT EXISTS (SELECT 1 FROM product WHERE workspace_id = ?1 AND id = ?2)",
            params![ws, id],
            |r| r.get(0),
        )?;
        if !ok {
            return Err(ApiError::BadRequest(
                "a chosen product is not in this business".into(),
            ));
        }
        out.push(id.clone());
    }
    if out.is_empty() || out.len() > MAX_SHARE_PRODUCTS {
        return Err(ApiError::BadRequest(format!(
            "choose between 1 and {MAX_SHARE_PRODUCTS} products"
        )));
    }
    Ok(out)
}

fn check_expiry(s: &Option<String>) -> ApiResult<Option<Option<String>>> {
    match s.as_deref().map(str::trim) {
        None => Ok(None),
        Some("") => Ok(Some(None)),
        Some(d) if books::valid_date(d) => Ok(Some(Some(d.to_string()))),
        Some(_) => Err(ApiError::BadRequest(
            "the end date is not a real date".into(),
        )),
    }
}

fn share_json(c: &Connection, r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let id: String = r.get(0)?;
    let products: i64 = c.query_row(
        "SELECT COUNT(*) FROM catalogue_share_product WHERE share_id = ?1",
        [&id],
        |r| r.get(0),
    )?;
    let ids: Vec<String> = c
        .prepare(
            "SELECT product_id FROM catalogue_share_product WHERE share_id = ?1 ORDER BY sort",
        )?
        .query_map([&id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(json!({
        "id": id, "title": r.get::<_, String>(1)?, "note": r.get::<_, Option<String>>(2)?, "token": r.get::<_, String>(3)?,
        "price_mode": r.get::<_, String>(4)?,
        "list": r.get::<_, Option<String>>(5)?.map(|l| json!({ "id": l, "name": r.get::<_, Option<String>>(14).ok().flatten() })),
        "party": r.get::<_, Option<String>>(6)?.map(|p| json!({ "id": p, "name": r.get::<_, Option<String>>(15).ok().flatten() })),
        "show_stock": r.get::<_, bool>(7)?, "link_on": r.get::<_, bool>(8)?, "expires_on": r.get::<_, Option<String>>(9)?,
        "views": r.get::<_, i64>(10)?, "last_viewed_at": r.get::<_, Option<i64>>(11)?, "created_at": r.get::<_, i64>(12)?,
        "created_by": r.get::<_, Option<String>>(13)?, "products": products, "product_ids": ids,
    }))
}

const SHARE_SQL: &str = "SELECT s.id, s.title, s.note, s.token, s.price_mode, s.list_id, s.party_id, s.show_stock, s.link_on, s.expires_on,
        s.views, s.last_viewed_at, s.created_at, u.display_name, l.name, p.name
    FROM catalogue_share s LEFT JOIN app_user u ON u.id = s.created_by
    LEFT JOIN price_list l ON l.id = s.list_id LEFT JOIN party p ON p.id = s.party_id";

/// Those who can change prices see every shared catalogue; others see the ones they made.
fn sees_all_shares(ctx: &WsCtx) -> bool {
    ctx.perms.allows("prices", "edit")
}

fn load_share(c: &Connection, ctx: &WsCtx, id: &str) -> ApiResult<(Value, String)> {
    let row = c
        .query_row(
            &format!("{SHARE_SQL} WHERE s.workspace_id = ?1 AND s.id = ?2"),
            params![ctx.workspace_id, id],
            |r| Ok((share_json(c, r)?, r.get::<_, String>(0)?)),
        )
        .optional()?;
    let (v, _) = row.ok_or(ApiError::NotFound)?;
    let owner: String = c.query_row(
        "SELECT created_by FROM catalogue_share WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    if owner != ctx.auth.user_id && !sees_all_shares(ctx) {
        return Err(ApiError::NotFound);
    }
    Ok((v, owner))
}

pub async fn list_shares(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "export")?;
    let ws = ctx.workspace_id.clone();
    let all = sees_all_shares(&ctx);
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let rows: Vec<Value> = c
                    .prepare(&format!("{SHARE_SQL} WHERE s.workspace_id = ?1 AND (?2 OR s.created_by = ?3) ORDER BY s.created_at DESC LIMIT 200"))?
                    .query_map(params![ws, all, me], |r| share_json(c, r))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok::<_, ApiError>(json!({ "shares": rows, "today": books::india_today(now_ms()) }))
            })?))
        })
        .await
}

pub async fn create_share(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<ShareInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "export")?;
    let title = b
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Our products")
        .to_string();
    if title.chars().count() > 100 {
        return Err(ApiError::BadRequest(
            "keep the title under 100 characters".into(),
        ));
    }
    let note = b
        .note
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    if note.as_ref().is_some_and(|n| n.chars().count() > 500) {
        return Err(ApiError::BadRequest(
            "keep the note under 500 characters".into(),
        ));
    }
    let mode = b.price_mode.clone().unwrap_or_else(|| "none".into());
    let expires = check_expiry(&b.expires_on)?.flatten();
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            let id = s.store.write(|tx| {
                check_price_choice(tx, &ctx, &mode, &b.list_id, &b.party_id)?;
                let ids = check_products(tx, &ws, b.product_ids.as_deref().unwrap_or_default())?;
                let (id, now) = (new_id(), now_ms());
                let (list, party) = match mode.as_str() {
                    "list" => (b.list_id.clone(), None),
                    "party" => (None, b.party_id.clone()),
                    _ => (None, None),
                };
                tx.execute(
                    "INSERT INTO catalogue_share (id, workspace_id, title, note, token, price_mode, list_id, party_id, show_stock, link_on, expires_on,
                        created_at, created_by, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?12, ?13)",
                    params![id, ws, title, note, new_token(), mode, list, party, b.show_stock.unwrap_or(false), b.link_on.unwrap_or(true), expires, now, ctx.auth.user_id],
                )?;
                for (i, pid) in ids.iter().enumerate() {
                    tx.execute("INSERT INTO catalogue_share_product (share_id, product_id, sort) VALUES (?1, ?2, ?3)", params![id, pid, i as i64])?;
                }
                ctx.audit(tx, "catalogue.shared", "catalogue_share", Some(&id), json!({ "title": title, "products": ids.len(), "price_mode": mode, "list_id": list, "party_id": party }))?;
                Ok::<_, ApiError>(id)
            })?;
            Ok(Json(s.store.read(|c| load_share(c, &ctx, &id).map(|(v, _)| v))?))
        })
        .await
}

/// Switch a link off or on, or change what it shows.
pub async fn update_share(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<ShareInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "export")?;
    let expires = check_expiry(&b.expires_on)?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (before, _) = load_share(tx, &ctx, &id)?;
                let now = now_ms();
                if let Some(t) = b.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    if t.chars().count() > 100 {
                        return Err(ApiError::BadRequest("keep the title under 100 characters".into()));
                    }
                    tx.execute("UPDATE catalogue_share SET title = ?2 WHERE id = ?1", params![id, t])?;
                }
                if let Some(n) = &b.note {
                    let n = Some(n.trim()).filter(|n| !n.is_empty());
                    if n.is_some_and(|n| n.chars().count() > 500) {
                        return Err(ApiError::BadRequest("keep the note under 500 characters".into()));
                    }
                    tx.execute("UPDATE catalogue_share SET note = ?2 WHERE id = ?1", params![id, n])?;
                }
                if let Some(mode) = &b.price_mode {
                    check_price_choice(tx, &ctx, mode, &b.list_id, &b.party_id)?;
                    let (list, party) = match mode.as_str() {
                        "list" => (b.list_id.clone(), None),
                        "party" => (None, b.party_id.clone()),
                        _ => (None, None),
                    };
                    tx.execute("UPDATE catalogue_share SET price_mode = ?2, list_id = ?3, party_id = ?4 WHERE id = ?1", params![id, mode, list, party])?;
                }
                if let Some(ids) = &b.product_ids {
                    let ids = check_products(tx, &ctx.workspace_id, ids)?;
                    tx.execute("DELETE FROM catalogue_share_product WHERE share_id = ?1", [&id])?;
                    for (i, pid) in ids.iter().enumerate() {
                        tx.execute("INSERT INTO catalogue_share_product (share_id, product_id, sort) VALUES (?1, ?2, ?3)", params![id, pid, i as i64])?;
                    }
                }
                if let Some(v) = b.show_stock {
                    tx.execute("UPDATE catalogue_share SET show_stock = ?2 WHERE id = ?1", params![id, v])?;
                }
                if let Some(v) = b.link_on {
                    tx.execute("UPDATE catalogue_share SET link_on = ?2 WHERE id = ?1", params![id, v])?;
                }
                if let Some(e) = &expires {
                    tx.execute("UPDATE catalogue_share SET expires_on = ?2 WHERE id = ?1", params![id, e])?;
                }
                tx.execute("UPDATE catalogue_share SET updated_at = ?2, updated_by = ?3 WHERE id = ?1", params![id, now, ctx.auth.user_id])?;
                let (after, _) = load_share(tx, &ctx, &id)?;
                let action = match (before["link_on"].as_bool(), after["link_on"].as_bool()) {
                    (Some(true), Some(false)) => "catalogue.link_off",
                    (Some(false), Some(true)) => "catalogue.link_on",
                    _ => "catalogue.updated",
                };
                ctx.audit(tx, action, "catalogue_share", Some(&id), json!({ "before": before, "after": after }))?;
                Ok::<_, ApiError>(())
            })?;
            Ok(Json(s.store.read(|c| load_share(c, &ctx, &id).map(|(v, _)| v))?))
        })
        .await
}

// ---------- what a shared catalogue shows ----------

struct View {
    business: String,
    gstin: Option<String>,
    title: String,
    note: Option<String>,
    today: String,
    price_label: Option<String>,
    show_stock: bool,
    items: Vec<(Item, Option<(i64, String)>)>,
}

/// The catalogue as it reads today. `share` is (workspace, share id).
fn view(c: &Connection, ws: &str, share: &str) -> ApiResult<View> {
    let (title, note, mode, list, party, show_stock): (String, Option<String>, String, Option<String>, Option<String>, bool) = c.query_row(
        "SELECT title, note, price_mode, list_id, party_id, show_stock FROM catalogue_share WHERE workspace_id = ?1 AND id = ?2",
        params![ws, share],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    let (business, gstin): (String, Option<String>) = c.query_row(
        "SELECT name, gstin FROM workspace WHERE id = ?1",
        [ws],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let today = books::india_today(now_ms());
    let items: Vec<Item> = c
        .prepare(&format!(
            "{ITEM_SQL} JOIN catalogue_share_product sp ON sp.product_id = p.id
             WHERE sp.share_id = ?1 AND p.workspace_id = ?2 AND p.hidden_at IS NULL ORDER BY sp.sort"
        ))?
        .query_map(params![share, ws], item)?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(items.len());
    let mut modes = std::collections::BTreeSet::new();
    for it in items {
        let price = match mode.as_str() {
            "list" => list
                .as_deref()
                .map(|l| list_price(c, l, &it.id, &today))
                .transpose()?
                .flatten(),
            "party" => party
                .as_deref()
                .map(|p| prices::resolve(c, ws, Some(p), &it.id, &today))
                .transpose()?
                .flatten()
                .and_then(|r| r.entry.price.map(|p| (p, r.entry.gst_mode))),
            _ => None,
        };
        if let Some((_, m)) = &price {
            modes.insert(m.clone());
        }
        out.push((it, price));
    }
    let party_name: Option<String> = match &party {
        Some(p) if mode == "party" => c
            .query_row("SELECT name FROM party WHERE id = ?1", [p], |r| r.get(0))
            .optional()?,
        _ => None,
    };
    let price_label = (mode != "none").then(|| {
        let gst = match (modes.contains("with"), modes.contains("before")) {
            (true, false) => "Prices include GST",
            (false, true) => "Prices before GST",
            (true, true) => "Each price says whether it includes GST",
            _ => "Prices on request",
        };
        match party_name {
            Some(p) => format!("{gst}. Prices for {p}."),
            None => format!("{gst}."),
        }
    });
    Ok(View {
        business,
        gstin,
        title,
        note,
        today,
        price_label,
        show_stock,
        items: out,
    })
}

fn list_price(
    c: &Connection,
    list: &str,
    product: &str,
    day: &str,
) -> rusqlite::Result<Option<(i64, String)>> {
    c.query_row(
        "SELECT price_paise, gst_mode FROM price_entry WHERE list_id = ?1 AND product_id = ?2 AND starts_on <= ?3
         ORDER BY starts_on DESC, created_at DESC, rowid DESC LIMIT 1",
        params![list, product, day],
        |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?)),
    )
    .optional()
    .map(|o| o.and_then(|(p, m)| p.map(|p| (p, m))))
}

fn stock_word(it: &Item) -> &'static str {
    match stock_state(it.qty, it.min) {
        "ok" => "in_stock",
        "low" => "low",
        "out" => "out",
        _ => "ask",
    }
}

fn view_json(v: &View, token: &str) -> Value {
    json!({
        "business": { "name": v.business, "gstin": v.gstin },
        "title": v.title, "note": v.note, "today": v.today, "price_label": v.price_label, "show_stock": v.show_stock,
        "pdf": format!("/api/v1/public/catalogue/{token}/pdf"),
        "products": v.items.iter().map(|(it, price)| {
            let mut p = json!({
                "id": it.id, "name": it.name, "unit": it.unit, "brand": it.brand, "pack_size": it.pack_size,
                "description": it.description, "category": it.category, "mrp_paise": it.mrp,
                "photo": it.image.as_ref().map(|i| format!("/api/v1/public/catalogue/{token}/photos/{i}")),
            });
            if let Some((paise, mode)) = price {
                let (before, with) = both_sides(*paise, mode, it.gst_bp);
                p["price"] = json!({ "price_paise": paise, "gst_mode": mode, "before_gst_paise": before, "with_gst_paise": with });
            }
            if v.show_stock {
                p["stock"] = json!(stock_word(it));
            }
            p
        }).collect::<Vec<_>>(),
    })
}

/// dd-mm-yyyy, as people in India write dates.
pub(crate) fn indian_date(iso: &str) -> String {
    match (iso.get(0..4), iso.get(5..7), iso.get(8..10)) {
        (Some(y), Some(m), Some(d)) => format!("{d}-{m}-{y}"),
        _ => iso.to_string(),
    }
}

/// The catalogue as an A4 PDF: two products to a row, each with its photo, name, pack, price and
/// MRP. `photo` gives a product's small JPEG.
fn render_pdf(v: &View, photo: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Vec<u8> {
    let (navy, blue, gold, cream) = (
        hex("#14234B"),
        hex("#24458F"),
        hex("#E9A51A"),
        hex("#FFF5DF"),
    );
    let (ink, muted, line) = (hex("#1F2937"), hex("#6B7280"), hex("#E5E7EB"));
    let (green, amber, red) = (hex("#15803D"), hex("#B45309"), hex("#B91C1C"));
    let m = 36.0;
    let gap = 12.0;
    let card_w = (A4.0 - 2.0 * m - gap) / 2.0;
    let card_h = 118.0;
    let row_gap = 8.0;
    let first_top = A4.1 - m - 92.0;
    let other_top = A4.1 - m - 34.0;
    let bottom = m + 26.0;
    let rows_first = ((first_top - bottom + row_gap) / (card_h + row_gap))
        .floor()
        .max(1.0) as usize;
    let rows_other = ((other_top - bottom + row_gap) / (card_h + row_gap))
        .floor()
        .max(1.0) as usize;
    let n = v.items.len();
    let pages = if n <= rows_first * 2 {
        1
    } else {
        1 + (n - rows_first * 2).div_ceil(rows_other * 2)
    };

    let mut p = Pdf::new();
    let mut idx = 0;
    for page in 0..pages {
        p.new_page();
        let top = if page == 0 {
            // Business name, catalogue title, the day and what the prices mean.
            p.rect(0.0, A4.1 - 6.0, A4.0, 6.0, Some(gold), None);
            let name = p.fit(&v.business, 20.0, true, A4.0 - 2.0 * m);
            p.text(m, A4.1 - m - 14.0, 20.0, true, navy, &name);
            let title = p.fit(&v.title, 13.0, false, A4.0 - 2.0 * m);
            p.text(m, A4.1 - m - 34.0, 13.0, false, blue, &title);
            let mut facts = vec![format!("Prices as on {}", indian_date(&v.today))];
            if let Some(l) = &v.price_label {
                facts.push(l.clone());
            }
            if let Some(g) = &v.gstin {
                facts.push(format!("GSTIN {g}"));
            }
            let facts = p.fit(&facts.join("  ·  "), 9.0, false, A4.0 - 2.0 * m);
            p.text(m, A4.1 - m - 52.0, 9.0, false, muted, &facts);
            if let Some(note) = &v.note {
                let note = p.fit(note, 9.0, false, A4.0 - 2.0 * m);
                p.text(m, A4.1 - m - 66.0, 9.0, false, ink, &note);
            }
            p.rect(m, A4.1 - m - 78.0, A4.0 - 2.0 * m, 0.8, Some(line), None);
            first_top
        } else {
            let head = p.fit(
                &format!("{}  ·  {}", v.business, v.title),
                10.0,
                true,
                A4.0 - 2.0 * m,
            );
            p.text(m, A4.1 - m - 10.0, 10.0, true, navy, &head);
            p.rect(m, A4.1 - m - 20.0, A4.0 - 2.0 * m, 0.8, Some(line), None);
            other_top
        };
        let rows = if page == 0 { rows_first } else { rows_other };
        for r in 0..rows {
            for col in 0..2 {
                let Some((it, price)) = v.items.get(idx) else {
                    break;
                };
                idx += 1;
                let x = m + col as f32 * (card_w + gap);
                let y = top - (r as f32 + 1.0) * card_h - r as f32 * row_gap;
                p.rect(
                    x,
                    y,
                    card_w,
                    card_h,
                    Some((1.0, 1.0, 1.0)),
                    Some((line, 0.8)),
                );
                // Photo box.
                let (px, py, ps) = (x + 9.0, y + 9.0, card_h - 18.0);
                p.rect(px, py, ps, ps, Some(cream), None);
                if let Some(img) = it
                    .image
                    .as_deref()
                    .and_then(&mut *photo)
                    .and_then(|b| p.add_jpeg(b))
                {
                    p.image(img, px + 2.0, py + 2.0, ps - 4.0, ps - 4.0);
                } else {
                    p.text_right(
                        px + ps / 2.0 + 18.0,
                        py + ps / 2.0 - 3.0,
                        8.0,
                        false,
                        muted,
                        "No photo",
                    );
                }
                // Words.
                let tx = px + ps + 10.0;
                let tw = x + card_w - tx - 9.0;
                let mut ty = y + card_h - 22.0;
                for l in p.wrap(&it.name, 10.5, true, tw, 2) {
                    p.text(tx, ty, 10.5, true, ink, &l);
                    ty -= 13.0;
                }
                let sub: Vec<&str> = [it.brand.as_deref(), it.pack_size.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect();
                if !sub.is_empty() {
                    let s = p.fit(&sub.join(" · "), 8.5, false, tw);
                    p.text(tx, ty, 8.5, false, muted, &s);
                }
                let unit = it
                    .unit
                    .as_deref()
                    .map(|u| format!(" / {u}"))
                    .unwrap_or_default();
                let mut by = y + 40.0;
                if let Some((paise, mode)) = price {
                    let big = inr(*paise);
                    p.text(tx, by, 14.0, true, blue, &big);
                    let w = p.width(&big, 14.0, true);
                    p.text(tx + w + 2.0, by, 8.5, false, muted, &unit);
                    by -= 11.0;
                    let g = if mode == "with" { "incl. GST" } else { "+ GST" };
                    let small = match (it.mrp, mode.as_str()) {
                        (Some(mrp), _) => format!("{g}  ·  MRP {}", inr(mrp)),
                        _ => g.to_string(),
                    };
                    let small = p.fit(&small, 8.0, false, tw);
                    p.text(tx, by, 8.0, false, muted, &small);
                } else if let Some(mrp) = it.mrp {
                    p.text(tx, by, 11.0, true, ink, &format!("MRP {}", inr(mrp)));
                    p.text(
                        tx + p.width(&format!("MRP {}", inr(mrp)), 11.0, true) + 2.0,
                        by,
                        8.5,
                        false,
                        muted,
                        &unit,
                    );
                }
                if v.show_stock {
                    let (word, color) = match stock_word(it) {
                        "in_stock" => ("In stock", green),
                        "low" => ("Few left", amber),
                        "out" => ("Out of stock", red),
                        _ => ("Ask for stock", muted),
                    };
                    p.text(tx, y + 12.0, 8.5, true, color, word);
                }
            }
        }
        let foot = format!(
            "Page {} of {pages}  ·  Prices as on {}  ·  Made with Vahikosha",
            page + 1,
            indian_date(&v.today)
        );
        p.text_right(A4.0 - m, m - 8.0, 7.5, false, muted, &foot);
    }
    if n == 0 {
        p.text(
            m,
            first_top - 20.0,
            11.0,
            false,
            muted,
            "No products in this catalogue.",
        );
    }
    p.finish(&format!("{} - {}", v.business, v.title))
}

pub(crate) fn pdf_response(name: &str, bytes: Vec<u8>, inline: bool) -> impl IntoResponse + use<> {
    let file: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(60)
        .collect();
    (
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "{}; filename=\"{}.pdf\"",
                    if inline { "inline" } else { "attachment" },
                    if file.is_empty() {
                        "catalogue".into()
                    } else {
                        file
                    }
                ),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        bytes,
    )
}

fn thumb(c: &Connection, ws: &str, iid: &str) -> Option<Vec<u8>> {
    c.query_row("SELECT thumb FROM product_image WHERE id = ?1 AND workspace_id = ?2 AND removed_at IS NULL", params![iid, ws], |r| r.get(0))
        .ok()
}

/// A shared catalogue's PDF, for the people inside the business.
pub async fn share_pdf(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
) -> ApiResult<impl IntoResponse> {
    ctx.require("inventory", "export")?;
    let ws = ctx.workspace_id.clone();
    let (title, bytes) = state
        .db(move |s| {
            s.store.read(|c| {
                load_share(c, &ctx, &id)?;
                let v = view(c, &ws, &id)?;
                let bytes = render_pdf(&v, &mut |iid| thumb(c, &ws, iid));
                Ok::<_, ApiError>((v.title.clone(), bytes))
            })
        })
        .await?;
    Ok(pdf_response(&title, bytes, false))
}

// ---------- public: opened from the link ----------

/// The live share behind a token, or a plain "switched off" answer.
fn live_share(c: &Connection, token: &str) -> ApiResult<(String, String)> {
    let row: Option<(String, String, bool, Option<String>)> = c
        .query_row(
            "SELECT s.workspace_id, s.id, s.link_on, s.expires_on FROM catalogue_share s JOIN workspace w ON w.id = s.workspace_id
             WHERE s.token = ?1 AND w.deleted_at IS NULL",
            [token],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((ws, id, on, expires)) = row else {
        return Err(ApiError::NotFound);
    };
    let today = books::india_today(now_ms());
    if !on || expires.as_deref().is_some_and(|e| e < today.as_str()) {
        return Err(ApiError::Denied(
            "link_off",
            "This catalogue link has been switched off. Ask the business for a new one.".into(),
        ));
    }
    Ok((ws, id))
}

fn token_ok(t: &str) -> bool {
    t.len() == 43
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub async fn public_catalogue(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<impl IntoResponse> {
    if !token_ok(&token) {
        return Err(ApiError::NotFound);
    }
    let v = state
        .db(move |s| {
            let (ws, id) = s.store.read(|c| live_share(c, &token))?;
            s.store.write(|tx| {
                tx.execute("UPDATE catalogue_share SET views = views + 1, last_viewed_at = ?2 WHERE id = ?1", params![id, now_ms()])?;
                Ok::<_, ApiError>(())
            })?;
            s.store.read(|c| Ok::<_, ApiError>(view_json(&view(c, &ws, &id)?, &token)))
        })
        .await?;
    Ok((
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(v),
    ))
}

#[derive(Deserialize)]
pub struct PhotoQuery {
    size: Option<String>,
}

pub async fn public_photo(
    State(state): State<AppState>,
    Path((token, iid)): Path<(String, String)>,
    Query(q): Query<PhotoQuery>,
) -> ApiResult<impl IntoResponse> {
    if !token_ok(&token) {
        return Err(ApiError::NotFound);
    }
    let big = q.size.as_deref() == Some("large");
    let (mime, bytes) = state
        .db(move |s| {
            s.store.read(|c| {
                let (ws, id) = live_share(c, &token)?;
                // Only photos of products in this catalogue.
                c.query_row(
                    &format!(
                        "SELECT x.mime, x.{} FROM product_image x JOIN catalogue_share_product sp ON sp.product_id = x.product_id
                         JOIN product p ON p.id = x.product_id
                         WHERE x.id = ?1 AND x.workspace_id = ?2 AND sp.share_id = ?3 AND x.removed_at IS NULL AND p.hidden_at IS NULL",
                        if big { "bytes" } else { "thumb" }
                    ),
                    params![iid, ws, id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?
                .ok_or(ApiError::NotFound)
            })
        })
        .await?;
    let mime = if big {
        mime
    } else if bytes.starts_with(b"\x89PNG") {
        "image/png".into()
    } else if bytes.get(8..12) == Some(b"WEBP") {
        "image/webp".into()
    } else {
        "image/jpeg".into()
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "public, max-age=3600".into()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        ],
        bytes,
    ))
}

pub async fn public_pdf(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<impl IntoResponse> {
    if !token_ok(&token) {
        return Err(ApiError::NotFound);
    }
    let (title, bytes) = state
        .db(move |s| {
            s.store.read(|c| {
                let (ws, id) = live_share(c, &token)?;
                let v = view(c, &ws, &id)?;
                let bytes = render_pdf(&v, &mut |iid| thumb(c, &ws, iid));
                Ok::<_, ApiError>((format!("{} {}", v.business, v.title), bytes))
            })
        })
        .await?;
    Ok(pdf_response(&title, bytes, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_tokens() {
        assert_eq!(indian_date("2026-12-02"), "02-12-2026");
        let t = new_token();
        assert!(token_ok(&t), "{t}");
        assert!(!token_ok("short"));
        assert!(!token_ok(&format!("{}/", &t[..42])));
    }
}
