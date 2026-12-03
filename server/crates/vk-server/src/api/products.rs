//! Products: one catalogue per business, with photos and stock read from Tally.
//!
//! Products are made automatically from the Tally stock items after each sync and stay linked to
//! them: Tally owns the name, stock group, unit, HSN, GST rate and the stock figures. Vahikosha
//! adds what Tally does not hold: photos, description, brand, category, pack size, MRP, barcode,
//! other names people search by, and a minimum stock level. A product can also be made only in
//! Vahikosha; it is marked "not in Tally" and stays out of anything pushed to Tally until linked.
//!
//! Stock by godown and batch comes from Tally's own batch figures (see `vk_tally::request::
//! godown_batches`). It is checked against the item's total: when the godown figures do not add
//! up to Tally's total, the screens say so and keep showing the total.
//!
//! Permissions: inventory.view / create / edit for products, costs.view for purchase cost and
//! stock value, prices.view for rates on Tally vouchers. Checked on the server for every call.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use base64::Engine;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::tally::{freshness, load_link};
use crate::ws::WsCtx;

/// Largest photo the browser may send (it shrinks photos to 1600 px before sending).
pub const MAX_IMAGE: usize = 3 * 1024 * 1024;
/// Largest small copy (400 px) for lists and phones.
pub const MAX_THUMB: usize = 300 * 1024;
/// Photos per product.
pub const MAX_IMAGES: i64 = 8;
/// Days ahead that count as "near expiry" unless the screen asks for another number.
pub const NEAR_EXPIRY_DAYS: i64 = 60;

fn trimmed(v: &Option<String>, max: usize) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.chars().count() > max => Err(ApiError::BadRequest(format!(
            "keep it under {max} characters"
        ))),
        Some(s) => Ok(Some(s.to_string())),
    }
}

fn like(q: &Option<String>) -> String {
    format!(
        "%{}%",
        q.as_deref().unwrap_or("").trim().replace(['%', '_'], "")
    )
}

// ---------- making products from Tally ----------

/// After a sync: names follow Tally, Vahikosha products whose stock item now exists in Tally are
/// linked to it, and every stock item without a product gets one. Runs inside the sync's
/// transaction. Returns how many products were made.
pub fn refresh_from_tally(tx: &Transaction<'_>, ws: &str, now: i64) -> rusqlite::Result<usize> {
    tx.execute(
        "UPDATE product SET name = substr((SELECT i.name FROM tally_stock_item i WHERE i.workspace_id = product.workspace_id AND i.guid = product.tally_item_guid), 1, 200),
                updated_at = ?2, version = version + 1
         WHERE workspace_id = ?1 AND tally_item_guid IS NOT NULL
           AND EXISTS (SELECT 1 FROM tally_stock_item i WHERE i.workspace_id = product.workspace_id AND i.guid = product.tally_item_guid
                       AND substr(i.name, 1, 200) <> product.name AND length(trim(i.name)) > 0)",
        params![ws, now],
    )?;
    // A product made in Vahikosha is linked when a stock item of exactly its name appears.
    tx.execute(
        "UPDATE product SET tally_item_guid = (
                SELECT i.guid FROM tally_stock_item i WHERE i.workspace_id = product.workspace_id AND i.name = product.name AND i.deleted_in_tally = 0
                   AND NOT EXISTS (SELECT 1 FROM product q WHERE q.workspace_id = i.workspace_id AND q.tally_item_guid = i.guid)),
                updated_at = ?2, version = version + 1
         WHERE workspace_id = ?1 AND tally_item_guid IS NULL AND hidden_at IS NULL
           AND EXISTS (SELECT 1 FROM tally_stock_item i WHERE i.workspace_id = product.workspace_id AND i.name = product.name AND i.deleted_in_tally = 0
                   AND NOT EXISTS (SELECT 1 FROM product q WHERE q.workspace_id = i.workspace_id AND q.tally_item_guid = i.guid))",
        params![ws, now],
    )?;
    let todo: Vec<(String, String)> = tx
        .prepare(
            "SELECT i.guid, substr(i.name, 1, 200) FROM tally_stock_item i
             WHERE i.workspace_id = ?1 AND i.deleted_in_tally = 0 AND length(trim(i.name)) > 0
               AND NOT EXISTS (SELECT 1 FROM product p WHERE p.workspace_id = i.workspace_id AND p.tally_item_guid = i.guid)",
        )?
        .query_map([ws], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (guid, name) in &todo {
        tx.execute(
            "INSERT INTO product (id, workspace_id, name, source, tally_item_guid, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'tally', ?4, ?5, ?5)",
            params![new_id(), ws, name, guid, now],
        )?;
    }
    Ok(todo.len())
}

// ---------- what a person may see ----------

#[derive(Debug, Clone, Copy)]
pub(crate) struct Sees {
    pub cost: bool,
    pub prices: bool,
}

impl Sees {
    pub fn of(ctx: &WsCtx) -> Self {
        Self {
            cost: ctx.perms.allows("costs", "view"),
            prices: ctx.perms.allows("prices", "view"),
        }
    }
}

// ---------- reading ----------

const COLS: &str = "p.id, p.name, p.source, p.tally_item_guid, i.name, i.parent, i.deleted_in_tally,
    COALESCE(i.unit, p.unit), COALESCE(i.hsn, p.hsn), COALESCE(i.gst_rate_bp, p.gst_rate_bp),
    p.description, p.brand, p.category_id, c.name, p.pack_size, p.mrp_paise, p.barcode, p.other_names,
    p.min_stock_qty, p.hidden_at, i.closing_qty, i.closing_paise, i.synced_at,
    (SELECT x.id FROM product_image x WHERE x.product_id = p.id AND x.removed_at IS NULL ORDER BY x.sort, x.created_at LIMIT 1),
    (SELECT COUNT(*) FROM product_image x WHERE x.product_id = p.id AND x.removed_at IS NULL),
    p.created_at, p.updated_at, p.version";

