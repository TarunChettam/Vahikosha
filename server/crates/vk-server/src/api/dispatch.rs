//! Dispatch: goods leaving the warehouse against confirmed orders, kept in Vahikosha only.
//!
//! Tarun's answers (4 Dec 2026), binding here:
//! - Nothing in this module writes to Tally. Ever.
//! - Dispatch is allowed before the Tally invoice exists. Every dispatch whose order part has no
//!   confirmed (and still live) Tally invoice link says so, until a link is confirmed.
//! - Delivery is a status with a date, an optional received-by name and a note. No signature, no
//!   location capture.
//! - No Driver role. Warehouse Staff (dispatch view/create/edit, Branch scope), Owner and
//!   Administrator (all), Accountant (view, export). A salesperson sees dispatch status on the
//!   order page only (sales.view), never the Dispatch screens.
//!
//! A dispatch belongs to one business (the order part's business) and one part of a confirmed
//! order. Several dispatches per part are allowed. Permissions are checked per business, with the
//! scope applied to the part's party as everywhere else. Dispatches and lines are never deleted:
//! a planned or packed dispatch is cancelled, a dispatched one may come back undelivered. Both
//! free the quantity again. Only a planned dispatch may have its lines replaced; the old lines go
//! to the audit log first.
//!
//! Quantities are thousandths of the unit; freight is paise.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use super::companies::{Company, companies};
use super::followups::client_id;
use super::sales::{self, Stock, fy_of};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::ws::WsCtx;

pub const STATUSES: &[&str] = &["planned", "packed", "dispatched", "delivered", "cancelled", "returned_undelivered"];
const MAX_LINES: usize = 500;
const MAX_QTY: i64 = 1_000_000_000_000;
const MAX_FREIGHT: i64 = 10_000_000_000;
const MAX_LIST: usize = 500;
const MAX_PICK_IDS: usize = 100;
/// Ready to dispatch lists at most this many order parts (oldest orders first).
const MAX_READY: usize = 500;
/// A planned date may be at most this many days before or after today.
const MAX_PLAN_DAYS: i64 = 365;
/// Audit detail keys that are safe to show anyone who can see the dispatch.
const SAFE_KEYS: &[&str] = &[
    "label", "order", "status", "reason", "note", "lines", "lines_replaced", "changed", "old", "new", "planned_date", "dispatch_date", "delivered_on",
    "received_by", "lr_no", "vehicle_no",
];
/// Kept in the audit log but never shown in a dispatch's history.
const HIDDEN_FIELDS: &[&str] = &["freight_paise", "freight_paid_by"];
/// Words that are routes under /dispatch/, so never a dispatch's ID.
const RESERVED_IDS: &[&str] = &["picklist", "transporters", "ready"];

pub fn label(fy: &str, number: i64) -> String {
    format!("DS/{fy}/{number:04}")
}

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

/// A planned date within a year either way of today.
fn planned_window(d: &str) -> ApiResult<()> {
    let gap = books::days_between(&books::india_today(now_ms()), d).unwrap_or(i64::MAX);
    if gap.abs() > MAX_PLAN_DAYS {
        return Err(ApiError::BadRequest(format!("the planned date must be within {MAX_PLAN_DAYS} days of today")));
    }
    Ok(())
}

fn not_future(d: &str, what: &str) -> ApiResult<()> {
    if d > books::india_today(now_ms()).as_str() {
        return Err(ApiError::BadRequest(format!("the {what} cannot be in the future")));
    }
    Ok(())
}

