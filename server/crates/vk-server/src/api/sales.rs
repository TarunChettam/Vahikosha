//! Sales: enquiries, quotations, orders and return requests, kept in Vahikosha only.
//!
//! Tarun's answers (4 Dec 2026), binding here:
//! - Nothing in this module writes to Tally. Orders are never pushed. The accountant makes each
//!   company's invoice (or credit note) in Tally as usual; Vahikosha suggests the matching Tally
//!   vouchers and an Owner or Accountant (sales.approve) confirms or rejects each link.
//! - One document can reach several companies of the organisation (each Tally company is its own
//!   business here). Each business gets one "part" with the party as that business knows it, and
//!   permissions are checked per part, in that part's business.
//! - A salesperson may change a line's price; it stays on that document only (price lists and
//!   party prices are never touched). The list rate, the chosen rate, who, when and why are kept.
//! - Schemes are set per party or per party group, never company-wide. The best one applies.
//! - Short stock never blocks an order; pending lines show the free stock instead.
//! - An order waits for approval when a party is over its credit limit or has a bill overdue by
//!   more than the organisation's limit (30 days at first), or when an offline order's prices
//!   differ from the server's.
//!
//! Quantities are thousandths of the unit; money is paise; GST rates are basis points.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use super::companies::{Company, companies};
use super::followups::client_id;
use super::money::party_ledger_name;
use super::prices::{self, both_sides, div_round, inr};
use crate::error::{ApiError, ApiResult};
use crate::perms::Scope;
use crate::state::AppState;
use crate::tally::{freshness, load_link};
use crate::ws::WsCtx;

pub const KINDS: &[&str] = &["enquiry", "quotation", "order", "return"];
/// The note a line gets when an offline document kept a rate that the server would not give now.
pub const PHONE_REASON: &str = "price from the phone's copy";
/// Why an offline order with such lines waits for approval.
pub const PHONE_APPROVAL: &str = "Prices changed since the phone's copy";
const MAX_LINES: usize = 500;
const MAX_QTY: i64 = 1_000_000_000_000;
const MAX_RATE: i64 = 100_000_000_000;

fn prefix(kind: &str) -> &'static str {
    match kind {
        "enquiry" => "ENQ",
        "quotation" => "QT",
        "order" => "SO",
        _ => "SR",
    }
}

/// Financial year April to March, as "26-27".
pub fn fy_of(date: &str) -> Option<String> {
    let d = books::parse_date(date)?;
    let y = d.year() as i64;
    let start = if u8::from(d.month()) >= 4 { y } else { y - 1 };
    Some(format!("{:02}-{:02}", start.rem_euclid(100), (start + 1).rem_euclid(100)))
}