const FROM: &str = "FROM product p
    LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
    LEFT JOIN product_category c ON c.id = p.category_id";

/// Tally writes the value of stock as a debit (negative). Screens show it with the sign of the
/// quantity: positive for stock held, negative only when stock has gone below zero.
pub fn stock_value(qty: i64, tally_value: i64) -> i64 {
    if qty < 0 {
        -tally_value.abs()
    } else {
        tally_value.abs()
    }
}

/// "out" (nothing in stock), "low" (below the minimum level), "ok", or "none" for a product with
/// no stock figures (not in Tally).
pub fn stock_state(closing: Option<i64>, min: Option<i64>) -> &'static str {
    match closing {
        None => "none",
        Some(q) if q <= 0 => "out",
        Some(q) if min.is_some_and(|m| q < m) => "low",
        Some(_) => "ok",
    }
}

fn product_json(r: &rusqlite::Row<'_>, sees: Sees) -> rusqlite::Result<Value> {
    let guid: Option<String> = r.get(3)?;
    let item: Option<String> = r.get(4)?;
    let closing: Option<i64> = r.get(20)?;
    let value: Option<i64> = r
        .get::<_, Option<i64>>(21)?
        .map(|v| stock_value(closing.unwrap_or(0), v));
    let min: Option<i64> = r.get(18)?;
    let others: Option<String> = r.get(17)?;
    let mut v = json!({
        "id": r.get::<_, String>(0)?,
        "name": r.get::<_, String>(1)?,
        "source": r.get::<_, String>(2)?,
        "tally": {
            "linked": guid.is_some(),
            "found": item.is_some(),
            "item": item,
            "group": r.get::<_, Option<String>>(5)?,
            "deleted_in_tally": r.get::<_, Option<bool>>(6)?.unwrap_or(false),
            "synced_at": r.get::<_, Option<i64>>(22)?,
        },
        "unit": r.get::<_, Option<String>>(7)?,
        "hsn": r.get::<_, Option<String>>(8)?,
        "gst_rate_bp": r.get::<_, Option<i64>>(9)?,
        "description": r.get::<_, Option<String>>(10)?,
        "brand": r.get::<_, Option<String>>(11)?,
        "category": r.get::<_, Option<String>>(12)?.map(|id| json!({ "id": id, "name": r.get::<_, Option<String>>(13).ok().flatten() })),
        "pack_size": r.get::<_, Option<String>>(14)?,
        "mrp_paise": r.get::<_, Option<i64>>(15)?,
        "barcode": r.get::<_, Option<String>>(16)?,
        "other_names": others.map(|s| s.lines().map(str::to_string).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>()).unwrap_or_default(),
        "min_stock_qty": min,
        "hidden": r.get::<_, Option<i64>>(19)?.is_some(),
        "stock": {
            "qty": closing,
            "state": stock_state(closing, min),
        },
        "image_id": r.get::<_, Option<String>>(23)?,
        "images": r.get::<_, i64>(24)?,
        "created_at": r.get::<_, i64>(25)?,
        "updated_at": r.get::<_, i64>(26)?,
        "version": r.get::<_, i64>(27)?,
    });
    if sees.cost {
        v["stock"]["value_paise"] = json!(value);
        // Average cost of what is in stock, per whole unit (Tally's closing value / quantity).
        v["stock"]["avg_cost_paise"] = json!(match (closing, value) {
            (Some(q), Some(val)) if q > 0 => Some(((val as i128) * 1000 / q as i128) as i64),
            _ => None,
        });
    }
    Ok(v)
}

pub(crate) fn load_product(c: &Connection, ws: &str, id: &str, sees: Sees) -> ApiResult<Value> {
    c.query_row(
        &format!("SELECT {COLS} {FROM} WHERE p.workspace_id = ?1 AND p.id = ?2"),
        params![ws, id],
        |r| product_json(r, sees),
    )
    .optional()?
    .ok_or(ApiError::NotFound)
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    q: Option<String>,
    category_id: Option<String>,
    /// Tally stock group.
    group: Option<String>,
    brand: Option<String>,
    /// "low", "out", "in" (anything in stock), "not_in_tally".
    stock: Option<String>,
    #[serde(default)]
    hidden: bool,
    limit: Option<i64>,
    offset: Option<i64>,
}