/// Quantity in thousandths as people read it: 2500 -> "2.5".
fn qty_text(q: i64) -> String {
    if q % 1000 == 0 {
        (q / 1000).to_string()
    } else {
        let s = format!("{}.{:03}", q / 1000, (q % 1000).abs());
        s.trim_end_matches('0').to_string()
    }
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

// ---------- who may do what, per company ----------

struct Access {
    me: String,
    org: String,
    cos: Vec<Company>,
}

impl Access {
    fn load(c: &Connection, ctx: &WsCtx) -> ApiResult<Access> {
        let (org, cos) = companies(c, ctx)?;
        Ok(Access { me: ctx.auth.user_id.clone(), org, cos })
    }

    fn co(&self, ws: &str) -> Option<&Company> {
        self.cos.iter().find(|c| c.ctx.workspace_id == ws)
    }

    fn has(&self, ws: &str, module: &str, action: &str) -> bool {
        self.co(ws).is_some_and(|c| c.ctx.perms.allows(module, action))
    }

    /// dispatch.view in at least one business: the Dispatch screens are open to this person.
    fn any_view(&self) -> bool {
        self.cos.iter().any(|co| co.ctx.perms.allows("dispatch", "view"))
    }

    /// May this person do `module.action` for this party in this business (scope included)?
    fn allows(&self, c: &Connection, ws: &str, party: &str, module: &str, action: &str) -> rusqlite::Result<bool> {
        let Some(co) = self.co(ws) else { return Ok(false) };
        match co.ctx.perms.scope(module, action) {
            Some(s) => PartyScope::new(&co.ctx, s).allows_party(c, ws, party),
            None => Ok(false),
        }
    }

    /// SQL condition on a dispatch `ds` joined to its party `p`: dispatch.<action> in its
    /// business, for that party.
    fn vis_sql(&self, action: &str) -> String {
        let ors: Vec<String> = self
            .cos
            .iter()
            .filter(|co| safe_id(&co.ctx.workspace_id))
            .filter_map(|co| {
                co.ctx
                    .perms
                    .scope("dispatch", action)
                    .map(|s| format!("(ds.workspace_id = '{}' AND {})", co.ctx.workspace_id, PartyScope::new(&co.ctx, s).sql()))
            })
            .collect();
        if ors.is_empty() { "0".into() } else { format!("({})", ors.join(" OR ")) }
    }

    fn company(&self, ws: &str) -> Value {
        json!({ "id": ws, "name": self.co(ws).map(|c| c.name.clone()) })
    }

    /// Writes are audited in the business the dispatch belongs to.
    fn audit(&self, c: &Connection, ws: &str, action: &str, entity_type: &str, id: &str, detail: Value) -> ApiResult<()> {
        let co = self.co(ws).ok_or(ApiError::NotFound)?;
        co.ctx.audit(c, action, entity_type, Some(id), detail)
    }
}

// ---------- order parts, their lines and what is left to dispatch ----------

#[derive(Debug, Clone)]
struct PartInfo {
    id: String,
    doc_id: String,
    ws: String,
    party_id: String,
    party_name: String,
    doc_kind: String,
    doc_status: String,
    doc_label: String,
    doc_date: String,
    salesperson_id: Option<String>,
}

fn load_part(c: &Connection, org: &str, part_id: &str) -> rusqlite::Result<Option<PartInfo>> {
    c.query_row(
        "SELECT pt.id, pt.doc_id, pt.workspace_id, pt.party_id, p.name, d.kind, d.status, d.fy, d.number, d.revision, d.doc_date, d.salesperson_id
         FROM sales_doc_part pt JOIN party p ON p.id = pt.party_id JOIN sales_doc d ON d.id = pt.doc_id
         WHERE pt.id = ?1 AND d.organisation_id = ?2",
        params![part_id, org],
        part_row,
    )
    .optional()
}

fn part_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PartInfo> {
    let kind: String = r.get(5)?;
    let fy: String = r.get(7)?;
    let doc_label = sales::label(&kind, &fy, r.get(8)?, r.get(9)?);
    Ok(PartInfo {
        id: r.get(0)?,
        doc_id: r.get(1)?,
        ws: r.get(2)?,
        party_id: r.get(3)?,
        party_name: r.get(4)?,
        doc_kind: kind,
        doc_status: r.get(6)?,
        doc_label,
        doc_date: r.get(10)?,
        salesperson_id: r.get(11)?,
    })
}

#[derive(Debug, Clone)]
struct PLine {
    id: String,
    line_no: i64,
    product_id: String,
    product_name: String,
    item: Option<String>,
    closing: Option<i64>,
    unit: Option<String>,
    qty: i64,
    free_qty: i64,
}

impl PLine {
    fn ordered(&self) -> i64 {
        self.qty + self.free_qty
    }
    fn product(&self) -> Value {
        json!({ "id": self.product_id, "name": self.product_name, "tally_item": self.item })
    }
}

fn part_lines(c: &Connection, part_id: &str) -> rusqlite::Result<Vec<PLine>> {
    c.prepare(
        "SELECT l.id, l.line_no, l.product_id, pr.name, i.name, i.closing_qty, l.unit, l.qty, l.free_qty
         FROM sales_line l JOIN product pr ON pr.id = l.product_id
         LEFT JOIN tally_stock_item i ON i.workspace_id = pr.workspace_id AND i.guid = pr.tally_item_guid AND i.deleted_in_tally = 0
         WHERE l.part_id = ?1 ORDER BY l.line_no",
    )?
    .query_map([part_id], |r| {
        Ok(PLine {
            id: r.get(0)?,
            line_no: r.get(1)?,
            product_id: r.get(2)?,
            product_name: r.get(3)?,
            item: r.get(4)?,
            closing: r.get(5)?,
            unit: r.get(6)?,
            qty: r.get(7)?,
            free_qty: r.get(8)?,
        })
    })?
    .collect()
}

/// Quantity per sales line on a part's dispatches, by stage.
#[derive(Debug, Clone, Copy, Default)]
pub struct Qtys {
    /// On planned or packed dispatches.
    pub planned: i64,
    /// Dispatched or delivered (left the warehouse and not come back).
    pub dispatched: i64,
    pub delivered: i64,
}

impl Qtys {
    fn held(&self) -> i64 {
        self.planned + self.dispatched
    }
}

/// What the part's dispatches hold per line, leaving one dispatch out (when it is being changed).
fn line_qtys(c: &Connection, part_id: &str, except: Option<&str>) -> rusqlite::Result<HashMap<String, Qtys>> {
    let rows: Vec<(String, String, i64)> = c
        .prepare(
            "SELECT dl.sales_line_id, ds.status, SUM(dl.qty) FROM dispatch_line dl JOIN dispatch ds ON ds.id = dl.dispatch_id
             WHERE ds.part_id = ?1 AND ds.id <> ?2 GROUP BY dl.sales_line_id, ds.status",
        )?
        .query_map(params![part_id, except.unwrap_or("")], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out: HashMap<String, Qtys> = HashMap::new();
    for (line, status, q) in rows {
        add_held(out.entry(line).or_default(), &status, q);
    }
    Ok(out)
}

/// Add a dispatch line's quantity to its stage (cancelled and returned hold nothing).
fn add_held(e: &mut Qtys, status: &str, q: i64) {
    match status {
        "planned" | "packed" => e.planned += q,
        "dispatched" => e.dispatched += q,
        "delivered" => {
            e.dispatched += q;
            e.delivered += q;
        }
        _ => {}
    }
}

/// Confirmed links to Tally invoices still live in Tally (not cancelled, not deleted): whether
/// one exists, and their numbers. The same rule as the order's `tally_invoice_made`.
fn tally_invoice(c: &Connection, part_id: &str) -> rusqlite::Result<(bool, Vec<String>)> {
    let rows: Vec<Option<String>> = c
        .prepare(
            "SELECT v.number FROM sales_voucher_link k
             JOIN tally_voucher v ON v.workspace_id = k.workspace_id AND v.guid = k.voucher_guid AND v.deleted_in_tally = 0 AND v.is_cancelled = 0
             WHERE k.part_id = ?1 AND k.status = 'confirmed' ORDER BY v.vdate, k.decided_at",
        )?
        .query_map([part_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let made = !rows.is_empty();
    Ok((made, rows.into_iter().flatten().collect()))
}

fn tally_invoice_json(c: &Connection, part_id: &str) -> rusqlite::Result<Value> {
    let (made, numbers) = tally_invoice(c, part_id)?;
    Ok(json!({ "made": made, "numbers": numbers }))
}

/// The party's address, as the default "ship to".
fn party_address(c: &Connection, party: &str) -> rusqlite::Result<Option<String>> {
    let (a, city, pin): (Option<String>, Option<String>, Option<String>) =
        c.query_row("SELECT address, city, pincode FROM party WHERE id = ?1", [party], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(join_address(a, city, pin))
}

fn join_address(a: Option<String>, city: Option<String>, pin: Option<String>) -> Option<String> {
    let bits: Vec<String> = [a, city, pin].into_iter().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    (!bits.is_empty()).then(|| bits.join(", "))
}

// ---------- reading dispatches ----------

#[derive(Debug, Clone)]
struct Ds {
    id: String,
    org: String,
    ws: String,
    part_id: String,
    doc_id: String,
    fy: String,
    number: i64,
    status: String,
    planned_date: Option<String>,
    dispatch_date: Option<String>,
    transporter_id: Option<String>,
    transporter_name: Option<String>,
    vehicle_no: Option<String>,
    lr_no: Option<String>,
    lr_date: Option<String>,
    freight_paise: Option<i64>,
    freight_paid_by: Option<String>,
    packages: Option<i64>,
    weight_note: Option<String>,
    ship_to: Option<String>,
    notes: Option<String>,
    delivered_on: Option<String>,
    received_by: Option<String>,
    delivery_note: Option<String>,
    cancel_reason: Option<String>,
    cancelled_by: Option<String>,
    cancelled_at: Option<i64>,
    created_at: i64,
    created_by: String,
    updated_at: i64,
    updated_by: Option<String>,
    version: i64,
    part: PartInfo,
}

impl Ds {
    fn label(&self) -> String {
        label(&self.fy, self.number)
    }
    fn open(&self) -> bool {
        matches!(self.status.as_str(), "planned" | "packed")
    }
}

const DS_SELECT: &str = "SELECT ds.id, ds.organisation_id, ds.workspace_id, ds.part_id, ds.doc_id, ds.fy, ds.number, ds.status, ds.planned_date,
    ds.dispatch_date, ds.transporter_id, t.name, ds.vehicle_no, ds.lr_no, ds.lr_date, ds.freight_paise, ds.freight_paid_by, ds.packages,
    ds.weight_note, ds.ship_to, ds.notes, ds.delivered_on, ds.received_by, ds.delivery_note, ds.cancel_reason, ds.cancelled_by, ds.cancelled_at,
    ds.created_at, ds.created_by, ds.updated_at, ds.updated_by, ds.version,
    pt.id, pt.doc_id, pt.workspace_id, pt.party_id, p.name, d.kind, d.status, d.fy, d.number, d.revision, d.doc_date, d.salesperson_id
    FROM dispatch ds JOIN sales_doc_part pt ON pt.id = ds.part_id JOIN party p ON p.id = pt.party_id JOIN sales_doc d ON d.id = ds.doc_id
    LEFT JOIN transporter t ON t.id = ds.transporter_id";

fn ds_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Ds> {
    let kind: String = r.get(37)?;
    let dfy: String = r.get(39)?;
    Ok(Ds {
        id: r.get(0)?,
        org: r.get(1)?,
        ws: r.get(2)?,
        part_id: r.get(3)?,
        doc_id: r.get(4)?,
        fy: r.get(5)?,
        number: r.get(6)?,
        status: r.get(7)?,
        planned_date: r.get(8)?,
        dispatch_date: r.get(9)?,
        transporter_id: r.get(10)?,
        transporter_name: r.get(11)?,
        vehicle_no: r.get(12)?,
        lr_no: r.get(13)?,
        lr_date: r.get(14)?,
        freight_paise: r.get(15)?,
        freight_paid_by: r.get(16)?,
        packages: r.get(17)?,
        weight_note: r.get(18)?,
        ship_to: r.get(19)?,
        notes: r.get(20)?,
        delivered_on: r.get(21)?,
        received_by: r.get(22)?,
        delivery_note: r.get(23)?,
        cancel_reason: r.get(24)?,
        cancelled_by: r.get(25)?,
        cancelled_at: r.get(26)?,
        created_at: r.get(27)?,
        created_by: r.get(28)?,
        updated_at: r.get(29)?,
        updated_by: r.get(30)?,
        version: r.get(31)?,
        part: PartInfo {
            id: r.get(32)?,
            doc_id: r.get(33)?,
            ws: r.get(34)?,
            party_id: r.get(35)?,
            party_name: r.get(36)?,
            doc_label: sales::label(&kind, &dfy, r.get(40)?, r.get(41)?),
            doc_kind: kind,
            doc_status: r.get(38)?,
            doc_date: r.get(42)?,
            salesperson_id: r.get(43)?,
        },
    })
}

fn load_ds(c: &Connection, id: &str) -> rusqlite::Result<Option<Ds>> {
    c.query_row(&format!("{DS_SELECT} WHERE ds.id = ?1"), [id], ds_row).optional()
}

/// The dispatch, if this person has dispatch.view for its party in its business.
fn visible(c: &Connection, acc: &Access, id: &str) -> ApiResult<Ds> {
    let d = load_ds(c, id)?.filter(|d| d.org == acc.org).ok_or(ApiError::NotFound)?;
    if !acc.allows(c, &d.ws, &d.part.party_id, "dispatch", "view")? {
        return Err(ApiError::NotFound);
    }
    Ok(d)
}

/// Phase 5d: files on a dispatch of this business. Seeing: dispatch.view for its party. Adding:
/// dispatch.create or dispatch.edit for its party; never on a cancelled dispatch.
pub fn attachment_access(c: &Connection, ctx: &WsCtx, id: &str) -> ApiResult<super::attachments::TargetAccess> {
    let ws = &ctx.workspace_id;
    let d = load_ds(c, id)?.filter(|d| &d.ws == ws).ok_or(ApiError::NotFound)?;
    let allows = |action: &str| -> rusqlite::Result<bool> {
        match ctx.perms.scope("dispatch", action) {
            Some(s) => PartyScope::new(ctx, s).allows_party(c, ws, &d.part.party_id),
            None => Ok(false),
        }
    };
    if !allows("view")? {
        return Err(ApiError::NotFound);
    }
    let add = (allows("create")? || allows("edit")?) && d.status != "cancelled";
    Ok(super::attachments::TargetAccess::new(add))
}

fn transporter_ref(d: &Ds) -> Value {
    match &d.transporter_id {
        Some(id) => json!({ "id": id, "name": d.transporter_name }),
        None => Value::Null,
    }
}

fn lines_count(c: &Connection, id: &str) -> rusqlite::Result<i64> {
    c.query_row("SELECT COUNT(*) FROM dispatch_line WHERE dispatch_id = ?1", [id], |r| r.get(0))
}

/// The row a list shows.
fn row_json(c: &Connection, acc: &Access, d: &Ds) -> ApiResult<Value> {
    let (made, numbers) = tally_invoice(c, &d.part_id)?;
    Ok(json!({
        "id": d.id,
        "label": d.label(),
        "status": d.status,
        "planned_date": d.planned_date,
        "dispatch_date": d.dispatch_date,
        "delivered_on": d.delivered_on,
        "company": acc.company(&d.ws),
        "party": { "id": d.part.party_id, "name": d.part.party_name },
        "order": { "id": d.doc_id, "label": d.part.doc_label, "status": d.part.doc_status },
        "part_id": d.part_id,
        "transporter": transporter_ref(d),
        "vehicle_no": d.vehicle_no,
        "lr_no": d.lr_no,
        "lines_count": lines_count(c, &d.id)?,
        "tally_invoice_made": made,
        "tally_invoice_numbers": numbers,
        "version": d.version,
    }))
}

/// History from the audit log: plain keys only (no old line snapshots).
fn history_json(c: &Connection, id: &str) -> rusqlite::Result<Vec<Value>> {
    let rows: Vec<(String, i64, Option<String>, String)> = c
        .prepare(
            "SELECT a.action, a.at, u.display_name, a.detail FROM audit_log a LEFT JOIN app_user u ON u.id = a.actor_user_id
             WHERE a.entity_type = 'dispatch' AND a.entity_id = ?1 ORDER BY a.seq",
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
                    let mut v = v.clone();
                    // Old and new values: freight stays in the audit log only.
                    if let Value::Object(m) = &mut v {
                        m.retain(|f, _| !HIDDEN_FIELDS.contains(&f.as_str()));
                    }
                    if let Value::Array(items) = &mut v {
                        for it in items.iter_mut() {
                            if let Value::String(f) = it
                                && HIDDEN_FIELDS.contains(&f.as_str())
                            {
                                *it = Value::String("freight".into());
                            }
                        }
                    }
                    safe.insert((*k).to_string(), v);
                }
            }
            json!({ "action": action, "at": at, "by": by, "detail": safe })
        })
        .collect())
}

fn can_json(c: &Connection, acc: &Access, d: &Ds) -> rusqlite::Result<Value> {
    let edit = acc.allows(c, &d.ws, &d.part.party_id, "dispatch", "edit")?;
    let order_live = d.part.doc_status != "cancelled";
    let s = d.status.as_str();
    Ok(json!({
        "edit": edit && d.open(),
        "edit_lines": edit && s == "planned" && d.part.doc_status == "confirmed",
        "pack": edit && s == "planned" && order_live,
        "dispatch": edit && d.open() && order_live,
        "deliver": edit && s == "dispatched",
        "return": edit && s == "dispatched",
        "cancel": edit && d.open(),
    }))
}

fn detail_json(c: &Connection, acc: &Access, d: &Ds) -> ApiResult<Value> {
    let mut v = row_json(c, acc, d)?;
    let lines = part_lines(c, &d.part_id)?;
    let elsewhere = line_qtys(c, &d.part_id, Some(&d.id))?;
    let mine: HashMap<String, (String, i64)> = c
        .prepare("SELECT sales_line_id, id, qty FROM dispatch_line WHERE dispatch_id = ?1")?
        .query_map([&d.id], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, String>(1)?, r.get::<_, i64>(2)?))))?
        .collect::<rusqlite::Result<_>>()?;
    let mut stock = Stock::new(&d.org);
    let mut this_lines = Vec::new();
    let mut all = Vec::new();
    for l in &lines {
        let other = elsewhere.get(&l.id).copied().unwrap_or_default();
        let this = mine.get(&l.id).map(|x| x.1).unwrap_or(0);
        let available = (l.ordered() - other.held()).max(0);
        let free = stock.free(c, &d.ws, &l.product_id, l.closing)?;
        let row = json!({
            "sales_line_id": l.id,
            "line_no": l.line_no,
            "product": l.product(),
            "unit": l.unit,
            "ordered_qty": l.ordered(),
            "qty": l.qty,
            "free_qty": l.free_qty,
            "elsewhere_qty": other.held(),
            "this_qty": this,
            "available_qty": available,
            "free_stock": free,
        });
        if let Some((id, _)) = mine.get(&l.id) {
            let mut r = row.clone();
            r["id"] = json!(id);
            this_lines.push(r);
        }
        all.push(row);
    }
    v["fy"] = json!(d.fy);
    v["number"] = json!(d.number);
    v["lr_date"] = json!(d.lr_date);
    v["freight_paise"] = json!(d.freight_paise);
    v["freight_paid_by"] = json!(d.freight_paid_by);
    v["packages"] = json!(d.packages);
    v["weight_note"] = json!(d.weight_note);
    v["ship_to"] = json!(d.ship_to);
    v["notes"] = json!(d.notes);
    v["received_by"] = json!(d.received_by);
    v["delivery_note"] = json!(d.delivery_note);
    v["cancel_reason"] = json!(d.cancel_reason);
    v["cancelled_by"] = person(c, d.cancelled_by.as_deref())?;
    v["cancelled_at"] = json!(d.cancelled_at);
    v["created_by"] = person(c, Some(&d.created_by))?;
    v["created_at"] = json!(d.created_at);
    v["updated_by"] = person(c, d.updated_by.as_deref())?;
    v["updated_at"] = json!(d.updated_at);
    v["order"]["doc_date"] = json!(d.part.doc_date);
    v["salesperson"] = person(c, d.part.salesperson_id.as_deref())?;
    v["tally_invoice"] = tally_invoice_json(c, &d.part_id)?;
    v["lines"] = json!(this_lines);
    v["part_lines"] = json!(all);
    v["history"] = json!(history_json(c, &d.id)?);
    v["can"] = can_json(c, acc, d)?;
    // Phase 5d: active files, or null without attachments.view in its business.
    v["attachments_count"] =
        if acc.has(&d.ws, "attachments", "view") { json!(super::attachments::count(c, &d.ws, "dispatch", &d.id)?) } else { Value::Null };
    Ok(v)
}