fn label(kind: &str, fy: &str, number: i64, revision: i64) -> String {
    let rev = if revision > 0 { format!("-R{revision}") } else { String::new() };
    format!("{}/{fy}/{number:04}{rev}", prefix(kind))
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

// ---------- who may do what, per company ----------

/// The organisation of the business in the path and every business of it this person may open.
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

    fn party_scope(&self, ws: &str, module: &str, action: &str) -> Option<PartyScope> {
        let co = self.co(ws)?;
        co.ctx.perms.scope(module, action).map(|s| PartyScope::new(&co.ctx, s))
    }

    /// May this person do `module.action` for this party in this business (scope included)?
    fn allows(&self, c: &Connection, ws: &str, party: &str, module: &str, action: &str) -> rusqlite::Result<bool> {
        match self.party_scope(ws, module, action) {
            Some(s) => s.allows_party(c, ws, party),
            None => Ok(false),
        }
    }

    fn sees_part(&self, c: &Connection, p: &Part) -> rusqlite::Result<bool> {
        self.allows(c, &p.ws, &p.party_id, "sales", "view")
    }

    /// The permission in every part's business, for that part's party.
    fn every(&self, c: &Connection, d: &Doc, module: &str, action: &str) -> rusqlite::Result<bool> {
        if d.parts.is_empty() {
            return Ok(false);
        }
        for p in &d.parts {
            if !self.allows(c, &p.ws, &p.party_id, module, action)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The maker (who can still write in every part's business), or sales.edit in every part.
    fn may_change(&self, c: &Connection, d: &Doc) -> rusqlite::Result<bool> {
        Ok((d.created_by == self.me && self.every(c, d, "sales", "create")?) || self.every(c, d, "sales", "edit")?)
    }

    /// SQL condition on a sales_doc `d`: made by this person, or with a part they can see.
    fn vis_sql(&self) -> String {
        let mut ors = Vec::new();
        for co in &self.cos {
            let ws = &co.ctx.workspace_id;
            if let Some(s) = co.ctx.perms.scope("sales", "view")
                && safe_id(ws)
            {
                ors.push(format!("(pt.workspace_id = '{ws}' AND {})", PartyScope::new(&co.ctx, s).sql()));
            }
        }
        let me = if safe_id(&self.me) { self.me.as_str() } else { "-" };
        let parts = if ors.is_empty() {
            "0".to_string()
        } else {
            format!(
                "EXISTS (SELECT 1 FROM sales_doc_part pt JOIN party p ON p.id = pt.party_id WHERE pt.doc_id = d.id AND ({}))",
                ors.join(" OR ")
            )
        };
        format!("(d.created_by = '{me}' OR {parts})")
    }
}

// ---------- reading documents ----------

#[derive(Debug, Clone)]
struct Line {
    id: String,
    line_no: i64,
    product_id: String,
    product_name: String,
    /// The product's Tally stock item, and its closing quantity in the copy.
    item: Option<String>,
    closing: Option<i64>,
    qty: i64,
    free_qty: i64,
    unit: Option<String>,
    gst_mode: String,
    gst_bp: Option<i64>,
    list_rate: Option<i64>,
    rate: i64,
    discount_bp: i64,
    scheme_id: Option<String>,
    scheme_text: Option<String>,
    price_changed_by: Option<String>,
    price_changed_at: Option<i64>,
    price_reason: Option<String>,
    amount: i64,
    note: Option<String>,
}

impl Line {
    fn gst(&self) -> i64 {
        self.gst_bp.map(|g| div_round(self.amount as i128 * g as i128, 10_000)).unwrap_or(0)
    }
}

#[derive(Debug, Clone)]
struct Part {
    id: String,
    ws: String,
    party_id: String,
    party_name: String,
    invoice_guid: Option<String>,
    lines: Vec<Line>,
}

#[derive(Debug, Clone)]
struct Doc {
    id: String,
    org: String,
    kind: String,
    fy: String,
    number: i64,
    revision: i64,
    status: String,
    doc_date: String,
    valid_until: Option<String>,
    follow_up_on: Option<String>,
    source_id: Option<String>,
    replaced_by: Option<String>,
    salesperson_id: Option<String>,
    notes: Option<String>,
    return_reason: Option<String>,
    approval_reasons: Vec<String>,
    approved_by: Option<String>,
    approved_at: Option<i64>,
    approval_note: Option<String>,
    received_by: Option<String>,
    received_at: Option<i64>,
    cancel_reason: Option<String>,
    cancelled_by: Option<String>,
    cancelled_at: Option<i64>,
    offline: bool,
    created_at: i64,
    created_by: String,
    submitted_at: Option<i64>,
    updated_at: i64,
    version: i64,
    parts: Vec<Part>,
}

impl Doc {
    fn label(&self) -> String {
        label(&self.kind, &self.fy, self.number, self.revision)
    }
    fn editable(&self) -> bool {
        self.replaced_by.is_none()
            && matches!((self.kind.as_str(), self.status.as_str()), ("enquiry", "open") | ("quotation" | "order" | "return", "draft"))
    }
    fn expired(&self, today: &str) -> bool {
        self.kind == "quotation"
            && matches!(self.status.as_str(), "draft" | "sent")
            && self.valid_until.as_deref().is_some_and(|v| v < today)
    }
    /// Can Tally invoices (credit notes for a return) be linked to it now?
    fn linkable(&self) -> bool {
        matches!((self.kind.as_str(), self.status.as_str()), ("order", "confirmed" | "closed") | ("return", "submitted" | "received" | "closed"))
    }
}

const DOC_COLS: &str = "d.id, d.organisation_id, d.kind, d.fy, d.number, d.revision, d.status, d.doc_date, d.valid_until, d.follow_up_on,
    d.source_id, d.replaced_by, d.salesperson_id, d.notes, d.return_reason, d.approval_reasons, d.approved_by, d.approved_at,
    d.approval_note, d.received_by, d.received_at, d.cancel_reason, d.cancelled_by, d.cancelled_at, d.offline, d.created_at,
    d.created_by, d.submitted_at, d.updated_at, d.version";

fn doc_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Doc> {
    let reasons: Option<String> = r.get(15)?;
    Ok(Doc {
        id: r.get(0)?,
        org: r.get(1)?,
        kind: r.get(2)?,
        fy: r.get(3)?,
        number: r.get(4)?,
        revision: r.get(5)?,
        status: r.get(6)?,
        doc_date: r.get(7)?,
        valid_until: r.get(8)?,
        follow_up_on: r.get(9)?,
        source_id: r.get(10)?,
        replaced_by: r.get(11)?,
        salesperson_id: r.get(12)?,
        notes: r.get(13)?,
        return_reason: r.get(14)?,
        approval_reasons: reasons.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        approved_by: r.get(16)?,
        approved_at: r.get(17)?,
        approval_note: r.get(18)?,
        received_by: r.get(19)?,
        received_at: r.get(20)?,
        cancel_reason: r.get(21)?,
        cancelled_by: r.get(22)?,
        cancelled_at: r.get(23)?,
        offline: r.get(24)?,
        created_at: r.get(25)?,
        created_by: r.get(26)?,
        submitted_at: r.get(27)?,
        updated_at: r.get(28)?,
        version: r.get(29)?,
        parts: Vec::new(),
    })
}

const LINE_COLS: &str = "l.id, l.line_no, l.product_id, pr.name, i.name, i.closing_qty, l.qty, l.free_qty, l.unit, l.gst_mode, l.gst_rate_bp,
    l.list_rate_paise, l.rate_paise, l.discount_bp, l.scheme_id, l.scheme_text, l.price_changed_by, l.price_changed_at, l.price_reason,
    l.amount_paise, l.note";

const LINE_FROM: &str = "FROM sales_line l JOIN product pr ON pr.id = l.product_id
    LEFT JOIN tally_stock_item i ON i.workspace_id = pr.workspace_id AND i.guid = pr.tally_item_guid AND i.deleted_in_tally = 0";

fn line_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Line> {
    Ok(Line {
        id: r.get(0)?,
        line_no: r.get(1)?,
        product_id: r.get(2)?,
        product_name: r.get(3)?,
        item: r.get(4)?,
        closing: r.get(5)?,
        qty: r.get(6)?,
        free_qty: r.get(7)?,
        unit: r.get(8)?,
        gst_mode: r.get(9)?,
        gst_bp: r.get(10)?,
        list_rate: r.get(11)?,
        rate: r.get(12)?,
        discount_bp: r.get(13)?,
        scheme_id: r.get(14)?,
        scheme_text: r.get(15)?,
        price_changed_by: r.get(16)?,
        price_changed_at: r.get(17)?,
        price_reason: r.get(18)?,
        amount: r.get(19)?,
        note: r.get(20)?,
    })
}

fn load_parts(c: &Connection, where_: &str, arg: &str) -> rusqlite::Result<Vec<Part>> {
    let mut parts: Vec<Part> = c
        .prepare(&format!(
            "SELECT pt.id, pt.workspace_id, pt.party_id, p.name, pt.invoice_guid FROM sales_doc_part pt JOIN party p ON p.id = pt.party_id
             WHERE {where_} ORDER BY pt.rowid"
        ))?
        .query_map([arg], |r| {
            Ok(Part { id: r.get(0)?, ws: r.get(1)?, party_id: r.get(2)?, party_name: r.get(3)?, invoice_guid: r.get(4)?, lines: vec![] })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = c.prepare(&format!("SELECT {LINE_COLS} {LINE_FROM} WHERE l.part_id = ?1 ORDER BY l.line_no"))?;
    for p in parts.iter_mut() {
        p.lines = st.query_map([&p.id], line_row)?.collect::<rusqlite::Result<_>>()?;
    }
    Ok(parts)
}

fn load_doc(c: &Connection, id: &str) -> rusqlite::Result<Option<Doc>> {
    let Some(mut d) = c.query_row(&format!("SELECT {DOC_COLS} FROM sales_doc d WHERE d.id = ?1"), [id], doc_row).optional()? else {
        return Ok(None);
    };
    d.parts = load_parts(c, "pt.doc_id = ?1", id)?;
    Ok(Some(d))
}

/// The document, if this person may see it (made it, or can see at least one part).
fn visible_doc(c: &Connection, acc: &Access, id: &str) -> ApiResult<Doc> {
    let d = load_doc(c, id)?.filter(|d| d.org == acc.org).ok_or(ApiError::NotFound)?;
    if d.created_by == acc.me {
        return Ok(d);
    }
    for p in &d.parts {
        if acc.sees_part(c, p)? {
            return Ok(d);
        }
    }
    Err(ApiError::NotFound)
}

// ---------- invoiced quantities and free stock ----------

/// Quantity invoiced per line: the confirmed Tally vouchers' items for each line's stock item,
/// handed to that product's lines in line order (quantity plus free quantity each).
fn invoiced(c: &Connection, p: &Part) -> rusqlite::Result<HashMap<String, i64>> {
    let mut got: HashMap<String, i64> = c
        .prepare(
            "SELECT vi.item, SUM(ABS(vi.qty)) FROM sales_voucher_link k
             JOIN tally_voucher v ON v.workspace_id = k.workspace_id AND v.guid = k.voucher_guid AND v.deleted_in_tally = 0 AND v.is_cancelled = 0
             JOIN tally_voucher_item vi ON vi.workspace_id = v.workspace_id AND vi.voucher_guid = v.guid
             WHERE k.part_id = ?1 AND k.status = 'confirmed' GROUP BY vi.item",
        )?
        .query_map([&p.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = HashMap::new();
    if got.is_empty() {
        return Ok(out);
    }
    for l in &p.lines {
        let Some(item) = &l.item else { continue };
        if let Some(left) = got.get_mut(item) {
            let take = (*left).min(l.qty + l.free_qty).max(0);
            *left -= take;
            out.insert(l.id.clone(), take);
        }
    }
    Ok(out)
}

fn any_confirmed_link(c: &Connection, d: &Doc) -> rusqlite::Result<bool> {
    for p in &d.parts {
        let n: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM sales_voucher_link WHERE part_id = ?1 AND status = 'confirmed')", [&p.id], |r| r.get(0))?;
        if n {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Free stock per business, worked out once per request.
#[derive(Default)]
struct Stock {
    reserved: HashMap<String, HashMap<String, i64>>,
    fresh: HashMap<String, Value>,
}

impl Stock {
    /// What confirmed orders still have to deliver, per product, in this business.
    fn reserved_in(&mut self, c: &Connection, ws: &str) -> rusqlite::Result<&HashMap<String, i64>> {
        if !self.reserved.contains_key(ws) {
            let mut m: HashMap<String, i64> = HashMap::new();
            let parts = load_parts(
                c,
                "pt.workspace_id = ?1 AND pt.doc_id IN (SELECT id FROM sales_doc WHERE kind = 'order' AND status = 'confirmed')",
                ws,
            )?;
            for p in &parts {
                let inv = invoiced(c, p)?;
                for l in &p.lines {
                    let left = (l.qty + l.free_qty - inv.get(&l.id).copied().unwrap_or(0)).max(0);
                    *m.entry(l.product_id.clone()).or_default() += left;
                }
            }
            self.reserved.insert(ws.to_string(), m);
        }
        Ok(&self.reserved[ws])
    }

    fn freshness(&mut self, c: &Connection, ws: &str) -> ApiResult<Value> {
        if !self.fresh.contains_key(ws) {
            let link = load_link(c, ws)?;
            self.fresh.insert(ws.to_string(), serde_json::to_value(freshness(link.as_ref(), now_ms()))?);
        }
        Ok(self.fresh[ws].clone())
    }

    /// Tally's closing quantity less what confirmed orders still have to deliver.
    fn free(&mut self, c: &Connection, ws: &str, product: &str, closing: Option<i64>) -> ApiResult<Value> {
        let on_orders = self.reserved_in(c, ws)?.get(product).copied().unwrap_or(0);
        Ok(json!({
            "tally_qty": closing,
            "on_orders_qty": on_orders,
            "free_qty": closing.map(|q| q - on_orders),
            "freshness": self.freshness(c, ws)?,
        }))
    }
}

fn product_closing(c: &Connection, ws: &str, product: &str) -> rusqlite::Result<Option<i64>> {
    c.query_row(
        "SELECT i.closing_qty FROM product p JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid AND i.deleted_in_tally = 0
         WHERE p.workspace_id = ?1 AND p.id = ?2",
        params![ws, product],
        |r| r.get(0),
    )
    .optional()
}

// ---------- document JSON ----------

fn totals_json(before: i64, gst: i64) -> Value {
    json!({ "before_gst": before, "gst": gst, "with_gst": before + gst })
}

fn part_totals(p: &Part) -> (i64, i64) {
    p.lines.iter().fold((0, 0), |(b, g), l| (b + l.amount, g + l.gst()))
}

/// Not invoiced, partly invoiced, or invoiced (orders only).
fn progress(c: &Connection, d: &Doc, parts: &[&Part]) -> rusqlite::Result<Option<&'static str>> {
    if d.kind != "order" {
        return Ok(None);
    }
    let (mut want, mut got) = (0i64, 0i64);
    for p in parts {
        let inv = invoiced(c, p)?;
        for l in &p.lines {
            want += l.qty + l.free_qty;
            got += inv.get(&l.id).copied().unwrap_or(0);
        }
    }
    Ok(Some(if got == 0 {
        "not_invoiced"
    } else if got >= want {
        "invoiced"
    } else {
        "partly_invoiced"
    }))
}

fn company_tag(acc: &Access, c: &Connection, ws: &str) -> rusqlite::Result<Value> {
    let name = match acc.co(ws) {
        Some(co) => Some(co.name.clone()),
        None => c.query_row("SELECT name FROM workspace WHERE id = ?1", [ws], |r| r.get(0)).optional()?,
    };
    Ok(json!({ "id": ws, "name": name }))
}

fn doc_ref(c: &Connection, id: Option<&str>) -> rusqlite::Result<Value> {
    let Some(id) = id else { return Ok(Value::Null) };
    Ok(c.query_row("SELECT kind, fy, number, revision, status FROM sales_doc WHERE id = ?1", [id], |r| {
        let kind: String = r.get(0)?;
        Ok(json!({ "id": id, "kind": kind, "label": label(&kind, &r.get::<_, String>(1)?, r.get(2)?, r.get(3)?), "status": r.get::<_, String>(4)? }))
    })
    .optional()?
    .unwrap_or(Value::Null))
}

/// The row a list shows.
fn summary(c: &Connection, acc: &Access, d: &Doc, today: &str) -> ApiResult<Value> {
    let mut seen: Vec<&Part> = Vec::new();
    for p in &d.parts {
        if acc.sees_part(c, p)? {
            seen.push(p);
        }
    }
    let priced = !seen.is_empty() && seen.iter().all(|p| acc.has(&p.ws, "prices", "view"));
    let (b, g) = seen.iter().map(|p| part_totals(p)).fold((0, 0), |(a, b), (x, y)| (a + x, b + y));
    let mut companies = Vec::new();
    for p in &seen {
        companies.push(company_tag(acc, c, &p.ws)?["name"].clone());
    }
    Ok(json!({
        "id": d.id,
        "kind": d.kind,
        "label": d.label(),
        "number": d.number,
        "revision": d.revision,
        "status": d.status,
        "progress": progress(c, d, &seen)?,
        "doc_date": d.doc_date,
        "valid_until": d.valid_until,
        "expired": d.expired(today),
        "follow_up_on": d.follow_up_on,
        "replaced_by": d.replaced_by,
        "companies": companies,
        "parties": seen.iter().map(|p| p.party_name.clone()).collect::<Vec<_>>(),
        "totals": if priced { totals_json(b, g) } else { Value::Null },
        "salesperson": person(c, d.salesperson_id.as_deref())?,
        "created_by": person(c, Some(&d.created_by))?,
        "created_at": d.created_at,
        "offline": d.offline,
        "approval_reasons": d.approval_reasons,
        "version": d.version,
    }))
}

fn links_json(c: &Connection, p: &Part) -> rusqlite::Result<Vec<Value>> {
    c.prepare(
        "SELECT k.voucher_guid, v.number, v.vdate, v.voucher_type, v.amount_paise, IFNULL(v.deleted_in_tally, 1), u.display_name, k.decided_at
         FROM sales_voucher_link k LEFT JOIN tally_voucher v ON v.workspace_id = k.workspace_id AND v.guid = k.voucher_guid
         LEFT JOIN app_user u ON u.id = k.decided_by
         WHERE k.part_id = ?1 AND k.status = 'confirmed' ORDER BY v.vdate, k.decided_at",
    )?
    .query_map([&p.id], |r| {
        Ok(json!({
            "voucher_guid": r.get::<_, String>(0)?, "number": r.get::<_, Option<String>>(1)?, "date": r.get::<_, Option<String>>(2)?,
            "voucher_type": r.get::<_, Option<String>>(3)?, "amount_paise": r.get::<_, Option<i64>>(4)?,
            "deleted_in_tally": r.get::<_, bool>(5)?, "confirmed_by": r.get::<_, Option<String>>(6)?, "confirmed_at": r.get::<_, i64>(7)?,
        }))
    })?
    .collect()
}

fn full_doc(c: &Connection, acc: &Access, id: &str) -> ApiResult<Value> {
    let d = visible_doc(c, acc, id)?;
    doc_json(c, acc, &d)
}

fn doc_json(c: &Connection, acc: &Access, d: &Doc) -> ApiResult<Value> {
    let today = books::india_today(now_ms());
    let mut v = summary(c, acc, d, &today)?;
    let mut stock = Stock::default();
    let mut parts = Vec::new();
    let mut hidden = 0;
    for p in &d.parts {
        if !acc.sees_part(c, p)? {
            hidden += 1;
            continue;
        }
        let priced = acc.has(&p.ws, "prices", "view");
        let inv = invoiced(c, p)?;
        let mut lines = Vec::new();
        for l in &p.lines {
            let done = inv.get(&l.id).copied().unwrap_or(0);
            let free = if d.kind == "return" { Value::Null } else { stock.free(c, &p.ws, &l.product_id, l.closing)? };
            let money = |x: Value| if priced { x } else { Value::Null };
            lines.push(json!({
                "id": l.id,
                "line_no": l.line_no,
                "product": { "id": l.product_id, "name": l.product_name, "tally_item": l.item },
                "unit": l.unit,
                "qty": l.qty,
                "free_qty": l.free_qty,
                "gst_mode": l.gst_mode,
                "gst_rate_bp": l.gst_bp,
                "list_rate_paise": money(json!(l.list_rate)),
                "rate_paise": money(json!(l.rate)),
                "discount_bp": money(json!(l.discount_bp)),
                "scheme_id": l.scheme_id,
                "scheme_text": l.scheme_text,
                "price_changed": l.price_changed_by.is_some(),
                "price_changed_by": person(c, l.price_changed_by.as_deref())?,
                "price_changed_at": l.price_changed_at,
                "price_reason": l.price_reason,
                "amount_paise": money(json!(l.amount)),
                "gst_paise": money(json!(l.gst())),
                "note": l.note,
                "invoiced_qty": done,
                "remaining_qty": (l.qty + l.free_qty - done).max(0),
                "free_stock": free,
            }));
        }
        let (b, g) = part_totals(p);
        let links = links_json(c, p)?;
        parts.push(json!({
            "id": p.id,
            "company": company_tag(acc, c, &p.ws)?,
            "party": { "id": p.party_id, "name": p.party_name },
            "invoice_guid": p.invoice_guid,
            "sees_prices": priced,
            "lines": lines,
            "totals": if priced { totals_json(b, g) } else { Value::Null },
            "tally_invoice_made": !links.is_empty(),
            "links": links,
        }));
    }
    v["parts"] = json!(parts);
    v["hidden_parts"] = json!(hidden);
    v["fy"] = json!(d.fy);
    v["notes"] = json!(d.notes);
    v["return_reason"] = json!(d.return_reason);
    v["source"] = doc_ref(c, d.source_id.as_deref())?;
    v["replaced_by"] = doc_ref(c, d.replaced_by.as_deref())?;
    v["submitted_at"] = json!(d.submitted_at);
    v["updated_at"] = json!(d.updated_at);
    v["approved_by"] = person(c, d.approved_by.as_deref())?;
    v["approved_at"] = json!(d.approved_at);
    v["approval_note"] = json!(d.approval_note);
    v["received_by"] = person(c, d.received_by.as_deref())?;
    v["received_at"] = json!(d.received_at);
    v["cancel_reason"] = json!(d.cancel_reason);
    v["cancelled_by"] = person(c, d.cancelled_by.as_deref())?;
    v["cancelled_at"] = json!(d.cancelled_at);
    v["history"] = json!(c
        .prepare(
            "SELECT a.action, a.at, u.display_name, a.detail FROM audit_log a LEFT JOIN app_user u ON u.id = a.actor_user_id
             WHERE a.entity_type = 'sales_doc' AND a.entity_id = ?1 ORDER BY a.seq"
        )?
        .query_map([&d.id], |r| {
            let detail: String = r.get(3)?;
            Ok(json!({
                "action": r.get::<_, String>(0)?, "at": r.get::<_, i64>(1)?, "by": r.get::<_, Option<String>>(2)?,
                "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?);
    v["can"] = can_json(c, acc, d)?;
    Ok(v)
}

fn can_json(c: &Connection, acc: &Access, d: &Doc) -> ApiResult<Value> {
    let change = acc.may_change(c, d)?;
    let approve = acc.every(c, d, "sales", "approve")?;
    let create = acc.every(c, d, "sales", "create")?;
    let live = d.replaced_by.is_none();
    let (k, s) = (d.kind.as_str(), d.status.as_str());
    let mut receive = k == "return" && s == "submitted";
    if receive {
        for p in &d.parts {
            receive &= acc.allows(c, &p.ws, &p.party_id, "inventory", "edit")? || acc.allows(c, &p.ws, &p.party_id, "sales", "approve")?;
        }
    }
    let mut link = false;
    if d.linkable() {
        for p in &d.parts {
            link |= acc.allows(c, &p.ws, &p.party_id, "sales", "approve")?;
        }
    }
    Ok(json!({
        "edit": d.editable() && change,
        "submit": live && s == "draft" && change,
        "approve": k == "order" && s == "waiting_approval" && approve,
        "cancel": cancel_allowed(c, acc, d)?.is_ok(),
        "convert_to_quotation": k == "enquiry" && s == "open" && create,
        "convert_to_order": k == "quotation" && live && matches!(s, "draft" | "sent") && create,
        "revise": k == "quotation" && live && matches!(s, "draft" | "sent") && change,
        "lose": k == "enquiry" && s == "open" && change,
        "receive": receive,
        "close": ((k == "order" && s == "confirmed") || (k == "return" && s == "received")) && approve,
        "link_invoices": link,
    }))
}

/// Whether this person may cancel the document now, and why not.
fn cancel_allowed(c: &Connection, acc: &Access, d: &Doc) -> ApiResult<Result<(), ApiError>> {
    let s = d.status.as_str();
    if matches!(s, "cancelled" | "closed" | "lost" | "quoted" | "accepted") || d.replaced_by.is_some() {
        return Ok(Err(ApiError::Conflict(format!("this {} is {s} and cannot be cancelled", d.kind))));
    }
    if any_confirmed_link(c, d)? {
        return Ok(Err(ApiError::Conflict("a Tally invoice is already linked; close it instead of cancelling".into())));
    }
    let approve = acc.every(c, d, "sales", "approve")?;
    let ok = match s {
        "confirmed" | "received" => approve,
        _ => approve || acc.may_change(c, d)?,
    };
    Ok(if ok { Ok(()) } else { Err(ApiError::Forbidden) })
}

// ---------- settings ----------

fn org_of(c: &Connection, ws: &str) -> rusqlite::Result<String> {
    c.query_row("SELECT organisation_id FROM workspace WHERE id = ?1", [ws], |r| r.get(0))
}

pub fn overdue_limit(c: &Connection, org: &str) -> rusqlite::Result<i64> {
    Ok(c.query_row("SELECT overdue_days FROM sales_settings WHERE organisation_id = ?1", [org], |r| r.get(0)).optional()?.unwrap_or(30))
}

pub async fn get_settings(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("sales", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let org = org_of(c, &ws)?;
                Ok(Json(json!({ "overdue_days": overdue_limit(c, &org)?, "can_change": ctx.perms.allows("sales", "approve") })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct SettingsInput {
    overdue_days: i64,
}

pub async fn put_settings(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<SettingsInput>) -> ApiResult<Json<Value>> {
    ctx.require("sales", "approve")?;
    if !(1..=3650).contains(&b.overdue_days) {
        return Err(ApiError::BadRequest("overdue days must be 1 to 3650".into()));
    }
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let org = org_of(tx, &ws)?;
                let old = overdue_limit(tx, &org)?;
                tx.execute(
                    "INSERT INTO sales_settings (organisation_id, overdue_days, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (organisation_id) DO UPDATE SET overdue_days = ?2, updated_at = ?3, updated_by = ?4",
                    params![org, b.overdue_days, now_ms(), ctx.auth.user_id],
                )?;
                ctx.audit(tx, "sales.settings_changed", "sales_settings", Some(&org), json!({ "overdue_days": [old, b.overdue_days] }))?;
                Ok(Json(json!({ "overdue_days": b.overdue_days, "can_change": true })))
            })
        })
        .await
}

// ---------- schemes ----------

#[derive(Debug, Clone)]
struct Scheme {
    id: String,
    party_id: Option<String>,
    group_id: Option<String>,
    product_id: Option<String>,
    kind: String,
    min_qty: i64,
    rate: Option<i64>,
    gst_mode: Option<String>,
    discount_bp: Option<i64>,
    buy_qty: Option<i64>,
    free_qty: Option<i64>,
    valid_from: Option<String>,
    valid_to: Option<String>,
    note: Option<String>,
    archived_at: Option<i64>,
}

const SCHEME_COLS: &str = "s.id, s.party_id, s.group_id, s.product_id, s.kind, s.min_qty, s.rate_paise, s.gst_mode, s.discount_bp,
    s.buy_qty, s.free_qty, s.valid_from, s.valid_to, s.note, s.archived_at";

fn scheme_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Scheme> {
    Ok(Scheme {
        id: r.get(0)?,
        party_id: r.get(1)?,
        group_id: r.get(2)?,
        product_id: r.get(3)?,
        kind: r.get(4)?,
        min_qty: r.get(5)?,
        rate: r.get(6)?,
        gst_mode: r.get(7)?,
        discount_bp: r.get(8)?,
        buy_qty: r.get(9)?,
        free_qty: r.get(10)?,
        valid_from: r.get(11)?,
        valid_to: r.get(12)?,
        note: r.get(13)?,
        archived_at: r.get(14)?,
    })
}

impl Scheme {
    fn free_for(&self, qty: i64) -> i64 {
        match (self.kind.as_str(), self.buy_qty, self.free_qty) {
            ("free", Some(b), Some(f)) if b > 0 => (qty / b) * f,
            _ => 0,
        }
    }

    /// Price per unit before GST the party effectively pays with this scheme, scaled by a
    /// million so schemes can be compared. None when it cannot be worked out (no list price).
    fn effective(&self, list_before: Option<i64>, gst: Option<i64>, qty: i64) -> Option<i128> {
        match self.kind.as_str() {
            "slab" => {
                let r = self.rate?;
                Some(both_sides(r, self.gst_mode.as_deref().unwrap_or("before"), gst).0.unwrap_or(r) as i128 * 1_000_000)
            }
            "discount" => list_before.map(|l| l as i128 * (10_000 - self.discount_bp.unwrap_or(0)) as i128 * 100),
            "free" => list_before.map(|l| {
                let f = self.free_for(qty);
                l as i128 * 1_000_000 * qty as i128 / (qty + f).max(1) as i128
            }),
            _ => None,
        }
    }

    fn text(&self) -> String {
        let from = if self.min_qty > 0 { format!(" from {}", qty_text(self.min_qty)) } else { String::new() };
        match self.kind.as_str() {
            "slab" => format!(
                "Scheme: {} {} GST{from}",
                inr(self.rate.unwrap_or(0)),
                if self.gst_mode.as_deref() == Some("with") { "with" } else { "before" }
            ),
            "discount" => {
                let d = self.discount_bp.unwrap_or(0);
                let pct = if d % 100 == 0 { (d / 100).to_string() } else { format!("{}.{:02}", d / 100, d % 100).trim_end_matches('0').to_string() };
                format!("Scheme: {pct}% off{from}")
            }
            _ => format!("Scheme: {} free on every {}", qty_text(self.free_qty.unwrap_or(0)), qty_text(self.buy_qty.unwrap_or(0))),
        }
    }

    fn json(&self) -> Value {
        json!({
            "id": self.id, "party_id": self.party_id, "group_id": self.group_id, "product_id": self.product_id, "kind": self.kind,
            "min_qty": self.min_qty, "rate_paise": self.rate, "gst_mode": self.gst_mode, "discount_bp": self.discount_bp,
            "buy_qty": self.buy_qty, "free_qty": self.free_qty, "valid_from": self.valid_from, "valid_to": self.valid_to,
            "note": self.note, "archived": self.archived_at.is_some(), "text": self.text(),
        })
    }
}

/// The party's own schemes and its group's schemes that apply to this product, quantity and day.
fn applicable_schemes(c: &Connection, ws: &str, party: &str, product: &str, qty: i64, day: &str) -> rusqlite::Result<Vec<Scheme>> {
    c.prepare(&format!(
        "SELECT {SCHEME_COLS} FROM party_scheme s
         WHERE s.workspace_id = ?1 AND s.archived_at IS NULL
           AND (s.party_id = ?2 OR s.group_id = (SELECT group_id FROM party WHERE id = ?2 AND workspace_id = ?1))
           AND (s.product_id IS NULL OR s.product_id = ?3) AND ?4 >= s.min_qty
           AND (s.valid_from IS NULL OR s.valid_from <= ?5) AND (s.valid_to IS NULL OR s.valid_to >= ?5)
         ORDER BY s.created_at"
    ))?
    .query_map(params![ws, party, product, qty, day], scheme_row)?
    .collect()
}

/// The scheme with the lowest effective price for the party (party-specific wins ties). A scheme
/// that would cost more than the list price is not used.
fn best_scheme(schemes: &[Scheme], list_before: Option<i64>, gst: Option<i64>, qty: i64) -> Option<usize> {
    let cap = list_before.map(|l| l as i128 * 1_000_000);
    schemes
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.effective(list_before, gst, qty).map(|e| (i, e, s.party_id.is_none())))
        .filter(|(_, e, _)| cap.is_none_or(|c| *e < c))
        .min_by_key(|(_, e, group)| (*e, *group))
        .map(|(i, _, _)| i)
}

#[derive(Deserialize)]
pub struct SchemesQuery {
    party_id: Option<String>,
    #[serde(default)]
    include_archived: bool,
}

pub async fn list_schemes(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<SchemesQuery>) -> ApiResult<Json<Value>> {
    ctx.require("prices", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let arch = if q.include_archived { "" } else { " AND s.archived_at IS NULL" };
                let rows: Vec<Scheme> = match q.party_id.as_deref().filter(|p| !p.is_empty()) {
                    Some(pid) => {
                        let scope = ctx.perms.scope("parties", "view").or(ctx.perms.scope("sales", "view")).ok_or(ApiError::Forbidden)?;
                        if !PartyScope::new(&ctx, scope).allows_party(c, &ws, pid)? {
                            return Err(ApiError::NotFound);
                        }
                        c.prepare(&format!(
                            "SELECT {SCHEME_COLS} FROM party_scheme s WHERE s.workspace_id = ?1{arch}
                               AND (s.party_id = ?2 OR s.group_id = (SELECT group_id FROM party WHERE id = ?2 AND workspace_id = ?1))
                             ORDER BY s.created_at"
                        ))?
                        .query_map(params![ws, pid], scheme_row)?
                        .collect::<rusqlite::Result<_>>()?
                    }
                    None => c
                        .prepare(&format!("SELECT {SCHEME_COLS} FROM party_scheme s WHERE s.workspace_id = ?1{arch} ORDER BY s.created_at"))?
                        .query_map([&ws], scheme_row)?
                        .collect::<rusqlite::Result<_>>()?,
                };
                let mut out = Vec::new();
                for sc in rows {
                    let mut v = sc.json();
                    v["party"] = match &sc.party_id {
                        Some(p) => c.query_row("SELECT name FROM party WHERE id = ?1", [p], |r| Ok(json!({ "id": p, "name": r.get::<_, String>(0)? }))).optional()?.unwrap_or(Value::Null),
                        None => Value::Null,
                    };
                    v["group"] = match &sc.group_id {
                        Some(g) => c.query_row("SELECT name FROM party_group WHERE id = ?1", [g], |r| Ok(json!({ "id": g, "name": r.get::<_, String>(0)? }))).optional()?.unwrap_or(Value::Null),
                        None => Value::Null,
                    };
                    v["product"] = match &sc.product_id {
                        Some(p) => c.query_row("SELECT name FROM product WHERE id = ?1", [p], |r| Ok(json!({ "id": p, "name": r.get::<_, String>(0)? }))).optional()?.unwrap_or(Value::Null),
                        None => Value::Null,
                    };
                    out.push(v);
                }
                Ok(Json(json!({ "schemes": out, "can_edit": ctx.perms.allows("prices", "edit") })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct SchemeInput {
    party_id: Option<String>,
    group_id: Option<String>,
    product_id: Option<String>,
    kind: String,
    #[serde(default)]
    min_qty: i64,
    rate_paise: Option<i64>,
    gst_mode: Option<String>,
    discount_bp: Option<i64>,
    buy_qty: Option<i64>,
    free_qty: Option<i64>,
    valid_from: Option<String>,
    valid_to: Option<String>,
    note: Option<String>,
}

pub async fn create_scheme(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<SchemeInput>) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    let party = b.party_id.clone().filter(|s| !s.is_empty());
    let group = b.group_id.clone().filter(|s| !s.is_empty());
    if party.is_some() == group.is_some() {
        return Err(ApiError::BadRequest("choose a party or a party group".into()));
    }
    if !(0..=MAX_QTY).contains(&b.min_qty) {
        return Err(ApiError::BadRequest("the minimum quantity is not valid".into()));
    }
    let (mut rate, mut mode, mut disc, mut buy, mut free) = (None, None, None, None, None);
    match b.kind.as_str() {
        "slab" => {
            let r = b.rate_paise.filter(|r| (0..=MAX_RATE).contains(r)).ok_or_else(|| ApiError::BadRequest("enter the scheme rate".into()))?;
            let m = b.gst_mode.clone().unwrap_or_else(|| "before".into());
            if !matches!(m.as_str(), "before" | "with") {
                return Err(ApiError::BadRequest("GST mode must be before or with".into()));
            }
            (rate, mode) = (Some(r), Some(m));
        }
        "discount" => {
            disc = Some(b.discount_bp.filter(|d| (1..=10_000).contains(d)).ok_or_else(|| ApiError::BadRequest("enter a discount from 0.01% to 100%".into()))?);
        }
        "free" => {
            let (bq, fq) = (b.buy_qty.unwrap_or(0), b.free_qty.unwrap_or(0));
            if !(1..=MAX_QTY).contains(&bq) || !(1..=MAX_QTY).contains(&fq) {
                return Err(ApiError::BadRequest("enter how many to buy and how many come free".into()));
            }
            (buy, free) = (Some(bq), Some(fq));
        }
        _ => return Err(ApiError::BadRequest("choose slab, discount or free".into())),
    }
    let from = date_opt(&b.valid_from)?;
    let to = date_opt(&b.valid_to)?;
    if let (Some(f), Some(t)) = (&from, &to)
        && t < f
    {
        return Err(ApiError::BadRequest("the scheme ends before it starts".into()));
    }
    let note = text(&b.note, 300)?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                if let Some(p) = &party {
                    let scope = ctx.perms.scope("parties", "view").or(ctx.perms.scope("sales", "view")).ok_or(ApiError::Forbidden)?;
                    if !PartyScope::new(&ctx, scope).allows_party(tx, &ws, p)? {
                        return Err(ApiError::NotFound);
                    }
                }
                if let Some(g) = &group {
                    let ok: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM party_group WHERE id = ?1 AND workspace_id = ?2)", params![g, ws], |r| r.get(0))?;
                    if !ok {
                        return Err(ApiError::BadRequest("that party group is not in this business".into()));
                    }
                }
                if let Some(p) = b.product_id.as_deref().filter(|p| !p.is_empty()) {
                    let ok: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM product WHERE id = ?1 AND workspace_id = ?2)", params![p, ws], |r| r.get(0))?;
                    if !ok {
                        return Err(ApiError::BadRequest("that product is not in this business".into()));
                    }
                }
                let id = new_id();
                let product = b.product_id.clone().filter(|p| !p.is_empty());
                tx.execute(
                    "INSERT INTO party_scheme (id, workspace_id, party_id, group_id, product_id, kind, min_qty, rate_paise, gst_mode, discount_bp,
                        buy_qty, free_qty, valid_from, valid_to, note, created_at, created_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                    params![id, ws, party, group, product, b.kind, b.min_qty, rate, mode, disc, buy, free, from, to, note, now_ms(), ctx.auth.user_id],
                )?;
                let sc = tx.query_row(&format!("SELECT {SCHEME_COLS} FROM party_scheme s WHERE s.id = ?1"), [&id], scheme_row)?;
                ctx.audit(tx, "sales.scheme_created", "party_scheme", Some(&id), sc.json())?;
                Ok(Json(sc.json()))
            })
        })
        .await
}

pub async fn archive_scheme(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    ctx.require("prices", "edit")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let n = tx.execute(
                    "UPDATE party_scheme SET archived_at = ?3, archived_by = ?4 WHERE id = ?1 AND workspace_id = ?2 AND archived_at IS NULL",
                    params![id, ws, now_ms(), ctx.auth.user_id],
                )?;
                if n == 0 {
                    let exists: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM party_scheme WHERE id = ?1 AND workspace_id = ?2)", params![id, ws], |r| r.get(0))?;
                    if !exists {
                        return Err(ApiError::NotFound);
                    }
                } else {
                    ctx.audit(tx, "sales.scheme_archived", "party_scheme", Some(&id), json!({}))?;
                }
                let sc = tx.query_row(&format!("SELECT {SCHEME_COLS} FROM party_scheme s WHERE s.id = ?1"), [&id], scheme_row)?;
                Ok(Json(sc.json()))
            })
        })
        .await
}

// ---------- pricing a line ----------

struct ProductInfo {
    name: String,
    unit: Option<String>,
    gst_bp: Option<i64>,
    mrp: Option<i64>,
    hidden: bool,
}

fn product_info(c: &Connection, ws: &str, id: &str) -> rusqlite::Result<Option<ProductInfo>> {
    c.query_row(
        "SELECT p.name, COALESCE(i.unit, p.unit), COALESCE(i.gst_rate_bp, p.gst_rate_bp), p.mrp_paise, p.hidden_at IS NOT NULL
         FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
         WHERE p.workspace_id = ?1 AND p.id = ?2",
        params![ws, id],
        |r| Ok(ProductInfo { name: r.get(0)?, unit: r.get(1)?, gst_bp: r.get(2)?, mrp: r.get(3)?, hidden: r.get(4)? }),
    )
    .optional()
}

/// What the price list and the party's schemes give for a line.
struct Computed {
    resolved: Option<prices::Resolved>,
    schemes: Vec<Scheme>,
    best: Option<usize>,
    gst_mode: String,
    list_rate: Option<i64>,
    discount_bp: i64,
    free_qty: i64,
}

fn compute(c: &Connection, ws: &str, party: &str, product: &str, qty: i64, day: &str, gst: Option<i64>) -> rusqlite::Result<Computed> {
    let resolved = prices::resolve(c, ws, Some(party), product, day)?;
    let (lp, lm) = match &resolved {
        Some(r) => (r.entry.price, r.entry.gst_mode.clone()),
        None => (None, "before".to_string()),
    };
    let list_before = lp.map(|p| both_sides(p, &lm, gst).0.unwrap_or(p));
    let schemes = applicable_schemes(c, ws, party, product, qty, day)?;
    let best = best_scheme(&schemes, list_before, gst, qty);
    let mut out = Computed { resolved, schemes, best, gst_mode: lm, list_rate: lp, discount_bp: 0, free_qty: 0 };
    if let Some(i) = best {
        let s = &out.schemes[i];
        match s.kind.as_str() {
            "slab" => {
                out.list_rate = s.rate;
                out.gst_mode = s.gst_mode.clone().unwrap_or_else(|| "before".into());
            }
            "discount" => out.discount_bp = s.discount_bp.unwrap_or(0),
            _ => out.free_qty = s.free_for(qty),
        }
    }
    Ok(out)
}

fn convert_mode(price: i64, from: &str, to: &str, gst: Option<i64>) -> i64 {
    if from == to {
        return price;
    }
    let (before, with) = both_sides(price, from, gst);
    if to == "with" { with.unwrap_or(price) } else { before.unwrap_or(price) }
}

/// Before GST, after discount, in paise.
fn amount_of(rate: i64, mode: &str, gst: Option<i64>, qty: i64, discount_bp: i64) -> i64 {
    let before = both_sides(rate, mode, gst).0.unwrap_or(rate);
    div_round(before as i128 * qty as i128 * (10_000 - discount_bp) as i128, 1000 * 10_000)
}

#[derive(Deserialize, Clone)]
pub struct LineIn {
    product_id: String,
    qty: i64,
    rate_paise: Option<i64>,
    gst_mode: Option<String>,
    discount_bp: Option<i64>,
    price_reason: Option<String>,
    note: Option<String>,
}

struct NewLine {
    product_id: String,
    qty: i64,
    free_qty: i64,
    unit: Option<String>,
    gst_mode: String,
    gst_bp: Option<i64>,
    list_rate: Option<i64>,
    rate: i64,
    discount_bp: i64,
    scheme_id: Option<String>,
    scheme_text: Option<String>,
    changed: bool,
    price_reason: Option<String>,
    amount: i64,
    note: Option<String>,
}

/// Price one line. Only people with prices.view may set a rate or discount; others get the list
/// rate. An offline line keeps the phone's rate and says so when it differs from the server's.
#[allow(clippy::too_many_arguments)]
fn price_line(c: &Connection, ws: &str, party: &str, day: &str, kind: &str, l: &LineIn, may_price: bool, offline: bool) -> ApiResult<NewLine> {
    if l.qty <= 0 || l.qty > MAX_QTY {
        return Err(ApiError::BadRequest("every line needs a quantity above zero".into()));
    }
    let p = product_info(c, ws, &l.product_id)?.ok_or_else(|| ApiError::BadRequest("that product is not in this business".into()))?;
    if p.hidden {
        return Err(ApiError::BadRequest(format!("{} is hidden and cannot be sold", p.name)));
    }
    let cmp = compute(c, ws, party, &l.product_id, l.qty, day, p.gst_bp)?;
    let mut mode = cmp.gst_mode.clone();
    let mut list = cmp.list_rate;
    let mut discount = cmp.discount_bp;
    let mut rate = list;
    let mut changed = false;
    if may_price {
        if let Some(m) = l.gst_mode.as_deref() {
            if !matches!(m, "before" | "with") {
                return Err(ApiError::BadRequest("GST mode must be before or with".into()));
            }
            if m != mode {
                list = list.map(|x| convert_mode(x, &mode, m, p.gst_bp));
                mode = m.to_string();
            }
        }
        rate = l.rate_paise.or(list);
        if let Some(d) = l.discount_bp {
            if !(0..=10_000).contains(&d) {
                return Err(ApiError::BadRequest("a discount is 0% to 100%".into()));
            }
            discount = d;
        }
        changed = rate.is_some() && (rate != list || discount != cmp.discount_bp);
    }
    let rate = match rate {
        Some(r) => r,
        None if kind == "enquiry" => 0,
        None => {
            return Err(ApiError::BadRequest(format!(
                "{} has no price for this party yet; {}",
                p.name,
                if may_price { "enter a rate" } else { "ask the office to set its price" }
            )));
        }
    };
    if !(0..=MAX_RATE).contains(&rate) {
        return Err(ApiError::BadRequest("the rate is not valid".into()));
    }
    let mut reason = text(&l.price_reason, 300)?;
    if changed && offline && reason.is_none() {
        reason = Some(PHONE_REASON.into());
    }
    if changed && !offline {
        let tax = prices::Tax { name: p.name.clone(), unit: p.unit.clone(), gst_bp: p.gst_bp, mrp: p.mrp };
        if let Some(msg) = prices::mrp_problem(rate, &mode, &tax) {
            return Err(ApiError::BadRequest(msg));
        }
    }
    let scheme = cmp.best.map(|i| &cmp.schemes[i]);
    Ok(NewLine {
        product_id: l.product_id.clone(),
        qty: l.qty,
        free_qty: cmp.free_qty,
        unit: p.unit,
        gst_bp: p.gst_bp,
        list_rate: list,
        rate,
        discount_bp: discount,
        scheme_id: scheme.map(|s| s.id.clone()),
        scheme_text: scheme.map(Scheme::text),
        changed,
        price_reason: if changed { reason } else { None },
        amount: amount_of(rate, &mode, p.gst_bp, l.qty, discount),
        gst_mode: mode,
        note: text(&l.note, 300)?,
    })
}

#[derive(Deserialize)]
pub struct QuoteQuery {
    workspace_id: Option<String>,
    party_id: String,
    product_id: String,
    qty: Option<i64>,
}

/// What the order form shows for one line.
pub async fn quote(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<QuoteQuery>) -> ApiResult<Json<Value>> {
    let ws = q.workspace_id.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| ctx.workspace_id.clone());
    let qty = q.qty.unwrap_or(1000);
    if qty <= 0 || qty > MAX_QTY {
        return Err(ApiError::BadRequest("the quantity is not valid".into()));
    }
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let co = acc.co(&ws).ok_or(ApiError::NotFound)?;
                if !co.ctx.perms.allows("sales", "create") && !co.ctx.perms.allows("sales", "view") {
                    return Err(ApiError::Forbidden);
                }
                let scope = co.ctx.perms.scope("sales", "create").or(co.ctx.perms.scope("sales", "view")).ok_or(ApiError::Forbidden)?;
                if !PartyScope::new(&co.ctx, scope).allows_party(c, &ws, &q.party_id)? {
                    return Err(ApiError::NotFound);
                }
                let p = product_info(c, &ws, &q.product_id)?.ok_or(ApiError::NotFound)?;
                let today = books::india_today(now_ms());
                let sees = co.ctx.perms.allows("prices", "view");
                let mut stock = Stock::default();
                let closing = product_closing(c, &ws, &q.product_id)?;
                let mut out = json!({
                    "company": { "id": ws, "name": co.name },
                    "product": { "id": q.product_id, "name": p.name, "unit": p.unit, "gst_rate_bp": p.gst_bp, "mrp_paise": p.mrp, "hidden": p.hidden },
                    "qty": qty,
                    "sees_prices": sees,
                    "free_stock": stock.free(c, &ws, &q.product_id, closing)?,
                });
                let cmp = compute(c, &ws, &q.party_id, &q.product_id, qty, &today, p.gst_bp)?;
                out["free_qty"] = json!(cmp.free_qty);
                out["scheme"] = cmp.best.map(|i| cmp.schemes[i].json()).unwrap_or(Value::Null);
                if sees {
                    let list_before = cmp.resolved.as_ref().and_then(|r| r.entry.price.map(|x| both_sides(x, &r.entry.gst_mode, p.gst_bp).0.unwrap_or(x)));
                    out["price"] = cmp.resolved.as_ref().map(|r| r.json(p.gst_bp)).unwrap_or(Value::Null);
                    out["schemes"] = json!(cmp.schemes.iter().enumerate().map(|(i, s)| {
                        let mut v = s.json();
                        v["best"] = json!(Some(i) == cmp.best);
                        v["effective_before_gst_paise"] = json!(s.effective(list_before, p.gst_bp, qty).map(|e| div_round(e, 1_000_000)));
                        v["free_for_qty"] = json!(s.free_for(qty));
                        v
                    }).collect::<Vec<_>>());
                    out["gst_mode"] = json!(cmp.gst_mode);
                    out["list_rate_paise"] = json!(cmp.list_rate);
                    out["rate_paise"] = json!(cmp.list_rate);
                    out["discount_bp"] = json!(cmp.discount_bp);
                    out["amount_paise"] = json!(cmp.list_rate.map(|r| amount_of(r, &cmp.gst_mode, p.gst_bp, qty, cmp.discount_bp)));
                    out["previous"] = prices::previous_price(c, &ws, &q.party_id, &q.product_id)?;
                }
                Ok(Json(out))
            })
        })
        .await
}