pub async fn list_products(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let sees = Sees::of(&ctx);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let mut filter = String::from(
                    "p.workspace_id = ?1 AND (p.hidden_at IS NULL) <> ?2
                     AND (p.name LIKE ?3 OR IFNULL(p.other_names, '') LIKE ?3 OR IFNULL(p.barcode, '') LIKE ?3
                          OR IFNULL(COALESCE(i.hsn, p.hsn), '') LIKE ?3 OR IFNULL(p.brand, '') LIKE ?3)
                     AND (?4 = '' OR p.category_id = ?4) AND (?5 = '' OR i.parent = ?5) AND (?6 = '' OR p.brand = ?6)",
                );
                match q.stock.as_deref() {
                    Some("low") => filter.push_str(" AND i.closing_qty > 0 AND p.min_stock_qty IS NOT NULL AND i.closing_qty < p.min_stock_qty"),
                    Some("out") => filter.push_str(" AND i.guid IS NOT NULL AND i.closing_qty <= 0"),
                    Some("in") => filter.push_str(" AND i.closing_qty > 0"),
                    Some("not_in_tally") => filter.push_str(" AND p.tally_item_guid IS NULL"),
                    _ => {}
                }
                let args = params![
                    ws,
                    q.hidden,
                    like(&q.q),
                    q.category_id.clone().unwrap_or_default(),
                    q.group.clone().unwrap_or_default(),
                    q.brand.clone().unwrap_or_default(),
                ];
                let limit = q.limit.unwrap_or(50).clamp(1, 500);
                let offset = q.offset.unwrap_or(0).max(0);
                let rows: Vec<Value> = c
                    .prepare(&format!("SELECT {COLS} {FROM} WHERE {filter} ORDER BY p.name COLLATE NOCASE LIMIT {limit} OFFSET {offset}"))?
                    .query_map(args, |r| product_json(r, sees))?
                    .collect::<rusqlite::Result<_>>()?;
                let total: i64 = c.query_row(&format!("SELECT COUNT(*) {FROM} WHERE {filter}"), args, |r| r.get(0))?;
                let link = load_link(c, &ws)?;
                Ok::<_, ApiError>(json!({
                    "products": rows,
                    "total": total,
                    "summary": summary(c, &ws, sees)?,
                    "freshness": freshness(link.as_ref(), now_ms()),
                    "sees_cost": sees.cost,
                }))
            })?))
        })
        .await
}

/// Counts for the catalogue's header and the dashboard.
fn summary(c: &Connection, ws: &str, sees: Sees) -> ApiResult<Value> {
    let today = books::india_today(now_ms());
    let soon = books::add_days(&today, NEAR_EXPIRY_DAYS).unwrap_or_else(|| today.clone());
    let (products, low, out, not_in_tally, value): (i64, i64, i64, i64, i64) = c.query_row(
        "SELECT COUNT(*),
                SUM(CASE WHEN i.closing_qty > 0 AND p.min_stock_qty IS NOT NULL AND i.closing_qty < p.min_stock_qty THEN 1 ELSE 0 END),
                SUM(CASE WHEN i.guid IS NOT NULL AND i.closing_qty <= 0 AND p.min_stock_qty IS NOT NULL THEN 1 ELSE 0 END),
                SUM(CASE WHEN p.tally_item_guid IS NULL THEN 1 ELSE 0 END),
                IFNULL(SUM(CASE WHEN i.closing_qty > 0 THEN ABS(i.closing_paise) ELSE 0 END), 0)
         FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
         WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL",
        [ws],
        |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0), r.get::<_, Option<i64>>(2)?.unwrap_or(0), r.get::<_, Option<i64>>(3)?.unwrap_or(0), r.get(4)?)),
    )?;
    let (near, expired): (i64, i64) = c.query_row(
        "SELECT SUM(CASE WHEN expiry >= ?2 AND expiry <= ?3 THEN 1 ELSE 0 END), SUM(CASE WHEN expiry < ?2 THEN 1 ELSE 0 END)
         FROM tally_godown_stock WHERE workspace_id = ?1 AND expiry IS NOT NULL AND closing_qty > 0",
        params![ws, today, soon],
        |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or(0), r.get::<_, Option<i64>>(1)?.unwrap_or(0))),
    )?;
    let mut v = json!({
        "products": products, "low": low, "out": out, "not_in_tally": not_in_tally,
        "near_expiry": near, "expired": expired, "near_expiry_days": NEAR_EXPIRY_DAYS,
    });
    if sees.cost {
        v["stock_value_paise"] = json!(value);
    }
    Ok(v)
}

/// Godown stock status of a business: when it was last read, and the last error if any.
fn godown_status(c: &Connection, ws: &str) -> rusqlite::Result<Value> {
    Ok(c.query_row(
        "SELECT godown_read_at, godown_error, godown_error_at FROM tally_link WHERE workspace_id = ?1",
        [ws],
        |r| {
            Ok(json!({
                "read_at": r.get::<_, Option<i64>>(0)?,
                "error": r.get::<_, Option<String>>(1)?,
                "error_at": r.get::<_, Option<i64>>(2)?,
            }))
        },
    )
    .optional()?
    .unwrap_or_else(|| json!({ "read_at": null, "error": null, "error_at": null })))
}

/// godown, batch, closing quantity, closing value, expiry, made on.
type GodownRow = (String, String, i64, i64, Option<String>, Option<String>);