fn full(c: &Connection, acc: &Access, id: &str) -> ApiResult<Value> {
    let d = visible(c, acc, id)?;
    detail_json(c, acc, &d)
}

// ---------- for the order page (sales.rs) ----------

pub fn progress_of(want: i64, got: i64) -> &'static str {
    if got == 0 {
        "not_dispatched"
    } else if got >= want {
        "dispatched"
    } else {
        "partly_dispatched"
    }
}

/// Ordered (plus free) and dispatched-or-delivered quantity per order part, for many parts in one
/// grouped query. The order page adds up only the parts its viewer may see, so the progress of
/// an order (not_dispatched, partly_dispatched, dispatched) never reveals hidden parts. A part
/// with no lines is left out.
pub fn part_totals(c: &Connection, part_ids: &[String]) -> rusqlite::Result<HashMap<String, (i64, i64)>> {
    if part_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let marks = (1..=part_ids.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",");
    let sql = format!(
        "WITH want AS (SELECT part_id, SUM(qty + free_qty) AS w FROM sales_line WHERE part_id IN ({marks}) GROUP BY part_id),
              got AS (SELECT ds.part_id, SUM(dl.qty) AS g FROM dispatch_line dl JOIN dispatch ds ON ds.id = dl.dispatch_id
                      WHERE ds.part_id IN ({marks}) AND ds.status IN ('dispatched', 'delivered') GROUP BY ds.part_id)
         SELECT want.part_id, want.w, IFNULL(got.g, 0) FROM want LEFT JOIN got ON got.part_id = want.part_id"
    );
    c.prepare(&sql)?
        .query_map(rusqlite::params_from_iter(part_ids.iter()), |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?
        .collect()
}

/// Why an order may not be cancelled because of its dispatches: goods delivered (close it
/// instead), or dispatches still planned, packed or on the way.
pub fn blocks_cancel(c: &Connection, doc_id: &str) -> rusqlite::Result<Option<&'static str>> {
    let (delivered, active): (bool, bool) = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM dispatch WHERE doc_id = ?1 AND status = 'delivered'),
                EXISTS (SELECT 1 FROM dispatch WHERE doc_id = ?1 AND status IN ('planned', 'packed', 'dispatched'))",
        [doc_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(if delivered {
        Some("Goods were delivered; close the order instead")
    } else if active {
        Some("Cancel or finish its dispatches first")
    } else {
        None
    })
}