// ---------- writing documents ----------

#[derive(Deserialize, Clone)]
pub struct PartIn {
    workspace_id: Option<String>,
    party_id: String,
    invoice_guid: Option<String>,
    #[serde(default)]
    lines: Vec<LineIn>,
}

#[derive(Deserialize)]
pub struct DocInput {
    id: Option<String>,
    kind: Option<String>,
    doc_date: Option<String>,
    valid_until: Option<String>,
    follow_up_on: Option<String>,
    notes: Option<String>,
    return_reason: Option<String>,
    salesperson_id: Option<String>,
    source_id: Option<String>,
    #[serde(default)]
    submit: bool,
    #[serde(default)]
    offline: bool,
    parts: Option<Vec<PartIn>>,
    version: Option<i64>,
}

struct CleanPart {
    ws: String,
    party_id: String,
    invoice_guid: Option<String>,
    lines: Vec<NewLine>,
}

/// Check every part: a business the person may write sales in, a party in their scope there,
/// products of that business. One part per business.
fn clean_parts(c: &Connection, acc: &Access, anchor: &str, kind: &str, parts: &[PartIn], day: &str, offline: bool) -> ApiResult<Vec<CleanPart>> {
    if parts.is_empty() {
        return Err(ApiError::BadRequest("choose the party".into()));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in parts {
        let ws = p.workspace_id.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| anchor.to_string());
        if !seen.insert(ws.clone()) {
            return Err(ApiError::BadRequest("put each company's lines together: one part per company".into()));
        }
        let co = acc.co(&ws).ok_or(ApiError::NotFound)?;
        let scope = co.ctx.perms.scope("sales", "create").ok_or(ApiError::Forbidden)?;
        let live: bool = c.query_row(
            "SELECT EXISTS (SELECT 1 FROM party WHERE id = ?1 AND workspace_id = ?2 AND archived_at IS NULL)",
            params![p.party_id, ws],
            |r| r.get(0),
        )?;
        if !live || !PartyScope::new(&co.ctx, scope).allows_party(c, &ws, &p.party_id)? {
            return Err(ApiError::NotFound);
        }
        if kind != "enquiry" && p.lines.is_empty() {
            return Err(ApiError::BadRequest(format!("add at least one product for {}", co.name)));
        }
        if p.lines.len() > MAX_LINES {
            return Err(ApiError::BadRequest(format!("keep it under {MAX_LINES} lines")));
        }
        let may_price = co.ctx.perms.allows("prices", "view");
        let mut lines = Vec::new();
        for l in &p.lines {
            lines.push(price_line(c, &ws, &p.party_id, day, kind, l, may_price, offline)?);
        }
        let invoice_guid = if kind == "return" { text(&p.invoice_guid, 100)? } else { None };
        if let Some(g) = &invoice_guid {
            let ok: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM tally_voucher WHERE workspace_id = ?1 AND guid = ?2)", params![ws, g], |r| r.get(0))?;
            if !ok {
                return Err(ApiError::BadRequest("that Tally invoice is not in this company's copy".into()));
            }
        }
        out.push(CleanPart { ws, party_id: p.party_id.clone(), invoice_guid, lines });
    }
    Ok(out)
}