pub async fn get_product(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let sees = Sees::of(&ctx);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let mut p = load_product(c, &ws, &id, sees)?;
                let today = books::india_today(now_ms());
                // Stock by godown and batch, read with the stock item's name (Tally's key on vouchers).
                if let Some(item) = p["tally"]["item"].as_str().map(str::to_string) {
                    let rows: Vec<GodownRow> = c
                        .prepare(
                            "SELECT godown, batch, closing_qty, closing_paise, expiry, made_on FROM tally_godown_stock
                             WHERE workspace_id = ?1 AND item = ?2 ORDER BY godown COLLATE NOCASE, (expiry IS NULL), expiry, batch",
                        )?
                        .query_map(params![ws, item], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    let mut godowns: Vec<(String, i64, i64)> = Vec::new();
                    let mut batches = Vec::new();
                    for (g, b, q, v, exp, made) in &rows {
                        match godowns.last_mut() {
                            Some(last) if last.0 == *g => {
                                last.1 += q;
                                last.2 += v;
                            }
                            _ => godowns.push((g.clone(), *q, *v)),
                        }
                        if !b.is_empty() || exp.is_some() {
                            let mut row = json!({
                                "godown": g, "batch": if b.is_empty() { None } else { Some(b) }, "qty": q,
                                "expiry": exp, "made_on": made,
                                "days_left": exp.as_deref().and_then(|e| books::days_between(&today, e)),
                            });
                            if sees.cost {
                                row["value_paise"] = json!(v);
                            }
                            batches.push(row);
                        }
                    }
                    let split: i64 = godowns.iter().map(|g| g.1).sum();
                    let total = p["stock"]["qty"].as_i64();
                    p["godowns"] = json!(godowns
                        .iter()
                        .map(|(g, q, v)| {
                            let mut row = json!({ "godown": g, "qty": q });
                            if sees.cost {
                                row["value_paise"] = json!(v);
                            }
                            row
                        })
                        .collect::<Vec<_>>());
                    p["batches"] = json!(batches);
                    let status = godown_status(c, &ws)?;
                    // The godown figures are trusted only when they add up to Tally's total.
                    p["godown_check"] = json!({
                        "read": status["read_at"].is_i64(),
                        "adds_up": total.is_some_and(|t| t == split) || (rows.is_empty() && total.unwrap_or(0) == 0),
                        "godown_total": split,
                        "error": status["error"],
                        "read_at": status["read_at"],
                    });
                } else {
                    p["godowns"] = json!([]);
                    p["batches"] = json!([]);
                    p["godown_check"] = Value::Null;
                }
                p["photos"] = json!(images(c, &id)?);
                let link = load_link(c, &ws)?;
                p["freshness"] = serde_json::to_value(freshness(link.as_ref(), now_ms()))?;
                p["today"] = json!(today);
                p["sees_cost"] = json!(sees.cost);
                Ok::<_, ApiError>(p)
            })?))
        })
        .await
}

pub(crate) fn images(c: &Connection, product: &str) -> rusqlite::Result<Vec<Value>> {
    c.prepare(
        "SELECT id, mime, size_bytes, created_at FROM product_image
         WHERE product_id = ?1 AND removed_at IS NULL ORDER BY sort, created_at",
    )?
    .query_map([product], |r| {
        Ok(json!({
            "id": r.get::<_, String>(0)?, "mime": r.get::<_, String>(1)?,
            "size_bytes": r.get::<_, i64>(2)?, "created_at": r.get::<_, i64>(3)?,
        }))
    })?
    .collect()
}

/// Recent stock movements of a product from the Tally copy. Rates and amounts only for people
/// who may see prices; parties only those the person may see.
pub async fn product_movements(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let sees = Sees::of(&ctx);
    let party_scope = ctx
        .require("parties", "view")
        .ok()
        .map(|sc| PartyScope::new(&ctx, sc));
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let p = load_product(c, &ws, &id, sees)?;
                let Some(item) = p["tally"]["item"].as_str().map(str::to_string) else {
                    return Ok::<_, ApiError>(json!({ "movements": [], "linked": false }));
                };
                let visible: Option<HashMap<String, books::PartyRef>> = match &party_scope {
                    Some(sc) => Some(books::parties_by_ledger(c, &ws, sc)?),
                    None => None,
                };
                let rows: Vec<Value> = c
                    .prepare(
                        "SELECT v.guid, v.vdate, v.voucher_type, v.number, v.party, vi.qty, vi.unit, vi.rate_paise, vi.amount_paise, vi.godown
                         FROM tally_voucher_item vi JOIN tally_voucher v ON v.workspace_id = vi.workspace_id AND v.guid = vi.voucher_guid
                         WHERE vi.workspace_id = ?1 AND vi.item = ?2 AND v.is_cancelled = 0 AND v.is_optional = 0 AND v.deleted_in_tally = 0
                         ORDER BY v.vdate DESC, v.master_id DESC LIMIT 50",
                    )?
                    .query_map(params![ws, item], |r| {
                        let party: Option<String> = r.get(4)?;
                        let shown = party.filter(|l| visible.as_ref().is_some_and(|m| m.contains_key(l)));
                        let mut row = json!({
                            "guid": r.get::<_, String>(0)?, "date": r.get::<_, String>(1)?, "voucher_type": r.get::<_, String>(2)?,
                            "number": r.get::<_, Option<String>>(3)?, "party": shown, "party_id": Value::Null,
                            "qty": r.get::<_, i64>(5)?, "unit": r.get::<_, Option<String>>(6)?, "godown": r.get::<_, Option<String>>(9)?,
                        });
                        if let Some(l) = row["party"].as_str()
                            && let Some(pr) = visible.as_ref().and_then(|m| m.get(l))
                        {
                            row["party_id"] = json!(pr.id);
                        }
                        if sees.prices {
                            row["rate_paise"] = json!(r.get::<_, Option<i64>>(7)?);
                            row["amount_paise"] = json!(r.get::<_, i64>(8)?);
                        }
                        Ok(row)
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(json!({ "movements": rows, "linked": true, "sees_prices": sees.prices }))
            })?))
        })
        .await
}

// ---------- changing ----------

#[derive(Deserialize, Default)]
pub struct ProductInput {
    name: Option<String>,
    unit: Option<String>,
    hsn: Option<String>,
    gst_rate_bp: Option<Option<i64>>,
    description: Option<String>,
    brand: Option<String>,
    category_id: Option<Option<String>>,
    pack_size: Option<String>,
    mrp_paise: Option<Option<i64>>,
    barcode: Option<String>,
    other_names: Option<Vec<String>>,
    min_stock_qty: Option<Option<i64>>,
    hidden: Option<bool>,
    version: Option<i64>,
}