/// A part's dispatch status as the order page shows it to sales.view holders: per line what is
/// planned, dispatched and delivered, and the dispatches (freight only with prices.view).
pub fn part_json(c: &Connection, part_id: &str, ordered: &[(String, i64)], priced: bool, can_plan: bool) -> rusqlite::Result<Value> {
    let q = line_qtys(c, part_id, None)?;
    let lines: Vec<Value> = ordered
        .iter()
        .map(|(id, want)| {
            let x = q.get(id).copied().unwrap_or_default();
            json!({
                "line_id": id, "planned_qty": x.planned, "dispatched_qty": x.dispatched, "delivered_qty": x.delivered,
                "remaining_qty": (want - x.held()).max(0),
            })
        })
        .collect();
    let left = lines.iter().any(|l| l["remaining_qty"].as_i64().unwrap_or(0) > 0);
    let dispatches: Vec<Value> = c
        .prepare(
            "SELECT ds.id, ds.fy, ds.number, ds.status, ds.planned_date, ds.dispatch_date, ds.delivered_on, ds.transporter_id, t.name, ds.vehicle_no,
                    ds.lr_no, ds.freight_paise, ds.freight_paid_by
             FROM dispatch ds LEFT JOIN transporter t ON t.id = ds.transporter_id WHERE ds.part_id = ?1 ORDER BY ds.fy, ds.number",
        )?
        .query_map([part_id], |r| {
            let tid: Option<String> = r.get(7)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "label": label(&r.get::<_, String>(1)?, r.get(2)?),
                "status": r.get::<_, String>(3)?,
                "planned_date": r.get::<_, Option<String>>(4)?,
                "dispatch_date": r.get::<_, Option<String>>(5)?,
                "delivered_on": r.get::<_, Option<String>>(6)?,
                "transporter": match tid { Some(id) => json!({ "id": id, "name": r.get::<_, Option<String>>(8)? }), None => Value::Null },
                "vehicle_no": r.get::<_, Option<String>>(9)?,
                "lr_no": r.get::<_, Option<String>>(10)?,
                "freight_paise": if priced { json!(r.get::<_, Option<i64>>(11)?) } else { Value::Null },
                "freight_paid_by": if priced { json!(r.get::<_, Option<String>>(12)?) } else { Value::Null },
            }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(json!({ "lines": lines, "dispatches": dispatches, "can_plan": can_plan && left }))
}

// ---------- transporters ----------

fn transporter_json(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let archived_at: Option<i64> = r.get(6)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "workspace_id": r.get::<_, String>(1)?,
        "name": r.get::<_, String>(2)?,
        "phone": r.get::<_, Option<String>>(3)?,
        "gstin": r.get::<_, Option<String>>(4)?,
        "vehicles_note": r.get::<_, Option<String>>(5)?,
        "archived": archived_at.is_some(),
        "archived_at": archived_at,
        "created_at": r.get::<_, i64>(7)?,
    }))
}

const T_COLS: &str = "id, workspace_id, name, phone, gstin, vehicles_note, archived_at, created_at";

fn one_transporter(c: &Connection, id: &str) -> rusqlite::Result<Option<Value>> {
    c.query_row(&format!("SELECT {T_COLS} FROM transporter WHERE id = ?1"), [id], transporter_json).optional()
}

#[derive(Deserialize, Default)]
pub struct TransporterQuery {
    workspace_id: Option<String>,
    archived: Option<String>,
}

pub async fn list_transporters(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<TransporterQuery>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let ws = q.workspace_id.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| ctx.workspace_id.clone());
                if acc.co(&ws).is_none() {
                    return Err(ApiError::NotFound);
                }
                if !acc.has(&ws, "dispatch", "view") {
                    return Err(ApiError::Forbidden);
                }
                let with_archived = matches!(q.archived.as_deref(), Some("1" | "true" | "yes"));
                let rows: Vec<Value> = c
                    .prepare(&format!(
                        "SELECT {T_COLS} FROM transporter WHERE workspace_id = ?1 AND (?2 OR archived_at IS NULL) ORDER BY archived_at IS NOT NULL, name COLLATE NOCASE"
                    ))?
                    .query_map(params![ws, with_archived], transporter_json)?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(Json(json!({ "transporters": rows, "can_edit": acc.has(&ws, "dispatch", "edit") })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct TransporterInput {
    workspace_id: Option<String>,
    name: Option<String>,
    phone: Option<String>,
    gstin: Option<String>,
    vehicles_note: Option<String>,
}

fn clean_gstin(v: &Option<String>) -> ApiResult<Option<String>> {
    match v.as_deref().map(|s| s.trim().to_ascii_uppercase()).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(g) if g.len() == 15 && g.bytes().all(|b| b.is_ascii_alphanumeric()) => Ok(Some(g)),
        Some(_) => Err(ApiError::BadRequest("a GSTIN has 15 letters and digits".into())),
    }
}

pub async fn create_transporter(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<TransporterInput>) -> ApiResult<Json<Value>> {
    let name = text(&b.name, 120)?.ok_or_else(|| ApiError::BadRequest("give the transporter's name".into()))?;
    let phone = text(&b.phone, 30)?;
    let gstin = clean_gstin(&b.gstin)?;
    let note = text(&b.vehicles_note, 500)?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let ws = b.workspace_id.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| ctx.workspace_id.clone());
                if acc.co(&ws).is_none() {
                    return Err(ApiError::NotFound);
                }
                if !acc.has(&ws, "dispatch", "edit") {
                    return Err(ApiError::Forbidden);
                }
                let taken: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM transporter WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND archived_at IS NULL)",
                    params![ws, name],
                    |r| r.get(0),
                )?;
                if taken {
                    return Err(ApiError::Conflict(format!("{name} is already a transporter here")));
                }
                let id = new_id();
                tx.execute(
                    "INSERT INTO transporter (id, workspace_id, name, phone, gstin, vehicles_note, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![id, ws, name, phone, gstin, note, now_ms(), acc.me],
                )?;
                acc.audit(tx, &ws, "transporter.created", "transporter", &id, json!({ "name": name }))?;
                Ok(Json(one_transporter(tx, &id)?.ok_or(ApiError::NotFound)?))
            })
        })
        .await
}

pub async fn archive_transporter(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let row: Option<(String, String, Option<i64>)> = tx
                    .query_row("SELECT workspace_id, name, archived_at FROM transporter WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()?;
                let (ws, name, archived) = row.ok_or(ApiError::NotFound)?;
                if !acc.has(&ws, "dispatch", "view") {
                    return Err(ApiError::NotFound);
                }
                if !acc.has(&ws, "dispatch", "edit") {
                    return Err(ApiError::Forbidden);
                }
                if archived.is_some() {
                    return Err(ApiError::Conflict(format!("{name} is already archived")));
                }
                tx.execute("UPDATE transporter SET archived_at = ?2, archived_by = ?3 WHERE id = ?1", params![id, now_ms(), acc.me])?;
                acc.audit(tx, &ws, "transporter.archived", "transporter", &id, json!({ "name": name }))?;
                Ok(Json(one_transporter(tx, &id)?.ok_or(ApiError::NotFound)?))
            })
        })
        .await
}

/// A live transporter of this business, for a dispatch.
fn check_transporter(c: &Connection, ws: &str, id: &str) -> ApiResult<()> {
    let ok: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM transporter WHERE id = ?1 AND workspace_id = ?2 AND archived_at IS NULL)",
        params![id, ws],
        |r| r.get(0),
    )?;
    if !ok {
        return Err(ApiError::BadRequest("choose a transporter of this company that is not archived".into()));
    }
    Ok(())
}

// ---------- ready to dispatch ----------

#[derive(Deserialize, Default)]
pub struct ReadyQuery {
    q: Option<String>,
    workspace_id: Option<String>,
    invoiced: Option<String>,
}