fn insert_line(tx: &Transaction<'_>, doc: &str, part: &str, no: i64, l: &NewLine, me: &str, now: i64) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO sales_line (id, doc_id, part_id, line_no, product_id, qty, free_qty, unit, gst_mode, gst_rate_bp, list_rate_paise,
            rate_paise, discount_bp, scheme_id, scheme_text, price_changed_by, price_changed_at, price_reason, amount_paise, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
        params![
            new_id(), doc, part, no, l.product_id, l.qty, l.free_qty, l.unit, l.gst_mode, l.gst_bp, l.list_rate, l.rate, l.discount_bp,
            l.scheme_id, l.scheme_text, l.changed.then_some(me), l.changed.then_some(now), l.price_reason, l.amount, l.note
        ],
    )?;
    Ok(())
}

/// Replace the document's parts and lines. A part keeps its ID while its business stays.
fn write_parts(tx: &Transaction<'_>, doc: &str, parts: &[CleanPart], me: &str, now: i64) -> rusqlite::Result<()> {
    let old: HashMap<String, String> = tx
        .prepare("SELECT workspace_id, id FROM sales_doc_part WHERE doc_id = ?1")?
        .query_map([doc], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    tx.execute("DELETE FROM sales_line WHERE doc_id = ?1", [doc])?;
    let keep: HashSet<&str> = parts.iter().map(|p| p.ws.as_str()).collect();
    for (ws, id) in &old {
        if !keep.contains(ws.as_str()) {
            tx.execute("DELETE FROM sales_doc_part WHERE id = ?1", [id])?;
        }
    }
    let mut no = 0;
    for p in parts {
        let pid = match old.get(&p.ws) {
            Some(id) => {
                tx.execute("UPDATE sales_doc_part SET party_id = ?2, invoice_guid = ?3 WHERE id = ?1", params![id, p.party_id, p.invoice_guid])?;
                id.clone()
            }
            None => {
                let id = new_id();
                tx.execute(
                    "INSERT INTO sales_doc_part (id, doc_id, workspace_id, party_id, invoice_guid) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, doc, p.ws, p.party_id, p.invoice_guid],
                )?;
                id
            }
        };
        for l in &p.lines {
            no += 1;
            insert_line(tx, doc, &pid, no, l, me, now)?;
        }
    }
    Ok(())
}

fn next_number(c: &Connection, org: &str, kind: &str, fy: &str) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT IFNULL(MAX(number), 0) + 1 FROM sales_doc WHERE organisation_id = ?1 AND kind = ?2 AND fy = ?3",
        params![org, kind, fy],
        |r| r.get(0),
    )
}