fn check_input(b: &ProductInput) -> ApiResult<()> {
    if let Some(Some(g)) = b.gst_rate_bp
        && !(0..=10000).contains(&g)
    {
        return Err(ApiError::BadRequest(
            "GST rate must be between 0% and 100%".into(),
        ));
    }
    if let Some(Some(m)) = b.mrp_paise
        && m <= 0
    {
        return Err(ApiError::BadRequest("MRP must be more than zero".into()));
    }
    if let Some(Some(m)) = b.min_stock_qty
        && m < 0
    {
        return Err(ApiError::BadRequest(
            "minimum stock cannot be below zero".into(),
        ));
    }
    if let Some(h) = b.hsn.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && (!h.chars().all(|c| c.is_ascii_digit()) || !(4..=8).contains(&h.len()))
    {
        return Err(ApiError::BadRequest(
            "HSN or SAC code is 4 to 8 digits".into(),
        ));
    }
    if let Some(bc) = b
        .barcode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && (bc.len() > 48 || !bc.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    {
        return Err(ApiError::BadRequest(
            "barcode can have letters, digits and dashes only".into(),
        ));
    }
    if let Some(list) = &b.other_names
        && (list.len() > 10 || list.iter().any(|n| n.chars().count() > 100))
    {
        return Err(ApiError::BadRequest(
            "up to 10 other names, each under 100 characters".into(),
        ));
    }
    Ok(())
}

fn other_names(list: &Option<Vec<String>>) -> Option<String> {
    list.as_ref()
        .map(|l| {
            l.iter()
                .map(|n| n.trim())
                .filter(|n| !n.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|s| !s.is_empty())
}

fn name_taken(
    c: &Connection,
    ws: &str,
    name: &str,
    except: Option<&str>,
) -> rusqlite::Result<bool> {
    let n: i64 = c.query_row(
        "SELECT (SELECT COUNT(*) FROM product WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND id <> IFNULL(?3, ''))
              + (SELECT COUNT(*) FROM tally_stock_item i WHERE i.workspace_id = ?1 AND i.name = ?2 COLLATE NOCASE AND i.deleted_in_tally = 0
                   AND NOT EXISTS (SELECT 1 FROM product p WHERE p.workspace_id = ?1 AND p.tally_item_guid = i.guid AND p.id = IFNULL(?3, '')))",
        params![ws, name, except],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

fn check_category(c: &Connection, ws: &str, id: &Option<Option<String>>) -> ApiResult<()> {
    if let Some(Some(cid)) = id {
        let ok: bool = c
            .query_row("SELECT 1 FROM product_category WHERE id = ?1 AND workspace_id = ?2 AND archived_at IS NULL", params![cid, ws], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if !ok {
            return Err(ApiError::BadRequest("that category does not exist".into()));
        }
    }
    Ok(())
}

fn barcode_taken(
    c: &Connection,
    ws: &str,
    code: &str,
    except: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT name FROM product WHERE workspace_id = ?1 AND barcode = ?2 AND id <> IFNULL(?3, '') AND hidden_at IS NULL",
        params![ws, code, except],
        |r| r.get(0),
    )
    .optional()
}

/// Make a product that exists only in Vahikosha ("not in Tally").
pub async fn create_product(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<ProductInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "create")?;
    check_input(&b)?;
    let name = trimmed(&b.name, 200)?
        .ok_or_else(|| ApiError::BadRequest("product name is required".into()))?;
    let unit = trimmed(&b.unit, 30)?.ok_or_else(|| {
        ApiError::BadRequest("unit is required (for example Nos, Kg, Box)".into())
    })?;
    let sees = Sees::of(&ctx);
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            let id = s.store.write(|tx| {
                if name_taken(tx, &ws, &name, None)? {
                    return Err(ApiError::Conflict(format!("a product or Tally stock item named \"{name}\" already exists")));
                }
                check_category(tx, &ws, &b.category_id)?;
                let barcode = trimmed(&b.barcode, 48)?;
                if let Some(bc) = &barcode
                    && let Some(other) = barcode_taken(tx, &ws, bc, None)?
                {
                    return Err(ApiError::Conflict(format!("barcode {bc} is already on \"{other}\"")));
                }
                let (id, now) = (new_id(), now_ms());
                tx.execute(
                    "INSERT INTO product (id, workspace_id, name, source, unit, hsn, gst_rate_bp, description, brand, category_id, pack_size,
                        mrp_paise, barcode, other_names, min_stock_qty, created_at, created_by, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, 'vahikosha', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?15, ?16)",
                    params![
                        id, ws, name, unit, trimmed(&b.hsn, 8)?, b.gst_rate_bp.flatten(), trimmed(&b.description, 2000)?,
                        trimmed(&b.brand, 100)?, b.category_id.clone().flatten(), trimmed(&b.pack_size, 60)?, b.mrp_paise.flatten(),
                        barcode, other_names(&b.other_names), b.min_stock_qty.flatten(), now, me
                    ],
                )?;
                ctx.audit(tx, "product.created", "product", Some(&id), json!({ "name": name }))?;
                Ok(id)
            })?;
            Ok(Json(s.store.read(|c| load_product(c, &ws, &id, sees))?))
        })
        .await
}

/// Change a product. For a product linked to Tally, the name, unit, HSN and GST rate are
/// changed in Tally, not here.
pub async fn update_product(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<ProductInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "edit")?;
    check_input(&b)?;
    let sees = Sees::of(&ctx);
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let before = load_product(tx, &ws, &id, sees)?;
                if let Some(v) = b.version
                    && before["version"].as_i64() != Some(v)
                {
                    return Err(ApiError::Conflict("someone else changed this product; reload and try again".into()));
                }
                let linked = before["tally"]["linked"].as_bool().unwrap_or(false);
                if linked && (b.name.is_some() || b.unit.is_some() || b.hsn.is_some() || b.gst_rate_bp.is_some()) {
                    return Err(ApiError::BadRequest(
                        "this product's name, unit, HSN and GST rate come from Tally; change them in Tally and they follow here".into(),
                    ));
                }
                check_category(tx, &ws, &b.category_id)?;
                use rusqlite::types::Value as V;
                let opt = |v: Option<String>| v.map(V::Text).unwrap_or(V::Null);
                let int = |v: Option<i64>| v.map(V::Integer).unwrap_or(V::Null);
                let mut sets: Vec<(&str, V)> = Vec::new();
                if let Some(n) = &b.name {
                    let n = trimmed(&Some(n.clone()), 200)?.ok_or_else(|| ApiError::BadRequest("product name is required".into()))?;
                    if name_taken(tx, &ws, &n, Some(&id))? {
                        return Err(ApiError::Conflict(format!("a product or Tally stock item named \"{n}\" already exists")));
                    }
                    sets.push(("name", V::Text(n)));
                }
                if b.unit.is_some() {
                    let u = trimmed(&b.unit, 30)?.ok_or_else(|| ApiError::BadRequest("unit is required".into()))?;
                    sets.push(("unit", V::Text(u)));
                }
                if b.hsn.is_some() { sets.push(("hsn", opt(trimmed(&b.hsn, 8)?))); }
                if let Some(g) = b.gst_rate_bp { sets.push(("gst_rate_bp", int(g))); }
                if b.description.is_some() { sets.push(("description", opt(trimmed(&b.description, 2000)?))); }
                if b.brand.is_some() { sets.push(("brand", opt(trimmed(&b.brand, 100)?))); }
                if let Some(cid) = &b.category_id { sets.push(("category_id", opt(cid.clone()))); }
                if b.pack_size.is_some() { sets.push(("pack_size", opt(trimmed(&b.pack_size, 60)?))); }
                if let Some(m) = b.mrp_paise { sets.push(("mrp_paise", int(m))); }
                if b.barcode.is_some() {
                    let bc = trimmed(&b.barcode, 48)?;
                    if let Some(code) = &bc
                        && let Some(other) = barcode_taken(tx, &ws, code, Some(&id))?
                    {
                        return Err(ApiError::Conflict(format!("barcode {code} is already on \"{other}\"")));
                    }
                    sets.push(("barcode", opt(bc)));
                }
                if b.other_names.is_some() { sets.push(("other_names", opt(other_names(&b.other_names)))); }
                if let Some(m) = b.min_stock_qty { sets.push(("min_stock_qty", int(m))); }
                if let Some(h) = b.hidden {
                    let now = now_ms();
                    sets.push(("hidden_at", if h { V::Integer(now) } else { V::Null }));
                    sets.push(("hidden_by", if h { V::Text(me.clone()) } else { V::Null }));
                }
                let mut sql = String::from("UPDATE product SET updated_at = ?1, updated_by = ?2, version = version + 1");
                let mut vals: Vec<V> = vec![V::Integer(now_ms()), V::Text(me.clone())];
                for (col, v) in &sets {
                    vals.push(v.clone());
                    sql.push_str(&format!(", {col} = ?{}", vals.len()));
                }
                vals.push(V::Text(ws.clone()));
                vals.push(V::Text(id.clone()));
                sql.push_str(&format!(" WHERE workspace_id = ?{} AND id = ?{}", vals.len() - 1, vals.len()));
                tx.execute(&sql, rusqlite::params_from_iter(vals))?;
                let changed: Vec<&str> = sets.iter().map(|(c, _)| *c).filter(|c| *c != "hidden_by").collect();
                ctx.audit(tx, "product.updated", "product", Some(&id), json!({ "changed": changed }))?;
                Ok::<_, ApiError>(())
            })?;
            Ok(Json(s.store.read(|c| load_product(c, &ws, &id, sees))?))
        })
        .await
}