/// Lines of confirmed orders still to be dispatched, grouped by order part, across the
/// businesses where this person has dispatch.view (scope applied to the party).
pub async fn ready(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<ReadyQuery>) -> ApiResult<Json<Value>> {
    let invoiced = match q.invoiced.as_deref().unwrap_or("") {
        "" | "all" => None,
        "yes" => Some(true),
        "no" => Some(false),
        _ => return Err(ApiError::BadRequest("invoiced is yes or no".into())),
    };
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                if !acc.any_view() {
                    return Err(ApiError::Forbidden);
                }
                let needle = q.q.as_deref().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty());
                let mut stock = Stock::new(&acc.org);
                let mut out = Vec::new();
                for co in &acc.cos {
                    let ws = &co.ctx.workspace_id;
                    if q.workspace_id.as_deref().is_some_and(|w| !w.is_empty() && w != ws) {
                        continue;
                    }
                    let Some(scope) = co.ctx.perms.scope("dispatch", "view") else { continue };
                    let view = PartyScope::new(&co.ctx, scope).sql();
                    let create = co.ctx.perms.scope("dispatch", "create").map(|s| PartyScope::new(&co.ctx, s).sql()).unwrap_or_else(|| "0".into());
                    // The parts of confirmed orders this person may see here; ?1 business, ?2 organisation.
                    let joins = "FROM sales_doc_part pt JOIN party p ON p.id = pt.party_id JOIN sales_doc d ON d.id = pt.doc_id";
                    let filter = format!("pt.workspace_id = ?1 AND d.organisation_id = ?2 AND d.kind = 'order' AND d.status = 'confirmed' AND {view}");
                    let parts_where = format!("{joins} WHERE {filter}");
                    let args = params![ws, acc.org];
                    let parts: Vec<(PartInfo, Option<String>, Option<String>, bool)> = c
                        .prepare(&format!(
                            "SELECT pt.id, pt.doc_id, pt.workspace_id, pt.party_id, p.name, d.kind, d.status, d.fy, d.number, d.revision, d.doc_date,
                                    d.salesperson_id, u.display_name, p.address, p.city, p.pincode, {create}
                             {joins} LEFT JOIN app_user u ON u.id = d.salesperson_id WHERE {filter} ORDER BY d.doc_date, d.fy, d.number"
                        ))?
                        .query_map(args, |r| Ok((part_row(r)?, r.get(12)?, join_address(r.get(13)?, r.get(14)?, r.get(15)?), r.get(16)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    if parts.is_empty() {
                        continue;
                    }
                    // Lines, what dispatches hold, and live invoice links of all those parts: one query each.
                    let mut lines: HashMap<String, Vec<PLine>> = HashMap::new();
                    c.prepare(&format!(
                        "SELECT l.part_id, l.id, l.line_no, l.product_id, pr.name, i.name, i.closing_qty, l.unit, l.qty, l.free_qty
                         FROM sales_line l JOIN product pr ON pr.id = l.product_id
                         LEFT JOIN tally_stock_item i ON i.workspace_id = pr.workspace_id AND i.guid = pr.tally_item_guid AND i.deleted_in_tally = 0
                         WHERE l.part_id IN (SELECT pt.id {parts_where}) ORDER BY l.line_no"
                    ))?
                    .query_map(args, |r| {
                        Ok((r.get::<_, String>(0)?, PLine {
                            id: r.get(1)?, line_no: r.get(2)?, product_id: r.get(3)?, product_name: r.get(4)?, item: r.get(5)?,
                            closing: r.get(6)?, unit: r.get(7)?, qty: r.get(8)?, free_qty: r.get(9)?,
                        }))
                    })?
                    .try_for_each(|x| x.map(|(p, l)| lines.entry(p).or_default().push(l)))?;
                    let mut held: HashMap<String, Qtys> = HashMap::new();
                    c.prepare(&format!(
                        "SELECT dl.sales_line_id, ds.status, SUM(dl.qty) FROM dispatch_line dl JOIN dispatch ds ON ds.id = dl.dispatch_id
                         WHERE ds.part_id IN (SELECT pt.id {parts_where}) GROUP BY dl.sales_line_id, ds.status"
                    ))?
                    .query_map(args, |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
                    .try_for_each(|x| x.map(|(line, status, n)| add_held(held.entry(line).or_default(), &status, n)))?;
                    let mut invoices: HashMap<String, Vec<Option<String>>> = HashMap::new();
                    c.prepare(&format!(
                        "SELECT k.part_id, v.number FROM sales_voucher_link k
                         JOIN tally_voucher v ON v.workspace_id = k.workspace_id AND v.guid = k.voucher_guid AND v.deleted_in_tally = 0 AND v.is_cancelled = 0
                         WHERE k.status = 'confirmed' AND k.part_id IN (SELECT pt.id {parts_where}) ORDER BY v.vdate, k.decided_at"
                    ))?
                    .query_map(args, |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?
                    .try_for_each(|x| x.map(|(p, n)| invoices.entry(p).or_default().push(n)))?;

                    for (p, sp_name, ship_to, can_create) in parts {
                        if let Some(t) = &needle
                            && !p.party_name.to_lowercase().contains(t.as_str())
                            && !p.doc_label.to_lowercase().contains(t.as_str())
                        {
                            continue;
                        }
                        let inv = invoices.remove(&p.id);
                        let made = inv.is_some();
                        if invoiced.is_some_and(|want| want != made) {
                            continue;
                        }
                        let mut rows = Vec::new();
                        for l in lines.remove(&p.id).unwrap_or_default() {
                            let x = held.get(&l.id).copied().unwrap_or_default();
                            let left = l.ordered() - x.held();
                            if left <= 0 {
                                continue;
                            }
                            rows.push(json!({
                                "sales_line_id": l.id,
                                "line_no": l.line_no,
                                "product": l.product(),
                                "unit": l.unit,
                                "ordered_qty": l.ordered(),
                                "qty": l.qty,
                                "free_qty": l.free_qty,
                                "planned_qty": x.planned,
                                "dispatched_qty": x.dispatched,
                                "remaining_qty": left,
                                "free_stock": stock.free(c, ws, &l.product_id, l.closing)?,
                            }));
                        }
                        if rows.is_empty() {
                            continue;
                        }
                        out.push(json!({
                            "part_id": p.id,
                            "order": { "id": p.doc_id, "label": p.doc_label, "doc_date": p.doc_date },
                            "company": { "id": ws, "name": co.name },
                            "party": { "id": p.party_id, "name": p.party_name },
                            "salesperson": p.salesperson_id.as_ref().map(|id| json!({ "id": id, "name": sp_name })),
                            "ship_to": ship_to,
                            "tally_invoice_made": made,
                            "tally_invoice_numbers": inv.unwrap_or_default().into_iter().flatten().collect::<Vec<_>>(),
                            "can_create": can_create,
                            "lines": rows,
                        }));
                    }
                }
                out.sort_by(|a, b| {
                    a["order"]["doc_date"].as_str().cmp(&b["order"]["doc_date"].as_str()).then(a["order"]["label"].as_str().cmp(&b["order"]["label"].as_str()))
                });
                let truncated = out.len() > MAX_READY;
                out.truncate(MAX_READY);
                let can_create = acc.cos.iter().any(|co| co.ctx.perms.allows("dispatch", "create"));
                Ok(Json(json!({ "parts": out, "truncated": truncated, "can_create": can_create })))
            })
        })
        .await
}

// ---------- list and detail ----------

#[derive(Deserialize, Default)]
pub struct ListQuery {
    status: Option<String>,
    from: Option<String>,
    to: Option<String>,
    q: Option<String>,
    workspace_id: Option<String>,
}

/// What a search on the dispatch list means.
#[derive(Debug, PartialEq)]
enum Search {
    /// DS/26-27/0012: that dispatch.
    Dispatch(String, i64),
    /// SO/26-27/0012: dispatches of that order.
    Order(String, i64),
    /// 12: a dispatch or order with that number, or text containing it (LIKE pattern).
    Number(i64, String),
    /// Party name, LR or vehicle number containing it (LIKE pattern, escaped).
    Text(String),
}

fn like_pattern(t: &str) -> String {
    let esc = t.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{esc}%")
}

fn parse_search(q: &str) -> Search {
    let t = q.trim();
    let number = |s: &str| (!s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<i64>().ok()).flatten();
    let fy = |s: &str| s.len() == 5 && s.as_bytes()[2] == b'-' && s.bytes().enumerate().all(|(i, b)| i == 2 || b.is_ascii_digit());
    let bits: Vec<&str> = t.split('/').collect();
    if let [kind, y, n] = bits.as_slice()
        && fy(y)
        && let Some(n) = number(n)
    {
        if kind.eq_ignore_ascii_case("DS") {
            return Search::Dispatch(y.to_string(), n);
        }
        if kind.eq_ignore_ascii_case("SO") {
            return Search::Order(y.to_string(), n);
        }
    }
    match number(t) {
        Some(n) => Search::Number(n, like_pattern(t)),
        None => Search::Text(like_pattern(t)),
    }
}

pub async fn list(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let from = date_opt(&q.from)?;
    let to = date_opt(&q.to)?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                if !acc.any_view() {
                    return Err(ApiError::Forbidden);
                }
                let mut cond = vec![format!("ds.organisation_id = ?1 AND {}", acc.vis_sql("view"))];
                let mut args: Vec<String> = vec![acc.org.clone()];
                let mut arg = |v: String, cond: &mut Vec<String>, sql: &str| {
                    args.push(v);
                    cond.push(sql.replace('?', &format!("?{}", args.len())));
                };
                match q.status.as_deref().unwrap_or("") {
                    "" | "all" => {}
                    "active" => cond.push("ds.status IN ('planned', 'packed', 'dispatched')".into()),
                    s if STATUSES.contains(&s) => arg(s.into(), &mut cond, "ds.status = ?"),
                    _ => return Err(ApiError::BadRequest("unknown status".into())),
                }
                if let Some(f) = from.clone() {
                    arg(f, &mut cond, "COALESCE(ds.dispatch_date, ds.planned_date) >= ?");
                }
                if let Some(t) = to.clone() {
                    arg(t, &mut cond, "COALESCE(ds.dispatch_date, ds.planned_date) <= ?");
                }
                if let Some(w) = q.workspace_id.clone().filter(|w| !w.is_empty()) {
                    arg(w, &mut cond, "ds.workspace_id = ?");
                }
                // Every `?` in one call becomes the same parameter.
                const TEXT: &str = "p.name LIKE ? ESCAPE '\\' OR ds.lr_no LIKE ? ESCAPE '\\' OR ds.vehicle_no LIKE ? ESCAPE '\\'";
                match q.q.as_deref().map(parse_search) {
                    None => {}
                    Some(Search::Dispatch(fy, n)) => arg(fy, &mut cond, &format!("(ds.fy = ? AND ds.number = {n})")),
                    Some(Search::Order(fy, n)) => arg(fy, &mut cond, &format!("(d.kind = 'order' AND d.fy = ? AND d.number = {n})")),
                    Some(Search::Number(n, like)) => arg(like, &mut cond, &format!("(ds.number = {n} OR d.number = {n} OR {TEXT})")),
                    Some(Search::Text(like)) => arg(like, &mut cond, &format!("({TEXT})")),
                }
                let sql = format!(
                    "{DS_SELECT} WHERE {} ORDER BY COALESCE(ds.dispatch_date, ds.planned_date) DESC, ds.created_at DESC LIMIT {MAX_LIST}",
                    cond.join(" AND ")
                );
                let rows: Vec<Ds> = c.prepare(&sql)?.query_map(rusqlite::params_from_iter(args.iter()), ds_row)?.collect::<rusqlite::Result<_>>()?;
                let mut out = Vec::new();
                for d in &rows {
                    out.push(row_json(c, &acc, d)?);
                }
                let can_create = acc.cos.iter().any(|co| co.ctx.perms.allows("dispatch", "create"));
                Ok(Json(json!({ "dispatches": out, "can_create": can_create })))
            })
        })
        .await
}

pub async fn get(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                Ok(Json(full(c, &acc, &id)?))
            })
        })
        .await
}

// ---------- writing ----------

#[derive(Deserialize, Clone)]
pub struct LineIn {
    sales_line_id: String,
    qty: i64,
}