/// The salesperson named, if they work in one of the parts' businesses; else the first party's
/// salesperson, else the person writing.
fn pick_salesperson(c: &Connection, given: &Option<String>, parts: &[CleanPart], me: &str) -> ApiResult<String> {
    if let Some(sp) = given.as_deref().filter(|s| !s.is_empty()) {
        for p in parts {
            let ok: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM workspace_member WHERE workspace_id = ?1 AND user_id = ?2 AND status = 'active')",
                params![p.ws, sp],
                |r| r.get(0),
            )?;
            if ok {
                return Ok(sp.to_string());
            }
        }
        return Err(ApiError::BadRequest("that salesperson does not work in these companies".into()));
    }
    if let Some(p) = parts.first()
        && let Some(sp) = c.query_row("SELECT salesperson_id FROM party WHERE id = ?1", [&p.party_id], |r| r.get::<_, Option<String>>(0))?
    {
        return Ok(sp);
    }
    Ok(me.to_string())
}

pub async fn create_doc(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<DocInput>) -> ApiResult<Json<Value>> {
    let kind = b.kind.clone().unwrap_or_default();
    if !KINDS.contains(&kind.as_str()) {
        return Err(ApiError::BadRequest("choose enquiry, quotation, order or return".into()));
    }
    let id = client_id(&b.id)?;
    let anchor = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                // Sent again by a phone that did not hear the answer: the same document, once.
                if let Some(owner) = tx.query_row("SELECT created_by FROM sales_doc WHERE id = ?1", [&id], |r| r.get::<_, String>(0)).optional()? {
                    return if owner == me { Ok(Json(full_doc(tx, &acc, &id)?)) } else { Err(ApiError::Conflict("this ID is already used".into())) };
                }
                let now = now_ms();
                let doc_date = date_opt(&b.doc_date)?.unwrap_or_else(|| books::india_today(now));
                let fy = fy_of(&doc_date).ok_or_else(|| ApiError::BadRequest("dates must be YYYY-MM-DD".into()))?;
                let valid_until = date_opt(&b.valid_until)?.filter(|_| kind == "quotation");
                let follow_up_on = date_opt(&b.follow_up_on)?;
                let notes = text(&b.notes, 2000)?;
                let return_reason = if kind == "return" { text(&b.return_reason, 500)? } else { None };
                let parts = clean_parts(tx, &acc, &anchor, &kind, b.parts.as_deref().unwrap_or(&[]), &doc_date, b.offline)?;
                let salesperson = pick_salesperson(tx, &b.salesperson_id, &parts, &me)?;
                let source = match b.source_id.as_deref().filter(|s| !s.is_empty()) {
                    Some(src) => Some(visible_doc(tx, &acc, src)?.id),
                    None => None,
                };
                let number = next_number(tx, &acc.org, &kind, &fy)?;
                let status = if kind == "enquiry" { "open" } else { "draft" };
                tx.execute(
                    "INSERT INTO sales_doc (id, organisation_id, kind, fy, number, doc_date, valid_until, follow_up_on, status, source_id,
                        salesperson_id, notes, return_reason, offline, created_at, created_by, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?15, ?16)",
                    params![id, acc.org, kind, fy, number, doc_date, valid_until, follow_up_on, status, source, salesperson, notes, return_reason, b.offline, now, me],
                )?;
                write_parts(tx, &id, &parts, &me, now)?;
                let changed = parts.iter().flat_map(|p| &p.lines).filter(|l| l.changed).count();
                ctx.audit(tx, "sales.doc_created", "sales_doc", Some(&id), json!({
                    "kind": kind, "label": label(&kind, &fy, number, 0), "offline": b.offline,
                    "companies": parts.iter().map(|p| p.ws.clone()).collect::<Vec<_>>(), "prices_changed": changed,
                }))?;
                if b.submit && kind != "enquiry" {
                    submit(tx, &ctx, &acc, &id)?;
                }
                Ok(Json(full_doc(tx, &acc, &id)?))
            })
        })
        .await
}