// ---------- photos ----------

#[derive(Deserialize)]
pub struct ImageInput {
    mime: String,
    /// The photo, base64 (at most 1600 px on the long side).
    data: String,
    /// A small copy (about 400 px), base64.
    thumb: String,
}

fn looks_like(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/png" => bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "image/webp" => bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

pub async fn add_image(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<ImageInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "edit")?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let bytes = b64
        .decode(b.data.as_bytes())
        .map_err(|_| ApiError::BadRequest("the photo could not be read".into()))?;
    let thumb = b64
        .decode(b.thumb.as_bytes())
        .map_err(|_| ApiError::BadRequest("the photo could not be read".into()))?;
    if bytes.is_empty() || bytes.len() > MAX_IMAGE || thumb.is_empty() || thumb.len() > MAX_THUMB {
        return Err(ApiError::BadRequest("the photo must be under 3 MB".into()));
    }
    // The small copy is always made by the browser as a JPEG or WebP.
    let thumb_ok = looks_like("image/jpeg", &thumb)
        || looks_like("image/webp", &thumb)
        || looks_like("image/png", &thumb);
    if !looks_like(&b.mime, &bytes) || !thumb_ok {
        return Err(ApiError::BadRequest(
            "add a photo (JPEG, PNG or WebP)".into(),
        ));
    }
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let exists: bool = tx
                    .query_row("SELECT 1 FROM product WHERE id = ?1 AND workspace_id = ?2", params![id, ws], |_| Ok(true))
                    .optional()?
                    .unwrap_or(false);
                if !exists {
                    return Err(ApiError::NotFound);
                }
                let (n, last): (i64, i64) = tx.query_row(
                    "SELECT COUNT(*), IFNULL(MAX(sort), 0) FROM product_image WHERE product_id = ?1 AND removed_at IS NULL",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if n >= MAX_IMAGES {
                    return Err(ApiError::BadRequest(format!("a product can have up to {MAX_IMAGES} photos")));
                }
                let iid = new_id();
                tx.execute(
                    "INSERT INTO product_image (id, workspace_id, product_id, mime, size_bytes, sha256, bytes, thumb, sort, created_at, created_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![iid, ws, id, b.mime, bytes.len() as i64, hex::encode(Sha256::digest(&bytes)), bytes, thumb, last + 1, now_ms(), ctx.auth.user_id],
                )?;
                tx.execute("UPDATE product SET updated_at = ?2, version = version + 1 WHERE id = ?1", params![id, now_ms()])?;
                ctx.audit(tx, "product.photo_added", "product", Some(&id), json!({ "photo": iid, "size": bytes.len() }))?;
                Ok(Json(json!({ "photos": images(tx, &id)? })))
            })
        })
        .await
}