/// Lines for a dispatch of this part: each a line of the part, once, with a quantity no more
/// than what is still to be dispatched (ordered plus free, less other live dispatches).
fn clean_lines(c: &Connection, part_id: &str, except: Option<&str>, lines: &[LineIn]) -> ApiResult<Vec<(String, i64)>> {
    if lines.is_empty() {
        return Err(ApiError::BadRequest("choose at least one line to dispatch".into()));
    }
    if lines.len() > MAX_LINES {
        return Err(ApiError::BadRequest(format!("a dispatch holds at most {MAX_LINES} lines")));
    }
    let part = part_lines(c, part_id)?;
    let held = line_qtys(c, part_id, except)?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for l in lines {
        if !seen.insert(l.sales_line_id.as_str()) {
            return Err(ApiError::BadRequest("a line can appear only once in a dispatch".into()));
        }
        let Some(pl) = part.iter().find(|p| p.id == l.sales_line_id) else {
            return Err(ApiError::BadRequest("that line is not on this order part".into()));
        };
        if l.qty <= 0 || l.qty > MAX_QTY {
            return Err(ApiError::BadRequest(format!("enter a quantity above zero for {}", pl.product_name)));
        }
        let left = pl.ordered() - held.get(&pl.id).copied().unwrap_or_default().held();
        if l.qty > left {
            return Err(ApiError::BadRequest(format!(
                "only {} {}of {} is left to dispatch",
                qty_text(left.max(0)),
                pl.unit.as_deref().map(|u| format!("{u} ")).unwrap_or_default(),
                pl.product_name
            )));
        }
        out.push((pl.id.clone(), l.qty));
    }
    Ok(out)
}

fn insert_lines(tx: &Transaction<'_>, id: &str, lines: &[(String, i64)]) -> rusqlite::Result<()> {
    for (line, qty) in lines {
        tx.execute("INSERT INTO dispatch_line (id, dispatch_id, sales_line_id, qty) VALUES (?1, ?2, ?3, ?4)", params![new_id(), id, line, qty])?;
    }
    Ok(())
}

fn next_number(c: &Connection, org: &str, fy: &str) -> rusqlite::Result<i64> {
    c.query_row("SELECT IFNULL(MAX(number), 0) + 1 FROM dispatch WHERE organisation_id = ?1 AND fy = ?2", params![org, fy], |r| r.get(0))
}

#[derive(Deserialize)]
pub struct CreateInput {
    id: Option<String>,
    part_id: String,
    planned_date: Option<String>,
    #[serde(default)]
    lines: Vec<LineIn>,
    transporter_id: Option<String>,
    vehicle_no: Option<String>,
    ship_to: Option<String>,
    notes: Option<String>,
}

/// The lines a dispatch was created with, from its audit entry, sorted.
fn created_lines(c: &Connection, id: &str) -> rusqlite::Result<Vec<(String, i64)>> {
    let detail: Option<String> = c
        .query_row(
            "SELECT detail FROM audit_log WHERE entity_type = 'dispatch' AND entity_id = ?1 AND action = 'dispatch.created' ORDER BY seq LIMIT 1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let v: Value = detail.and_then(|d| serde_json::from_str(&d).ok()).unwrap_or(Value::Null);
    let mut out: Vec<(String, i64)> = v["lines"]
        .as_array()
        .map(|a| a.iter().filter_map(|l| Some((l["sales_line_id"].as_str()?.to_string(), l["qty"].as_i64()?))).collect())
        .unwrap_or_default();
    out.sort();
    Ok(out)
}

fn sorted_lines(lines: &[LineIn]) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = lines.iter().map(|l| (l.sales_line_id.clone(), l.qty)).collect();
    out.sort();
    out
}