/// Reasons an order waits for approval: credit limit, overdue bills, phone prices.
fn approval_reasons(c: &Connection, acc: &Access, d: &Doc) -> ApiResult<Vec<String>> {
    let mut out = Vec::new();
    let limit_days = overdue_limit(c, &d.org)?;
    let today = books::india_today(now_ms());
    let all = PartyScope { scope: Scope::Workspace, user_id: String::new(), branches: vec![] };
    for p in &d.parts {
        let company = company_tag(acc, c, &p.ws)?["name"].as_str().unwrap_or_default().to_string();
        let (b, g) = part_totals(p);
        let with_gst = b + g;
        let limit: Option<i64> = c.query_row("SELECT credit_limit_paise FROM party WHERE id = ?1", [&p.party_id], |r| r.get(0))?;
        let bills = match party_ledger_name(c, &p.ws, &p.party_id)? {
            Some(ledger) => books::open_bills(c, &p.ws, &all, Some(true), Some(&ledger), &today)?,
            None => vec![],
        };
        let outstanding: i64 = bills.iter().map(|b| b.pending).sum();
        if let Some(lim) = limit
            && outstanding + with_gst > lim
        {
            out.push(format!(
                "{} ({company}) is over the credit limit of {}: {} outstanding + {} on this order",
                p.party_name,
                inr(lim),
                inr(outstanding),
                inr(with_gst)
            ));
        }
        if let Some(worst) = bills.iter().filter(|b| b.overdue_days > limit_days).max_by_key(|b| b.overdue_days) {
            out.push(format!(
                "{} ({company}) has bill {} overdue by {} days (limit {limit_days})",
                p.party_name, worst.bill, worst.overdue_days
            ));
        }
    }
    if d.parts.iter().flat_map(|p| &p.lines).any(|l| l.price_reason.as_deref() == Some(PHONE_REASON)) {
        out.push(PHONE_APPROVAL.into());
    }
    Ok(out)
}

/// Send a draft on: a quotation is sent, a return is submitted, an order is checked for credit
/// and confirmed or left waiting for approval.
fn submit(tx: &Transaction<'_>, ctx: &WsCtx, acc: &Access, id: &str) -> ApiResult<()> {
    let d = load_doc(tx, id)?.ok_or(ApiError::NotFound)?;
    if d.status != "draft" || d.replaced_by.is_some() {
        return Err(ApiError::Conflict("only a draft can be sent".into()));
    }
    if d.parts.iter().all(|p| p.lines.is_empty()) {
        return Err(ApiError::BadRequest("add at least one product".into()));
    }
    let (status, reasons) = match d.kind.as_str() {
        "quotation" => ("sent", vec![]),
        "return" => ("submitted", vec![]),
        "order" => {
            let r = approval_reasons(tx, acc, &d)?;
            (if r.is_empty() { "confirmed" } else { "waiting_approval" }, r)
        }
        _ => return Err(ApiError::Conflict("an enquiry is not sent; make a quotation from it".into())),
    };
    let now = now_ms();
    tx.execute(
        "UPDATE sales_doc SET status = ?2, approval_reasons = ?3, submitted_at = ?4, updated_at = ?4, updated_by = ?5, version = version + 1 WHERE id = ?1",
        params![id, status, (!reasons.is_empty()).then(|| json!(reasons).to_string()), now, ctx.auth.user_id],
    )?;
    ctx.audit(tx, "sales.doc_submitted", "sales_doc", Some(id), json!({ "status": status, "approval_reasons": reasons }))?;
    Ok(())
}

pub async fn list_docs(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let mut cond = vec![format!("d.organisation_id = ?1 AND {}", acc.vis_sql())];
                let mut args: Vec<String> = vec![acc.org.clone()];
                let mut arg = |v: String, cond: &mut Vec<String>, sql: &str| {
                    args.push(v);
                    cond.push(sql.replace('?', &format!("?{}", args.len())));
                };
                if let Some(k) = q.kind.as_deref().filter(|k| !k.is_empty()) {
                    if !KINDS.contains(&k) {
                        return Err(ApiError::BadRequest("unknown kind".into()));
                    }
                    arg(k.into(), &mut cond, "d.kind = ?");
                }
                match q.status.as_deref().unwrap_or("") {
                    "" | "all" => {}
                    "active" => cond.push("d.status NOT IN ('cancelled', 'closed', 'lost', 'quoted', 'accepted') AND d.replaced_by IS NULL".into()),
                    s @ ("draft" | "open" | "quoted" | "lost" | "sent" | "accepted" | "submitted" | "waiting_approval" | "confirmed" | "received"
                    | "closed" | "cancelled") => arg(s.into(), &mut cond, "d.status = ?"),
                    _ => return Err(ApiError::BadRequest("unknown status".into())),
                }
                if let Some(p) = q.party_id.clone().filter(|p| !p.is_empty()) {
                    arg(p, &mut cond, "EXISTS (SELECT 1 FROM sales_doc_part x WHERE x.doc_id = d.id AND x.party_id = ?)");
                }
                if let Some(w) = q.workspace_id.clone().filter(|w| !w.is_empty()) {
                    arg(w, &mut cond, "EXISTS (SELECT 1 FROM sales_doc_part x WHERE x.doc_id = d.id AND x.workspace_id = ?)");
                }
                if let Some(t) = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    let digits: String = t.rsplit('/').next().unwrap_or("").chars().take_while(char::is_ascii_digit).collect();
                    let t = t.replace(['%', '_'], "");
                    let n = digits.parse::<i64>().unwrap_or(-1);
                    arg(format!("%{t}%"), &mut cond, &format!(
                        "(d.notes LIKE ? OR d.number = {n} OR EXISTS (SELECT 1 FROM sales_doc_part x JOIN party y ON y.id = x.party_id WHERE x.doc_id = d.id AND y.name LIKE ?))"
                    ));
                }
                let where_ = cond.join(" AND ");
                let ids: Vec<String> = c
                    .prepare(&format!("SELECT d.id FROM sales_doc d WHERE {where_} ORDER BY d.doc_date DESC, d.created_at DESC LIMIT 500"))?
                    .query_map(rusqlite::params_from_iter(args.iter()), |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let today = books::india_today(now_ms());
                let mut rows = Vec::new();
                for id in ids {
                    if let Some(d) = load_doc(c, &id)? {
                        rows.push(summary(c, &acc, &d, &today)?);
                    }
                }
                let can_create = acc.cos.iter().any(|co| co.ctx.perms.allows("sales", "create"));
                Ok(Json(json!({ "docs": rows, "can_create": can_create })))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    kind: Option<String>,
    status: Option<String>,
    q: Option<String>,
    party_id: Option<String>,
    workspace_id: Option<String>,
}

pub async fn get_doc(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                Ok(Json(full_doc(c, &acc, &id)?))
            })
        })
        .await
}