/// "remove" hides a photo (never deleted); "first" makes it the main photo.
pub async fn image_action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id, iid, action)): Path<(String, String, String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "edit")?;
    if action != "remove" && action != "first" {
        return Err(ApiError::NotFound);
    }
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = match action.as_str() {
                    "remove" => tx.execute(
                        "UPDATE product_image SET removed_at = ?4, removed_by = ?5
                         WHERE id = ?1 AND product_id = ?2 AND workspace_id = ?3 AND removed_at IS NULL",
                        params![iid, id, ws, now_ms(), me],
                    )?,
                    _ => tx.execute(
                        "UPDATE product_image SET sort = (SELECT IFNULL(MIN(sort), 0) - 1 FROM product_image WHERE product_id = ?2)
                         WHERE id = ?1 AND product_id = ?2 AND workspace_id = ?3 AND removed_at IS NULL",
                        params![iid, id, ws],
                    )?,
                };
                if n == 0 {
                    return Err(ApiError::NotFound);
                }
                tx.execute("UPDATE product SET updated_at = ?2, version = version + 1 WHERE id = ?1", params![id, now_ms()])?;
                ctx.audit(
                    tx,
                    if action == "remove" { "product.photo_removed" } else { "product.photo_made_main" },
                    "product",
                    Some(&id),
                    json!({ "photo": iid }),
                )?;
                Ok(Json(json!({ "photos": images(tx, &id)? })))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct ImageQuery {
    /// "thumb" for the small copy.
    size: Option<String>,
}

pub async fn get_image(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, iid)): Path<(String, String)>,
    Query(q): Query<ImageQuery>,
) -> ApiResult<impl IntoResponse> {
    ctx.require("inventory", "view")?;
    let ws = ctx.workspace_id.clone();
    let small = q.size.as_deref() == Some("thumb");
    let (mime, bytes) = state
        .db(move |s| {
            s.store.read(|c| {
                c.query_row(
                    &format!(
                        "SELECT mime, {} FROM product_image WHERE id = ?1 AND workspace_id = ?2",
                        if small { "thumb" } else { "bytes" }
                    ),
                    params![iid, ws],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?
                .ok_or(ApiError::NotFound)
            })
        })
        .await?;
    let mime = if small {
        if looks_like("image/webp", &bytes) {
            "image/webp"
        } else if looks_like("image/png", &bytes) {
            "image/png"
        } else {
            "image/jpeg"
        }
        .to_string()
    } else {
        mime
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "private, max-age=86400".into()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        ],
        bytes,
    ))
}

// ---------- lists, categories, alerts ----------