pub async fn create(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<CreateInput>) -> ApiResult<Json<Value>> {
    let id = client_id(&b.id)?;
    if RESERVED_IDS.iter().any(|w| id.eq_ignore_ascii_case(w)) {
        return Err(ApiError::BadRequest("the ID made on this device is not valid".into()));
    }
    let planned = date_opt(&b.planned_date)?;
    let vehicle = text(&b.vehicle_no, 30)?;
    let ship_to = text(&b.ship_to, 500)?;
    let notes = text(&b.notes, 2000)?;
    if b.part_id.is_empty() || b.part_id.len() > 64 {
        return Err(ApiError::NotFound);
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                // The part and the right to dispatch it come first, so an ID says nothing to
                // someone who could not create this dispatch anyway.
                let p = load_part(tx, &acc.org, &b.part_id)?.ok_or(ApiError::NotFound)?;
                if !acc.allows(tx, &p.ws, &p.party_id, "dispatch", "view")? {
                    return Err(ApiError::NotFound);
                }
                if !acc.allows(tx, &p.ws, &p.party_id, "dispatch", "create")? {
                    return Err(ApiError::Forbidden);
                }
                // Sent again by a device that did not hear the answer: the same dispatch, once,
                // to the person who made it, for the same part and lines. Anything else is refused.
                let found: Option<(String, String, String)> = tx
                    .query_row("SELECT created_by, organisation_id, part_id FROM dispatch WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()?;
                if let Some((owner, org, part)) = found {
                    if owner == acc.me && org == acc.org && part == p.id && created_lines(tx, &id)? == sorted_lines(&b.lines)
                        && let Ok(v) = full(tx, &acc, &id)
                    {
                        return Ok(Json(v));
                    }
                    return Err(ApiError::Conflict("this ID is already used".into()));
                }
                if p.doc_kind != "order" || p.doc_status != "confirmed" {
                    return Err(ApiError::Conflict(format!("only a confirmed order can be dispatched; this {} is {}", p.doc_kind, p.doc_status)));
                }
                let lines = clean_lines(tx, &p.id, None, &b.lines)?;
                let transporter = b.transporter_id.clone().filter(|t| !t.is_empty());
                if let Some(t) = &transporter {
                    check_transporter(tx, &p.ws, t)?;
                }
                let now = now_ms();
                let today = books::india_today(now);
                let planned = planned.unwrap_or_else(|| today.clone());
                planned_window(&planned)?;
                let fy = fy_of(&today).unwrap_or_default();
                let number = next_number(tx, &acc.org, &fy)?;
                let ship_to = match ship_to {
                    Some(s) => Some(s),
                    None => party_address(tx, &p.party_id)?,
                };
                tx.execute(
                    "INSERT INTO dispatch (id, organisation_id, workspace_id, part_id, doc_id, fy, number, status, planned_date, transporter_id, vehicle_no,
                        ship_to, notes, created_at, created_by, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'planned', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?13, ?14)",
                    params![id, acc.org, p.ws, p.id, p.doc_id, fy, number, planned, transporter, vehicle, ship_to, notes, now, acc.me],
                )?;
                insert_lines(tx, &id, &lines)?;
                acc.audit(tx, &p.ws, "dispatch.created", "dispatch", &id, json!({
                    "label": label(&fy, number), "order": p.doc_label, "doc_id": p.doc_id, "part_id": p.id, "status": "planned",
                    "planned_date": planned, "ship_to": ship_to, "transporter_id": transporter, "vehicle_no": vehicle,
                    "lines": lines.iter().map(|(l, q)| json!({ "sales_line_id": l, "qty": q })).collect::<Vec<_>>(),
                }))?;
                Ok(Json(full(tx, &acc, &id)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct PatchInput {
    version: Option<i64>,
    #[serde(default, deserialize_with = "double")]
    planned_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    dispatch_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    transporter_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    vehicle_no: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    lr_no: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    lr_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    freight_paise: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double")]
    freight_paid_by: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    packages: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double")]
    weight_note: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    ship_to: Option<Option<String>>,
    #[serde(default, deserialize_with = "double")]
    notes: Option<Option<String>>,
    lines: Option<Vec<LineIn>>,
}

/// The shipping details a PATCH or the "dispatch" action may change.
#[derive(Debug, Clone)]
struct Shipping {
    planned_date: Option<String>,
    dispatch_date: Option<String>,
    transporter_id: Option<String>,
    vehicle_no: Option<String>,
    lr_no: Option<String>,
    lr_date: Option<String>,
    freight_paise: Option<i64>,
    freight_paid_by: Option<String>,
    packages: Option<i64>,
    weight_note: Option<String>,
    ship_to: Option<String>,
    notes: Option<String>,
}

impl Shipping {
    fn of(d: &Ds) -> Shipping {
        Shipping {
            planned_date: d.planned_date.clone(),
            dispatch_date: d.dispatch_date.clone(),
            transporter_id: d.transporter_id.clone(),
            vehicle_no: d.vehicle_no.clone(),
            lr_no: d.lr_no.clone(),
            lr_date: d.lr_date.clone(),
            freight_paise: d.freight_paise,
            freight_paid_by: d.freight_paid_by.clone(),
            packages: d.packages,
            weight_note: d.weight_note.clone(),
            ship_to: d.ship_to.clone(),
            notes: d.notes.clone(),
        }
    }

    /// Names of the fields that differ (for the audit log; values of freight are not repeated).
    fn changed(&self, old: &Shipping) -> Vec<&'static str> {
        let mut out = Vec::new();
        macro_rules! cmp {
            ($($f:ident),*) => { $( if self.$f != old.$f { out.push(stringify!($f)); } )* };
        }
        cmp!(planned_date, dispatch_date, transporter_id, vehicle_no, lr_no, lr_date, freight_paise, freight_paid_by, packages, weight_note, ship_to, notes);
        out
    }

    /// Old and new values of the fields that differ, for the audit log. Freight is recorded here
    /// too; the history shown to viewers leaves it out.
    fn diff(&self, old: &Shipping) -> (Value, Value) {
        let (mut was, mut now) = (serde_json::Map::new(), serde_json::Map::new());
        macro_rules! cmp {
            ($($f:ident),*) => { $( if self.$f != old.$f {
                was.insert(stringify!($f).into(), json!(old.$f));
                now.insert(stringify!($f).into(), json!(self.$f));
            } )* };
        }
        cmp!(planned_date, dispatch_date, transporter_id, vehicle_no, lr_no, lr_date, freight_paise, freight_paid_by, packages, weight_note, ship_to, notes);
        (Value::Object(was), Value::Object(now))
    }

    /// Put the changes (names, old and new values) into an audit detail.
    fn record(&self, old: &Shipping, detail: &mut Value) {
        let (was, now) = self.diff(old);
        detail["changed"] = json!(self.changed(old));
        detail["old"] = was;
        detail["new"] = now;
    }

    fn validate(&self, c: &Connection, ws: &str, old_transporter: Option<&str>) -> ApiResult<()> {
        if let Some(f) = self.freight_paise
            && !(0..=MAX_FREIGHT).contains(&f)
        {
            return Err(ApiError::BadRequest("freight must be zero or more".into()));
        }
        if let Some(p) = self.packages
            && !(1..=1_000_000).contains(&p)
        {
            return Err(ApiError::BadRequest("packages must be one or more".into()));
        }
        if let Some(by) = &self.freight_paid_by
            && !matches!(by.as_str(), "us" | "party")
        {
            return Err(ApiError::BadRequest("freight is paid by us or the party".into()));
        }
        if let Some(t) = &self.transporter_id
            && Some(t.as_str()) != old_transporter
        {
            check_transporter(c, ws, t)?;
        }
        if let Some(d) = &self.dispatch_date {
            not_future(d, "dispatch date")?;
        }

        Ok(())
    }

    fn save(&self, tx: &Transaction<'_>, id: &str, me: &str, now: i64) -> rusqlite::Result<()> {
        tx.execute(
            "UPDATE dispatch SET planned_date = ?2, dispatch_date = ?3, transporter_id = ?4, vehicle_no = ?5, lr_no = ?6, lr_date = ?7, freight_paise = ?8,
                freight_paid_by = ?9, packages = ?10, weight_note = ?11, ship_to = ?12, notes = ?13, updated_at = ?14, updated_by = ?15,
                version = version + 1
             WHERE id = ?1",
            params![
                id, self.planned_date, self.dispatch_date, self.transporter_id, self.vehicle_no, self.lr_no, self.lr_date, self.freight_paise,
                self.freight_paid_by, self.packages, self.weight_note, self.ship_to, self.notes, now, me
            ],
        )?;
        Ok(())
    }
}

fn set_text(slot: &mut Option<String>, v: &Option<Option<String>>, max: usize) -> ApiResult<()> {
    if let Some(v) = v {
        *slot = text(v, max)?;
    }
    Ok(())
}

fn set_date(slot: &mut Option<String>, v: &Option<Option<String>>) -> ApiResult<()> {
    if let Some(v) = v {
        *slot = date_opt(v)?;
    }
    Ok(())
}

fn check_version(given: Option<i64>, d: &Ds) -> ApiResult<()> {
    match given {
        None => Err(ApiError::BadRequest("send the version you are changing".into())),
        Some(v) if v != d.version => Err(ApiError::Conflict("someone else changed this dispatch. Open it again to see the latest.".into())),
        _ => Ok(()),
    }
}

pub async fn update(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>, Json(b): Json<PatchInput>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let d = visible(tx, &acc, &id)?;
                if !acc.allows(tx, &d.ws, &d.part.party_id, "dispatch", "edit")? {
                    return Err(ApiError::Forbidden);
                }
                check_version(b.version, &d)?;
                if !d.open() {
                    return Err(ApiError::Conflict(format!("this dispatch is {} and can no longer be changed", d.status)));
                }
                // Only the "dispatch" action sets the dispatch date.
                if b.dispatch_date.is_some() {
                    return Err(ApiError::BadRequest("the dispatch date is set when the goods go out".into()));
                }
                let old = Shipping::of(&d);
                let mut new = old.clone();
                set_date(&mut new.planned_date, &b.planned_date)?;
                if let Some(t) = &b.transporter_id {
                    new.transporter_id = t.clone().filter(|t| !t.is_empty());
                }
                set_text(&mut new.vehicle_no, &b.vehicle_no, 30)?;
                set_text(&mut new.lr_no, &b.lr_no, 50)?;
                set_date(&mut new.lr_date, &b.lr_date)?;
                if let Some(f) = b.freight_paise {
                    new.freight_paise = f;
                }
                if let Some(f) = &b.freight_paid_by {
                    new.freight_paid_by = f.clone().filter(|f| !f.is_empty());
                }
                if let Some(p) = b.packages {
                    new.packages = p;
                }
                set_text(&mut new.weight_note, &b.weight_note, 100)?;
                set_text(&mut new.ship_to, &b.ship_to, 500)?;
                set_text(&mut new.notes, &b.notes, 2000)?;
                new.validate(tx, &d.ws, d.transporter_id.as_deref())?;
                if new.planned_date != old.planned_date
                    && let Some(p) = &new.planned_date
                {
                    planned_window(p)?;
                }
                let now = now_ms();
                let mut detail = json!({ "label": d.label(), "lines_replaced": b.lines.is_some() });
                new.record(&old, &mut detail);
                if let Some(lines_in) = &b.lines {
                    if d.status != "planned" {
                        return Err(ApiError::Conflict("lines can change only while the dispatch is planned".into()));
                    }
                    if d.part.doc_status != "confirmed" {
                        return Err(ApiError::Conflict(format!("the order is {}; its dispatch lines can no longer change", d.part.doc_status)));
                    }
                    let lines = clean_lines(tx, &d.part_id, Some(&d.id), lines_in)?;
                    // The lines being replaced, kept in the audit log (not shown to viewers).
                    let old_lines: Vec<Value> = tx
                        .prepare("SELECT id, sales_line_id, qty FROM dispatch_line WHERE dispatch_id = ?1")?
                        .query_map([&d.id], |r| Ok(json!({ "id": r.get::<_, String>(0)?, "sales_line_id": r.get::<_, String>(1)?, "qty": r.get::<_, i64>(2)? })))?
                        .collect::<rusqlite::Result<_>>()?;
                    detail["old_lines"] = json!(old_lines);
                    detail["new_lines"] = json!(lines.iter().map(|(l, q)| json!({ "sales_line_id": l, "qty": q })).collect::<Vec<_>>());
                    tx.execute("DELETE FROM dispatch_line WHERE dispatch_id = ?1", [&d.id])?;
                    insert_lines(tx, &d.id, &lines)?;
                }
                new.save(tx, &d.id, &acc.me, now)?;
                acc.audit(tx, &d.ws, "dispatch.changed", "dispatch", &d.id, detail)?;
                Ok(Json(full(tx, &acc, &d.id)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct ActionInput {
    version: Option<i64>,
    dispatch_date: Option<String>,
    transporter_id: Option<String>,
    vehicle_no: Option<String>,
    lr_no: Option<String>,
    lr_date: Option<String>,
    freight_paise: Option<i64>,
    freight_paid_by: Option<String>,
    packages: Option<i64>,
    weight_note: Option<String>,
    delivered_on: Option<String>,
    received_by: Option<String>,
    note: Option<String>,
    reason: Option<String>,
}

/// pack | dispatch | deliver | return | cancel
pub async fn action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id, action)): Path<(String, String, String)>,
    body: Option<Json<ActionInput>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    if !matches!(action.as_str(), "pack" | "dispatch" | "deliver" | "return" | "cancel") {
        return Err(ApiError::NotFound);
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let d = visible(tx, &acc, &id)?;
                if !acc.allows(tx, &d.ws, &d.part.party_id, "dispatch", "edit")? {
                    return Err(ApiError::Forbidden);
                }
                check_version(b.version, &d)?;
                let now = now_ms();
                let me = acc.me.clone();
                let st = d.status.as_str();
                let refuse = |what: &str| ApiError::Conflict(format!("a {st} dispatch cannot be {what}"));
                let order_live = || -> ApiResult<()> {
                    if d.part.doc_status == "cancelled" {
                        return Err(ApiError::Conflict("the order was cancelled; cancel this dispatch instead".into()));
                    }
                    Ok(())
                };
                let mut detail = json!({ "label": d.label(), "order": d.part.doc_label, "part_id": d.part_id });
                let verb = match action.as_str() {
                    "pack" => {
                        if st != "planned" {
                            return Err(refuse("packed"));
                        }
                        order_live()?;
                        tx.execute(
                            "UPDATE dispatch SET status = 'packed', updated_at = ?2, updated_by = ?3, version = version + 1 WHERE id = ?1",
                            params![d.id, now, me],
                        )?;
                        "packed"
                    }
                    "dispatch" => {
                        // Packing is optional: planned or packed may go out.
                        if !d.open() {
                            return Err(refuse("dispatched"));
                        }
                        order_live()?;
                        let date = date_opt(&b.dispatch_date)?.ok_or_else(|| ApiError::BadRequest("give the dispatch date".into()))?;
                        let old = Shipping::of(&d);
                        let mut new = old.clone();
                        new.dispatch_date = Some(date.clone());
                        if let Some(t) = b.transporter_id.clone().filter(|t| !t.is_empty()) {
                            new.transporter_id = Some(t);
                        }
                        if b.vehicle_no.is_some() {
                            new.vehicle_no = text(&b.vehicle_no, 30)?;
                        }
                        if b.lr_no.is_some() {
                            new.lr_no = text(&b.lr_no, 50)?;
                        }
                        if b.lr_date.is_some() {
                            new.lr_date = date_opt(&b.lr_date)?;
                        }
                        if b.freight_paise.is_some() {
                            new.freight_paise = b.freight_paise;
                        }
                        if b.freight_paid_by.is_some() {
                            new.freight_paid_by = b.freight_paid_by.clone().filter(|f| !f.is_empty());
                        }
                        if b.packages.is_some() {
                            new.packages = b.packages;
                        }
                        if b.weight_note.is_some() {
                            new.weight_note = text(&b.weight_note, 100)?;
                        }
                        let note = text(&b.note, 500)?;
                        if let Some(n) = &note {
                            // "Own vehicle" and similar go on the dispatch's notes.
                            new.notes = Some(match &old.notes {
                                Some(o) => format!("{o}\n{n}"),
                                None => n.clone(),
                            });
                        }
                        new.validate(tx, &d.ws, d.transporter_id.as_deref())?;
                        new.save(tx, &d.id, &me, now)?;
                        tx.execute("UPDATE dispatch SET status = 'dispatched' WHERE id = ?1", [&d.id])?;
                        detail["dispatch_date"] = json!(date);
                        detail["lr_no"] = json!(new.lr_no);
                        detail["vehicle_no"] = json!(new.vehicle_no);
                        detail["note"] = json!(note);
                        new.record(&old, &mut detail);
                        "dispatched"
                    }
                    "deliver" => {
                        if st != "dispatched" {
                            return Err(refuse("delivered"));
                        }
                        let on = date_opt(&b.delivered_on)?.ok_or_else(|| ApiError::BadRequest("give the delivery date".into()))?;
                        not_future(&on, "delivery date")?;
                        if d.dispatch_date.as_deref().is_some_and(|dd| on.as_str() < dd) {
                            return Err(ApiError::BadRequest("the delivery date cannot be before the dispatch date".into()));
                        }
                        let by = text(&b.received_by, 120)?;
                        let note = text(&b.note, 500)?;
                        tx.execute(
                            "UPDATE dispatch SET status = 'delivered', delivered_on = ?2, received_by = ?3, delivery_note = ?4, updated_at = ?5, updated_by = ?6,
                                version = version + 1 WHERE id = ?1",
                            params![d.id, on, by, note, now, me],
                        )?;
                        detail["delivered_on"] = json!(on);
                        detail["received_by"] = json!(by);
                        detail["note"] = json!(note);
                        "delivered"
                    }
                    "return" | "cancel" => {
                        let ok = if action == "return" { st == "dispatched" } else { d.open() };
                        if !ok {
                            return Err(refuse(if action == "return" { "returned" } else { "cancelled" }));
                        }
                        let reason = text(&b.reason, 300)?.ok_or_else(|| ApiError::BadRequest("say why".into()))?;
                        let status = if action == "return" { "returned_undelivered" } else { "cancelled" };
                        tx.execute(
                            "UPDATE dispatch SET status = ?2, cancel_reason = ?3, cancelled_by = ?4, cancelled_at = ?5, updated_at = ?5, updated_by = ?4,
                                version = version + 1 WHERE id = ?1",
                            params![d.id, status, reason, me, now],
                        )?;
                        detail["reason"] = json!(reason);
                        if action == "return" { "returned" } else { "cancelled" }
                    }
                    _ => return Err(ApiError::NotFound),
                };
                let status: String = tx.query_row("SELECT status FROM dispatch WHERE id = ?1", [&d.id], |r| r.get(0))?;
                detail["status"] = json!(status);
                acc.audit(tx, &d.ws, &format!("dispatch.{verb}"), "dispatch", &d.id, detail)?;
                Ok(Json(full(tx, &acc, &d.id)?))
            })
        })
        .await
}