pub async fn update_doc(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>, Json(b): Json<DocInput>) -> ApiResult<Json<Value>> {
    let anchor = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let d = visible_doc(tx, &acc, &id)?;
                if !d.editable() {
                    return Err(ApiError::Conflict(format!("this {} is {} and can no longer be changed", d.kind, d.status)));
                }
                match b.version {
                    None => return Err(ApiError::BadRequest("send the version you are changing".into())),
                    Some(v) if v != d.version => return Err(ApiError::Conflict("someone else changed this document. Open it again to see the latest.".into())),
                    _ => {}
                }
                if !acc.may_change(tx, &d)? {
                    return Err(ApiError::Forbidden);
                }
                let now = now_ms();
                let doc_date = match date_opt(&b.doc_date)? {
                    Some(x) => x,
                    None => d.doc_date.clone(),
                };
                if fy_of(&doc_date) != Some(d.fy.clone()) {
                    return Err(ApiError::BadRequest("the date must stay in the same financial year as the number".into()));
                }
                let keep = |new: &Option<String>, old: &Option<String>, max: usize| -> ApiResult<Option<String>> {
                    if new.is_some() { text(new, max) } else { Ok(old.clone()) }
                };
                let keep_date = |new: &Option<String>, old: &Option<String>| -> ApiResult<Option<String>> {
                    if new.is_some() { date_opt(new) } else { Ok(old.clone()) }
                };
                let valid_until = keep_date(&b.valid_until, &d.valid_until)?.filter(|_| d.kind == "quotation");
                let follow_up_on = keep_date(&b.follow_up_on, &d.follow_up_on)?;
                let notes = keep(&b.notes, &d.notes, 2000)?;
                let return_reason = if d.kind == "return" { keep(&b.return_reason, &d.return_reason, 500)? } else { None };
                let parts_changed = b.parts.is_some();
                if let Some(parts_in) = &b.parts {
                    let parts = clean_parts(tx, &acc, &anchor, &d.kind, parts_in, &doc_date, false)?;
                    if d.created_by != me {
                        for p in &parts {
                            if !acc.allows(tx, &p.ws, &p.party_id, "sales", "edit")? {
                                return Err(ApiError::Forbidden);
                            }
                        }
                    }
                    write_parts(tx, &id, &parts, &me, now)?;
                }
                let salesperson = match b.salesperson_id.as_deref().filter(|s| !s.is_empty()) {
                    Some(_) => {
                        let fresh = load_parts(tx, "pt.doc_id = ?1", &id)?;
                        let cp: Vec<CleanPart> = fresh.iter().map(|p| CleanPart { ws: p.ws.clone(), party_id: p.party_id.clone(), invoice_guid: None, lines: vec![] }).collect();
                        Some(pick_salesperson(tx, &b.salesperson_id, &cp, &me)?)
                    }
                    None => d.salesperson_id.clone(),
                };
                tx.execute(
                    "UPDATE sales_doc SET doc_date = ?2, valid_until = ?3, follow_up_on = ?4, notes = ?5, return_reason = ?6, salesperson_id = ?7,
                        updated_at = ?8, updated_by = ?9, version = version + 1 WHERE id = ?1",
                    params![id, doc_date, valid_until, follow_up_on, notes, return_reason, salesperson, now, me],
                )?;
                let before = d.parts.iter().map(part_totals).fold(0, |a, (x, _)| a + x);
                let after: i64 = tx.query_row("SELECT IFNULL(SUM(amount_paise), 0) FROM sales_line WHERE doc_id = ?1", [&id], |r| r.get(0))?;
                ctx.audit(tx, "sales.doc_changed", "sales_doc", Some(&id), json!({ "lines_replaced": parts_changed, "before_gst": [before, after] }))?;
                if b.submit {
                    submit(tx, &ctx, &acc, &id)?;
                }
                Ok(Json(full_doc(tx, &acc, &id)?))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct ActionInput {
    reason: Option<String>,
    note: Option<String>,
    to: Option<String>,
    version: Option<i64>,
}

/// Copy a document's parts and lines (prices kept as they are) into a new document.
#[allow(clippy::too_many_arguments)]
fn copy_doc(tx: &Transaction<'_>, src: &Doc, kind: &str, fy: &str, number: i64, revision: i64, source: Option<&str>, doc_date: &str, me: &str, now: i64) -> ApiResult<String> {
    let id = new_id();
    let status = if kind == "enquiry" { "open" } else { "draft" };
    let valid_until = if kind == "quotation" { src.valid_until.clone() } else { None };
    tx.execute(
        "INSERT INTO sales_doc (id, organisation_id, kind, fy, number, revision, doc_date, valid_until, follow_up_on, status, source_id,
            salesperson_id, notes, return_reason, offline, created_at, created_by, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, NULL, 0, ?14, ?15, ?14, ?15)",
        params![id, src.org, kind, fy, number, revision, doc_date, valid_until, src.follow_up_on, status, source, src.salesperson_id, src.notes, now, me],
    )?;
    let mut no = 0;
    for p in &src.parts {
        let pid = new_id();
        tx.execute(
            "INSERT INTO sales_doc_part (id, doc_id, workspace_id, party_id, invoice_guid) VALUES (?1, ?2, ?3, ?4, NULL)",
            params![pid, id, p.ws, p.party_id],
        )?;
        for l in &p.lines {
            no += 1;
            tx.execute(
                "INSERT INTO sales_line (id, doc_id, part_id, line_no, product_id, qty, free_qty, unit, gst_mode, gst_rate_bp, list_rate_paise,
                    rate_paise, discount_bp, scheme_id, scheme_text, price_changed_by, price_changed_at, price_reason, amount_paise, note)
                 SELECT ?1, ?2, ?3, ?4, product_id, qty, free_qty, unit, gst_mode, gst_rate_bp, list_rate_paise, rate_paise, discount_bp,
                    scheme_id, scheme_text, price_changed_by, price_changed_at, price_reason, amount_paise, note
                 FROM sales_line WHERE id = ?5",
                params![new_id(), id, pid, no, l.id],
            )?;
        }
    }
    Ok(id)
}

/// submit | approve | convert | revise | lose | cancel | receive | close
pub async fn doc_action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id, action)): Path<(String, String, String)>,
    body: Option<Json<ActionInput>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let d = visible_doc(tx, &acc, &id)?;
                if b.version.is_some_and(|v| v != d.version) {
                    return Err(ApiError::Conflict("someone else changed this document. Open it again to see the latest.".into()));
                }
                let now = now_ms();
                let note = text(&b.note, 500)?;
                let reason = text(&b.reason, 300)?;
                let (k, st) = (d.kind.as_str(), d.status.as_str());
                let set = |status: &str| -> ApiResult<()> {
                    tx.execute(
                        "UPDATE sales_doc SET status = ?2, updated_at = ?3, updated_by = ?4, version = version + 1 WHERE id = ?1",
                        params![id, status, now, me],
                    )?;
                    Ok(())
                };
                let mut result_id = id.clone();
                let mut detail = json!({ "reason": reason, "note": note });
                match action.as_str() {
                    "submit" => {
                        if !acc.may_change(tx, &d)? {
                            return Err(ApiError::Forbidden);
                        }
                        submit(tx, &ctx, &acc, &id)?;
                        return Ok(Json(full_doc(tx, &acc, &id)?));
                    }
                    "approve" => {
                        if k != "order" || st != "waiting_approval" {
                            return Err(ApiError::Conflict("only an order waiting for approval can be approved".into()));
                        }
                        if !acc.every(tx, &d, "sales", "approve")? {
                            return Err(ApiError::Forbidden);
                        }
                        tx.execute(
                            "UPDATE sales_doc SET status = 'confirmed', approved_by = ?2, approved_at = ?3, approval_note = ?4, updated_at = ?3,
                                updated_by = ?2, version = version + 1 WHERE id = ?1",
                            params![id, me, now, note],
                        )?;
                        detail["approval_reasons"] = json!(d.approval_reasons);
                    }
                    "convert" => {
                        let to = b.to.as_deref().unwrap_or("");
                        match (k, to) {
                            ("enquiry", "quotation") if st == "open" => {}
                            ("quotation", "order") if matches!(st, "draft" | "sent") && d.replaced_by.is_none() => {}
                            ("enquiry", "quotation") | ("quotation", "order") => {
                                return Err(ApiError::Conflict(format!("this {k} is {st} and cannot be converted")));
                            }
                            _ => return Err(ApiError::BadRequest("convert an enquiry to a quotation, or a quotation to an order".into())),
                        }
                        if !acc.every(tx, &d, "sales", "create")? {
                            return Err(ApiError::Forbidden);
                        }
                        if d.parts.iter().all(|p| p.lines.is_empty()) {
                            return Err(ApiError::BadRequest("add the products to the enquiry first".into()));
                        }
                        let today = books::india_today(now);
                        let fy = fy_of(&today).unwrap_or_default();
                        let number = next_number(tx, &d.org, to, &fy)?;
                        let new = copy_doc(tx, &d, to, &fy, number, 0, Some(&id), &today, &me, now)?;
                        set(if k == "enquiry" { "quoted" } else { "accepted" })?;
                        ctx.audit(tx, "sales.doc_created", "sales_doc", Some(&new), json!({ "kind": to, "label": label(to, &fy, number, 0), "from": d.label() }))?;
                        detail["to"] = json!(new);
                        result_id = new;
                    }
                    "revise" => {
                        if k != "quotation" || !matches!(st, "draft" | "sent") || d.replaced_by.is_some() {
                            return Err(ApiError::Conflict("only the latest draft or sent quotation can be revised".into()));
                        }
                        if !acc.may_change(tx, &d)? {
                            return Err(ApiError::Forbidden);
                        }
                        let rev: i64 = tx.query_row(
                            "SELECT MAX(revision) + 1 FROM sales_doc WHERE organisation_id = ?1 AND kind = 'quotation' AND fy = ?2 AND number = ?3",
                            params![d.org, d.fy, d.number],
                            |r| r.get(0),
                        )?;
                        let new = copy_doc(tx, &d, "quotation", &d.fy, d.number, rev, d.source_id.as_deref(), &d.doc_date, &me, now)?;
                        tx.execute(
                            "UPDATE sales_doc SET replaced_by = ?2, updated_at = ?3, updated_by = ?4, version = version + 1 WHERE id = ?1",
                            params![id, new, now, me],
                        )?;
                        ctx.audit(tx, "sales.doc_created", "sales_doc", Some(&new), json!({ "kind": "quotation", "label": label("quotation", &d.fy, d.number, rev), "revises": d.label() }))?;
                        detail["to"] = json!(new);
                        result_id = new;
                    }
                    "lose" => {
                        if k != "enquiry" || st != "open" {
                            return Err(ApiError::Conflict("only an open enquiry can be marked lost".into()));
                        }
                        if !acc.may_change(tx, &d)? {
                            return Err(ApiError::Forbidden);
                        }
                        let r = reason.clone().ok_or_else(|| ApiError::BadRequest("say why it was lost".into()))?;
                        tx.execute(
                            "UPDATE sales_doc SET status = 'lost', cancel_reason = ?2, cancelled_by = ?3, cancelled_at = ?4, updated_at = ?4,
                                updated_by = ?3, version = version + 1 WHERE id = ?1",
                            params![id, r, me, now],
                        )?;
                    }
                    "cancel" => {
                        cancel_allowed(tx, &acc, &d)??;
                        let r = reason.clone().ok_or_else(|| ApiError::BadRequest("say why you are cancelling it".into()))?;
                        tx.execute(
                            "UPDATE sales_doc SET status = 'cancelled', cancel_reason = ?2, cancelled_by = ?3, cancelled_at = ?4, updated_at = ?4,
                                updated_by = ?3, version = version + 1 WHERE id = ?1",
                            params![id, r, me, now],
                        )?;
                    }
                    "receive" => {
                        if k != "return" || st != "submitted" {
                            return Err(ApiError::Conflict("only a submitted return can be marked received".into()));
                        }
                        for p in &d.parts {
                            if !(acc.allows(tx, &p.ws, &p.party_id, "inventory", "edit")? || acc.allows(tx, &p.ws, &p.party_id, "sales", "approve")?) {
                                return Err(ApiError::Forbidden);
                            }
                        }
                        tx.execute(
                            "UPDATE sales_doc SET status = 'received', received_by = ?2, received_at = ?3, updated_at = ?3, updated_by = ?2,
                                version = version + 1 WHERE id = ?1",
                            params![id, me, now],
                        )?;
                    }
                    "close" => {
                        if !((k == "order" && st == "confirmed") || (k == "return" && st == "received")) {
                            return Err(ApiError::Conflict("only a confirmed order or a received return can be closed".into()));
                        }
                        if !acc.every(tx, &d, "sales", "approve")? {
                            return Err(ApiError::Forbidden);
                        }
                        set("closed")?;
                    }
                    _ => return Err(ApiError::NotFound),
                }
                let verb = match action.as_str() {
                    "approve" => "approved",
                    "convert" => "converted",
                    "revise" => "revised",
                    "lose" => "lost",
                    "cancel" => "cancelled",
                    "receive" => "received",
                    _ => "closed",
                };
                ctx.audit(tx, &format!("sales.doc_{verb}"), "sales_doc", Some(&id), detail)?;
                Ok(Json(full_doc(tx, &acc, &result_id)?))
            })
        })
        .await
}