pub async fn product_lists(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let categories: Vec<Value> = c
                    .prepare(
                        "SELECT x.id, x.name, (SELECT COUNT(*) FROM product p WHERE p.category_id = x.id AND p.hidden_at IS NULL)
                         FROM product_category x WHERE x.workspace_id = ?1 AND x.archived_at IS NULL ORDER BY x.name COLLATE NOCASE",
                    )?
                    .query_map([&ws], |r| Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "products": r.get::<_, i64>(2)? })))?
                    .collect::<rusqlite::Result<_>>()?;
                let names = |sql: &str| -> rusqlite::Result<Vec<String>> {
                    c.prepare(sql)?.query_map([&ws], |r| r.get(0))?.collect()
                };
                Ok(Json(json!({
                    "categories": categories,
                    "brands": names("SELECT DISTINCT brand FROM product WHERE workspace_id = ?1 AND brand IS NOT NULL AND hidden_at IS NULL ORDER BY brand COLLATE NOCASE")?,
                    "groups": names("SELECT DISTINCT i.parent FROM tally_stock_item i WHERE i.workspace_id = ?1 AND i.deleted_in_tally = 0 AND i.parent IS NOT NULL AND i.parent <> '' AND i.parent <> 'Primary' ORDER BY i.parent COLLATE NOCASE")?,
                    "godowns": names("SELECT name FROM tally_master WHERE workspace_id = ?1 AND kind = 'godown' AND deleted_in_tally = 0 ORDER BY name COLLATE NOCASE")?,
                    "units": names("SELECT name FROM tally_unit WHERE workspace_id = ?1 AND deleted_in_tally = 0 ORDER BY name COLLATE NOCASE")?,
                })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct NameInput {
    name: String,
}

pub async fn create_category(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<NameInput>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "edit")?;
    let name = trimmed(&Some(b.name), 100)?
        .ok_or_else(|| ApiError::BadRequest("category name is required".into()))?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let found: Option<String> = tx
                    .query_row("SELECT id FROM product_category WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE", params![ws, name], |r| r.get(0))
                    .optional()?;
                if let Some(id) = found {
                    tx.execute("UPDATE product_category SET archived_at = NULL WHERE id = ?1", [&id])?;
                    return Ok(Json(json!({ "id": id, "name": name })));
                }
                let id = new_id();
                tx.execute(
                    "INSERT INTO product_category (id, workspace_id, name, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![id, ws, name, now_ms()],
                )?;
                ctx.audit(tx, "product.category_created", "product_category", Some(&id), json!({ "name": name }))?;
                Ok(Json(json!({ "id": id, "name": name })))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct AlertQuery {
    /// Days ahead for "near expiry" (default 60).
    days: Option<i64>,
}

/// Low stock, out of stock (only products with a minimum level set, so dead items stay quiet),
/// batches near expiry and expired batches still in stock.
pub async fn stock_alerts(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<AlertQuery>,
) -> ApiResult<Json<Value>> {
    ctx.require("inventory", "view")?;
    let sees = Sees::of(&ctx);
    let days = q.days.unwrap_or(NEAR_EXPIRY_DAYS).clamp(1, 730);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let today = books::india_today(now_ms());
                let soon = books::add_days(&today, days).unwrap_or_else(|| today.clone());
                let low: Vec<Value> = c
                    .prepare(&format!(
                        "SELECT {COLS} {FROM} WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL AND p.min_stock_qty IS NOT NULL
                           AND i.guid IS NOT NULL AND i.closing_qty < p.min_stock_qty
                         ORDER BY (i.closing_qty <= 0) DESC, (CAST(i.closing_qty AS REAL) / MAX(p.min_stock_qty, 1)), p.name COLLATE NOCASE LIMIT 500"
                    ))?
                    .query_map([&ws], |r| product_json(r, sees))?
                    .collect::<rusqlite::Result<_>>()?;
                let expiry: Vec<Value> = c
                    .prepare(
                        "SELECT g.item, g.godown, g.batch, g.closing_qty, g.closing_paise, g.expiry, p.id, COALESCE(i.unit, p.unit)
                         FROM tally_godown_stock g
                         LEFT JOIN tally_stock_item i ON i.workspace_id = g.workspace_id AND i.name = g.item AND i.deleted_in_tally = 0
                         LEFT JOIN product p ON p.workspace_id = g.workspace_id AND p.tally_item_guid = i.guid
                         WHERE g.workspace_id = ?1 AND g.expiry IS NOT NULL AND g.closing_qty > 0 AND g.expiry <= ?2 AND IFNULL(p.hidden_at, 0) = 0
                         ORDER BY g.expiry, g.item COLLATE NOCASE LIMIT 500",
                    )?
                    .query_map(params![ws, soon], |r| {
                        let exp: String = r.get(5)?;
                        let mut v = json!({
                            "item": r.get::<_, String>(0)?, "godown": r.get::<_, String>(1)?,
                            "batch": Some(r.get::<_, String>(2)?).filter(|b| !b.is_empty()),
                            "qty": r.get::<_, i64>(3)?, "expiry": exp, "product_id": r.get::<_, Option<String>>(6)?,
                            "unit": r.get::<_, Option<String>>(7)?,
                            "days_left": books::days_between(&today, &exp),
                        });
                        if sees.cost {
                            v["value_paise"] = json!(r.get::<_, i64>(4)?);
                        }
                        Ok(v)
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let link = load_link(c, &ws)?;
                Ok::<_, ApiError>(json!({
                    "low": low,
                    "expiry": expiry,
                    "days": days,
                    "today": today,
                    "godown_status": godown_status(c, &ws)?,
                    "freshness": freshness(link.as_ref(), now_ms()),
                }))
            })?))
        })
        .await
}

/// Products for the top search box.
pub fn search(c: &Connection, ws: &str, term: &str) -> rusqlite::Result<Vec<Value>> {
    c.prepare(
        "SELECT p.id, p.name, COALESCE(i.unit, p.unit), i.closing_qty, p.barcode, p.tally_item_guid IS NULL
         FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
         WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL
           AND (p.name LIKE ?2 OR IFNULL(p.other_names, '') LIKE ?2 OR IFNULL(p.barcode, '') = ?3 OR IFNULL(p.brand, '') LIKE ?2)
         ORDER BY (p.name LIKE ?4) DESC, p.name COLLATE NOCASE LIMIT 6",
    )?
    .query_map(params![ws, format!("%{term}%"), term, format!("{term}%")], |r| {
        Ok(json!({
            "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "unit": r.get::<_, Option<String>>(2)?,
            "qty": r.get::<_, Option<i64>>(3)?, "barcode": r.get::<_, Option<String>>(4)?, "not_in_tally": r.get::<_, bool>(5)?,
        }))
    })?
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_states() {
        assert_eq!(stock_state(None, Some(5)), "none");
        assert_eq!(stock_state(Some(0), None), "out");
        assert_eq!(stock_state(Some(-2000), Some(1000)), "out");
        assert_eq!(stock_state(Some(4000), Some(5000)), "low");
        assert_eq!(stock_state(Some(5000), Some(5000)), "ok");
        assert_eq!(stock_state(Some(1), None), "ok");
    }

    #[test]
    fn photo_signatures() {
        assert!(looks_like("image/jpeg", &[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(looks_like("image/png", b"\x89PNG\r\n"));
        assert!(looks_like("image/webp", b"RIFF\0\0\0\0WEBPVP8 "));
        assert!(!looks_like("image/png", &[0xFF, 0xD8, 0xFF]));
        assert!(!looks_like("application/pdf", b"%PDF"));
    }
}