// ---------- pick lists ----------

#[derive(Deserialize, Default)]
pub struct PickQuery {
    date: Option<String>,
    ids: Option<String>,
    workspace_id: Option<String>,
}

/// What to pick: per dispatch, its lines with the Tally stock item and free stock, and the same
/// added up per company and product. For a date (planned and packed dispatches planned that
/// day) or for chosen dispatches.
pub async fn picklist(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<PickQuery>) -> ApiResult<Json<Value>> {
    let date = date_opt(&q.date)?;
    let mut seen = HashSet::new();
    let ids: Vec<String> =
        q.ids.as_deref().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty() && seen.insert(*s)).map(String::from).collect();
    if date.is_none() && ids.is_empty() {
        return Err(ApiError::BadRequest("choose a date or the dispatches".into()));
    }
    if ids.len() > MAX_PICK_IDS || ids.iter().any(|i| !safe_id(i)) {
        return Err(ApiError::BadRequest(format!("choose at most {MAX_PICK_IDS} dispatches")));
    }
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                if !acc.any_view() {
                    return Err(ApiError::Forbidden);
                }
                let list: Vec<Ds> = if !ids.is_empty() {
                    let mut v = Vec::new();
                    for id in &ids {
                        let d = visible(c, &acc, id)?;
                        // Only goods still to be picked go on a sheet the warehouse picks from.
                        if !d.open() {
                            return Err(ApiError::Conflict(format!("{} is {}; pick lists are for planned or packed dispatches", d.label(), d.status)));
                        }
                        v.push(d);
                    }
                    v
                } else {
                    let mut sql = format!(
                        "{DS_SELECT} WHERE ds.organisation_id = ?1 AND {} AND ds.planned_date = ?2 AND ds.status IN ('planned', 'packed')",
                        acc.vis_sql("view")
                    );
                    let mut args = vec![acc.org.clone(), date.clone().unwrap_or_default()];
                    if let Some(w) = q.workspace_id.clone().filter(|w| !w.is_empty()) {
                        sql.push_str(" AND ds.workspace_id = ?3");
                        args.push(w);
                    }
                    sql.push_str(&format!(" ORDER BY ds.fy, ds.number LIMIT {MAX_LIST}"));
                    c.prepare(&sql)?.query_map(rusqlite::params_from_iter(args.iter()), ds_row)?.collect::<rusqlite::Result<_>>()?
                };
                let mut stock = Stock::new(&acc.org);
                let mut out = Vec::new();
                // (company, product) -> (row, qty)
                let mut totals: Vec<((String, String), Value, i64)> = Vec::new();
                for d in &list {
                    let part = part_lines(c, &d.part_id)?;
                    let mine: Vec<(String, i64)> = c
                        .prepare("SELECT sales_line_id, qty FROM dispatch_line WHERE dispatch_id = ?1")?
                        .query_map([&d.id], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    let mut lines = Vec::new();
                    for l in &part {
                        let Some((_, qty)) = mine.iter().find(|m| m.0 == l.id) else { continue };
                        let free = stock.free(c, &d.ws, &l.product_id, l.closing)?;
                        lines.push(json!({ "sales_line_id": l.id, "product": l.product(), "unit": l.unit, "qty": qty, "free_stock": free }));
                        let key = (d.ws.clone(), l.product_id.clone());
                        match totals.iter_mut().find(|t| t.0 == key) {
                            Some(t) => t.2 += qty,
                            None => totals.push((
                                key,
                                json!({ "company": acc.company(&d.ws), "product": l.product(), "unit": l.unit, "free_stock": free }),
                                *qty,
                            )),
                        }
                    }
                    out.push(json!({
                        "id": d.id,
                        "label": d.label(),
                        "status": d.status,
                        "planned_date": d.planned_date,
                        "company": acc.company(&d.ws),
                        "party": { "id": d.part.party_id, "name": d.part.party_name },
                        "order": { "id": d.doc_id, "label": d.part.doc_label },
                        "ship_to": d.ship_to,
                        "transporter": transporter_ref(d),
                        "vehicle_no": d.vehicle_no,
                        "notes": d.notes,
                        "tally_invoice_made": tally_invoice(c, &d.part_id)?.0,
                        "lines": lines,
                    }));
                }
                let totals: Vec<Value> = totals
                    .into_iter()
                    .map(|(_, mut v, qty)| {
                        v["qty"] = json!(qty);
                        v
                    })
                    .collect();
                Ok(Json(json!({ "date": date, "generated_at": now_ms(), "dispatches": out, "totals": totals })))
            })
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_read_labels_numbers_and_text() {
        assert_eq!(parse_search("DS/26-27/0012"), Search::Dispatch("26-27".into(), 12));
        assert_eq!(parse_search(" so/26-27/7 "), Search::Order("26-27".into(), 7));
        assert_eq!(parse_search("12"), Search::Number(12, "%12%".into()));
        assert_eq!(parse_search("50%_off"), Search::Text("%50\\%\\_off%".into()));
        assert_eq!(parse_search("DS/2627/1"), Search::Text("%DS/2627/1%".into()));
        assert_eq!(parse_search("XX/26-27/1"), Search::Text("%XX/26-27/1%".into()));
    }

    #[test]
    fn labels_and_quantities_read_plainly() {
        assert_eq!(label("26-27", 1), "DS/26-27/0001");
        assert_eq!(label("26-27", 12345), "DS/26-27/12345");
        assert_eq!(qty_text(2500), "2.5");
        assert_eq!(qty_text(3000), "3");
        let q = Qtys { planned: 1000, dispatched: 2000, delivered: 500 };
        assert_eq!(q.held(), 3000);
    }
}