// ---------- linking Tally invoices ----------

fn voucher_types(c: &Connection, ws: &str, base: &str) -> rusqlite::Result<Vec<String>> {
    let mut v: Vec<String> = c
        .prepare("SELECT name FROM tally_master WHERE workspace_id = ?1 AND kind = 'voucher_type' AND deleted_in_tally = 0 AND parent = ?2")?
        .query_map(params![ws, base], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    v.push(base.to_string());
    Ok(v)
}

fn base_type(kind: &str) -> &'static str {
    if kind == "return" { "Credit Note" } else { "Sales" }
}

fn voucher_items(c: &Connection, ws: &str, guid: &str) -> rusqlite::Result<Vec<Value>> {
    c.prepare("SELECT item, ABS(qty), unit, rate_paise, ABS(amount_paise) FROM tally_voucher_item WHERE workspace_id = ?1 AND voucher_guid = ?2 ORDER BY line_no")?
        .query_map(params![ws, guid], |r| {
            Ok(json!({
                "item": r.get::<_, String>(0)?, "qty": r.get::<_, i64>(1)?, "unit": r.get::<_, Option<String>>(2)?,
                "rate_paise": r.get::<_, Option<i64>>(3)?, "amount_paise": r.get::<_, i64>(4)?,
            }))
        })?
        .collect()
}

fn invoices_json(c: &Connection, acc: &Access, d: &Doc) -> ApiResult<Value> {
    let mut parts = Vec::new();
    for p in &d.parts {
        if !acc.sees_part(c, p)? {
            continue;
        }
        let ledger = party_ledger_name(c, &p.ws, &p.party_id)?;
        let mut suggestions = Vec::new();
        if d.linkable()
            && let Some(ledger) = &ledger
        {
            let types = voucher_types(c, &p.ws, base_type(&d.kind))?;
            let from = books::add_days(&d.doc_date, -3).unwrap_or_default();
            let to = books::add_days(&d.doc_date, 90).unwrap_or_default();
            let marks = (0..types.len()).map(|i| format!("?{}", i + 6)).collect::<Vec<_>>().join(",");
            let sql = format!(
                "SELECT v.guid, v.number, v.vdate, v.voucher_type, v.amount_paise FROM tally_voucher v
                 WHERE v.workspace_id = ?1 AND v.party = ?2 AND v.vdate BETWEEN ?3 AND ?4 AND v.voucher_type IN ({marks})
                   AND v.is_cancelled = 0 AND v.is_optional = 0 AND v.deleted_in_tally = 0
                   AND NOT EXISTS (SELECT 1 FROM sales_voucher_link k WHERE k.workspace_id = v.workspace_id AND k.voucher_guid = v.guid AND k.status = 'confirmed')
                   AND NOT EXISTS (SELECT 1 FROM sales_voucher_link k WHERE k.part_id = ?5 AND k.voucher_guid = v.guid AND k.status = 'rejected')"
            );
            let mut args: Vec<String> = vec![p.ws.clone(), ledger.clone(), from, to, p.id.clone()];
            args.extend(types);
            let rows: Vec<(String, Option<String>, String, String, i64)> = c
                .prepare(&sql)?
                .query_map(rusqlite::params_from_iter(args.iter()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mine: HashSet<&str> = p.lines.iter().filter_map(|l| l.item.as_deref()).collect();
            let mut scored = Vec::new();
            for (guid, number, date, vtype, amount) in rows {
                let items = voucher_items(c, &p.ws, &guid)?;
                let matched: HashSet<&str> = items.iter().filter_map(|i| i["item"].as_str()).filter(|i| mine.contains(i)).collect();
                let score = matched.len() as i64;
                let gap = books::days_between(&d.doc_date, &date).unwrap_or(0).abs();
                scored.push((score, gap, json!({
                    "voucher_guid": guid, "number": number, "date": date, "voucher_type": vtype, "amount_paise": amount,
                    "matching_products": score, "items": items,
                })));
            }
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            suggestions = scored.into_iter().take(5).map(|x| x.2).collect();
        }
        parts.push(json!({
            "part_id": p.id,
            "company": company_tag(acc, c, &p.ws)?,
            "party": { "id": p.party_id, "name": p.party_name },
            "ledger": ledger,
            "links": links_json(c, p)?,
            "suggestions": suggestions,
            "can_decide": d.linkable() && acc.allows(c, &p.ws, &p.party_id, "sales", "approve")?,
        }));
    }
    Ok(json!({ "doc_id": d.id, "label": d.label(), "kind": d.kind, "status": d.status, "parts": parts, "freshness_note": "Suggestions come from the Tally copy; sync to see new invoices." }))
}

pub async fn doc_invoices(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let d = visible_doc(c, &acc, &id)?;
                Ok(Json(invoices_json(c, &acc, &d)?))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct Decision {
    part_id: String,
    voucher_guid: String,
    decision: String,
}

pub async fn decide_invoice(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>, Json(b): Json<Decision>) -> ApiResult<Json<Value>> {
    if !matches!(b.decision.as_str(), "confirm" | "reject") {
        return Err(ApiError::BadRequest("decide confirm or reject".into()));
    }
    let me = ctx.auth.user_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let d = visible_doc(tx, &acc, &id)?;
                let p = d.parts.iter().find(|p| p.id == b.part_id).ok_or(ApiError::NotFound)?;
                if !acc.sees_part(tx, p)? {
                    return Err(ApiError::NotFound);
                }
                if !acc.allows(tx, &p.ws, &p.party_id, "sales", "approve")? {
                    return Err(ApiError::Forbidden);
                }
                if !d.linkable() {
                    return Err(ApiError::Conflict(format!("Tally vouchers cannot be linked to this {} while it is {}", d.kind, d.status)));
                }
                let prev: Option<String> = tx
                    .query_row("SELECT status FROM sales_voucher_link WHERE part_id = ?1 AND voucher_guid = ?2", params![p.id, b.voucher_guid], |r| r.get(0))
                    .optional()?;
                let status = if b.decision == "confirm" {
                    let v: Option<(String, Option<String>, bool, bool, bool)> = tx
                        .query_row(
                            "SELECT voucher_type, party, is_cancelled, is_optional, deleted_in_tally FROM tally_voucher WHERE workspace_id = ?1 AND guid = ?2",
                            params![p.ws, b.voucher_guid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                        )
                        .optional()?;
                    let (vtype, party, cancelled, optional, deleted) = v.ok_or_else(|| ApiError::BadRequest("that voucher is not in this company's Tally copy".into()))?;
                    if cancelled || optional || deleted {
                        return Err(ApiError::BadRequest("that voucher is cancelled, optional or deleted in Tally".into()));
                    }
                    if !voucher_types(tx, &p.ws, base_type(&d.kind))?.contains(&vtype) {
                        return Err(ApiError::BadRequest(format!("a {vtype} voucher cannot be linked here; it must be {}", base_type(&d.kind))));
                    }
                    let ledger = party_ledger_name(tx, &p.ws, &p.party_id)?;
                    if ledger.is_none() || ledger != party {
                        return Err(ApiError::BadRequest(format!("that voucher is for another party, not {}", p.party_name)));
                    }
                    let elsewhere: bool = tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM sales_voucher_link WHERE workspace_id = ?1 AND voucher_guid = ?2 AND status = 'confirmed' AND part_id <> ?3)",
                        params![p.ws, b.voucher_guid, p.id],
                        |r| r.get(0),
                    )?;
                    if elsewhere {
                        return Err(ApiError::Conflict("that voucher is already linked to another document".into()));
                    }
                    "confirmed"
                } else {
                    "rejected"
                };
                tx.execute(
                    "INSERT INTO sales_voucher_link (part_id, workspace_id, voucher_guid, status, decided_by, decided_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (part_id, voucher_guid) DO UPDATE SET status = ?4, decided_by = ?5, decided_at = ?6",
                    params![p.id, p.ws, b.voucher_guid, status, me, now_ms()],
                )?;
                let action = match (status, prev.as_deref()) {
                    ("confirmed", _) => "sales.invoice_linked",
                    (_, Some("confirmed")) => "sales.invoice_unlinked",
                    _ => "sales.invoice_rejected",
                };
                ctx.audit(tx, action, "sales_doc", Some(&id), json!({ "part_id": p.id, "workspace_id": p.ws, "voucher_guid": b.voucher_guid }))?;
                let d = visible_doc(tx, &acc, &id)?;
                Ok(Json(invoices_json(tx, &acc, &d)?))
            })
        })
        .await
}

// ---------- pending lines ----------

#[derive(Deserialize, Default)]
pub struct PendingQuery {
    workspace_id: Option<String>,
    party_id: Option<String>,
    product_id: Option<String>,
}

/// Lines of confirmed orders not yet fully invoiced, across the companies the person sees.
pub async fn pending(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<PendingQuery>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let mut stock = Stock::default();
                let mut rows = Vec::new();
                for co in &acc.cos {
                    let ws = &co.ctx.workspace_id;
                    if q.workspace_id.as_deref().is_some_and(|w| !w.is_empty() && w != ws) {
                        continue;
                    }
                    let Some(scope) = co.ctx.perms.scope("sales", "view") else { continue };
                    let ps = PartyScope::new(&co.ctx, scope);
                    let parts = load_parts(
                        c,
                        &format!(
                            "pt.workspace_id = ?1 AND pt.doc_id IN (SELECT id FROM sales_doc WHERE kind = 'order' AND status = 'confirmed') AND {}",
                            ps.sql()
                        ),
                        ws,
                    )?;
                    for p in &parts {
                        if q.party_id.as_deref().is_some_and(|x| !x.is_empty() && x != p.party_id) {
                            continue;
                        }
                        let (kind, fy, number, revision, date): (String, String, i64, i64, String) = c.query_row(
                            "SELECT d.kind, d.fy, d.number, d.revision, d.doc_date FROM sales_doc d JOIN sales_doc_part pt ON pt.doc_id = d.id WHERE pt.id = ?1",
                            [&p.id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                        )?;
                        let doc_id: String = c.query_row("SELECT doc_id FROM sales_doc_part WHERE id = ?1", [&p.id], |r| r.get(0))?;
                        let inv = invoiced(c, p)?;
                        for l in &p.lines {
                            if q.product_id.as_deref().is_some_and(|x| !x.is_empty() && x != l.product_id) {
                                continue;
                            }
                            let done = inv.get(&l.id).copied().unwrap_or(0);
                            let left = l.qty + l.free_qty - done;
                            if left <= 0 {
                                continue;
                            }
                            rows.push(json!({
                                "doc_id": doc_id,
                                "label": label(&kind, &fy, number, revision),
                                "doc_date": date,
                                "company": { "id": ws, "name": co.name },
                                "party": { "id": p.party_id, "name": p.party_name },
                                "line_id": l.id,
                                "product": { "id": l.product_id, "name": l.product_name },
                                "unit": l.unit,
                                "qty": l.qty,
                                "free_qty": l.free_qty,
                                "invoiced_qty": done,
                                "remaining_qty": left,
                                "free_stock": stock.free(c, ws, &l.product_id, l.closing)?,
                            }));
                        }
                    }
                }
                rows.sort_by(|a, b| a["doc_date"].as_str().cmp(&b["doc_date"].as_str()).then(a["label"].as_str().cmp(&b["label"].as_str())));
                Ok(Json(json!({ "lines": rows })))
            })
        })
        .await
}
