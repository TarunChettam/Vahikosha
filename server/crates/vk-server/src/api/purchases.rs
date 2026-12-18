//! Purchase bills by scan, P1: photograph or upload a supplier's bill, have it read (the GST
//! e-invoice QR code, and Claude when the Owner has turned reading on), check it, mark it ready.
//!
//! Tarun's approval (18 Dec 2026, all 10 recommendations of the purchase scan plan), binding here:
//! - Nothing in this module writes to Tally. Pushing a ready bill is P2 (purchases.approve, Owner
//!   and Accountant only).
//! - A bill lives at organisation level. Its company (business) is the one whose GSTIN is the
//!   bill's buyer GSTIN, or the one a person picks. Its pages are attachments ('purchase_bill')
//!   filed in the business they were uploaded through.
//! - Who may do what: purchases.view in the bill's company (or, while it has none, in the business
//!   it was scanned through) to see it; the person who scanned it keeps seeing it while they hold
//!   purchases.view where they scanned it. Changing a bill and reading it again: purchases.edit
//!   in its company, or its maker with purchases.create while it is not ready. Marking it ready
//!   and reopening it: purchases.edit. Discarding: purchases.delete, or its maker while it is not
//!   ready. Own scope limits each to bills the person made. Settings: the Owner only.
//! - A reading files the bill under its buyer GSTIN's company only when the person who started it
//!   may enter purchases there (the QR code is not verified); otherwise it stays without a company
//!   and is blocked (company_not_allowed). Someone not in a bill's company (with purchases rights)
//!   sees it view-only, without that company's Tally masters.
//! - The API key is kept in the encrypted database and never returned, logged or audited.
//! - Reading runs in the background: 'reading' -> 'to_check' (or 'read_failed', with the reason
//!   in plain words). The QR's values win over what Claude read for the GSTINs, bill number, date
//!   and IRN; a difference is a warning. The QR's signature is not verified ("read from QR").
//! - Checks are worked out whenever a bill is shown. A blocking check stops "ready"; warnings
//!   need the "I checked" tick first.
//! - What a person corrects is remembered for the supplier (by GSTIN): a line's stock item (per
//!   company) and what a printed column heading means.
//! - Bills are never deleted. Every create, edit, reading, ready, reopen, discard and settings
//!   change is in the audit log.
//!
//! Money is paise, quantities thousandths, rates basis points, dates YYYY-MM-DD.

use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use vk_store::audit::{self, AuditEntry};
use vk_store::clock::now_ms;

use super::books;
use super::companies::{Company, companies};
use super::followups::client_id;
use super::sales::fy_of;
use super::valid_gstin;
use crate::bill_read::{self, FIELDS, Page, QrInvoice, ReadBill, ReadFailure, ReadRequest};
use crate::error::{ApiError, ApiResult};
use crate::perms::Scope;
use crate::state::AppState;
use crate::ws::WsCtx;

pub const TARGET_KIND: &str = "purchase_bill";
pub const STATUSES: &[&str] = &["reading", "to_check", "ready", "read_failed", "discarded"];
const MAX_LINES: usize = 300;
const MAX_COLUMNS: usize = 40;
/// Totals may differ by up to one rupee (rounding on printed bills).
const TOLERANCE: i64 = 100;
/// A reading that has not finished after this long may be started again.
const STALE_READ_MS: i64 = 5 * 60 * 1000;
const MAX_LIST: i64 = 500;
const HEADER_FIELDS: &[&str] = &[
    "kind",
    "supplier_name",
    "supplier_gstin",
    "buyer_gstin",
    "bill_no",
    "bill_date",
    "irn",
    "taxable",
    "cgst",
    "sgst",
    "igst",
    "cess",
    "other_charges",
    "round_off",
    "total",
];
const MONEY_FIELDS: &[&str] = &[
    "taxable",
    "cgst",
    "sgst",
    "igst",
    "cess",
    "other_charges",
    "round_off",
    "total",
];
const LIMIT_MONEY: i64 = 100_000_000_000_000;

// ---------- small helpers ----------

fn norm_text(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn norm_bill_no(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

fn clean_gstin(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

fn person(c: &Connection, id: Option<&str>) -> rusqlite::Result<Value> {
    let Some(id) = id else { return Ok(Value::Null) };
    let name: Option<String> = c
        .query_row(
            "SELECT display_name FROM app_user WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json!({ "id": id, "name": name }))
}

fn workspace_name(c: &Connection, ws: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT name FROM workspace WHERE id = ?1", [ws], |r| {
        r.get(0)
    })
    .optional()
}

fn rupees(p: i64) -> String {
    let sign = if p < 0 { "-" } else { "" };
    format!("{sign}₹{}.{:02}", p.abs() / 100, p.abs() % 100)
}

fn list_text(nos: &[i64]) -> String {
    nos.iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A JSON body read key by key: absent (None), cleared (Some(None)) or set.
struct Body<'a>(&'a Map<String, Value>);

impl Body<'_> {
    fn has(&self, k: &str) -> bool {
        self.0.contains_key(k)
    }
    fn text(&self, k: &str, max: usize) -> ApiResult<Option<Option<String>>> {
        match self.0.get(k) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(None)),
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.chars().count() > max {
                    return Err(ApiError::BadRequest(format!(
                        "{k}: keep it under {max} characters"
                    )));
                }
                Ok(Some(
                    (!t.is_empty()).then(|| t.chars().filter(|c| !c.is_control()).collect()),
                ))
            }
            Some(_) => Err(ApiError::BadRequest(format!("{k} must be text"))),
        }
    }
    fn int(&self, k: &str, min: i64, max: i64) -> ApiResult<Option<Option<i64>>> {
        match self.0.get(k) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(None)),
            Some(v) => match v.as_i64() {
                Some(n) if (min..=max).contains(&n) => Ok(Some(Some(n))),
                _ => Err(ApiError::BadRequest(format!(
                    "{k} must be a whole number from {min} to {max}"
                ))),
            },
        }
    }
    fn bool(&self, k: &str) -> ApiResult<Option<bool>> {
        match self.0.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(ApiError::BadRequest(format!("{k} must be true or false"))),
        }
    }
}

// ---------- the bill ----------

#[derive(Debug, Clone)]
pub struct Bill {
    pub id: String,
    pub org: String,
    pub entry_ws: String,
    pub ws: Option<String>,
    pub status: String,
    pub kind: String,
    pub source: String,
    pub supplier_gstin: Option<String>,
    pub supplier_name: Option<String>,
    pub supplier_ledger: Option<String>,
    pub buyer_gstin: Option<String>,
    pub bill_no: Option<String>,
    pub bill_date: Option<String>,
    pub irn: Option<String>,
    pub from_qr: bool,
    pub qr_json: Option<String>,
    pub qr_conflicts: Option<String>,
    pub money: [Option<i64>; 8],
    pub godown: Option<String>,
    pub notes: Option<String>,
    pub checked_by: Option<String>,
    pub checked_at: Option<i64>,
    pub ready_by: Option<String>,
    pub ready_at: Option<i64>,
    pub discarded_by: Option<String>,
    pub discarded_at: Option<i64>,
    pub discard_reason: Option<String>,
    pub read_seq: i64,
    pub read_started_at: Option<i64>,
    pub read_started_by: Option<String>,
    pub read_at: Option<i64>,
    pub read_model: Option<String>,
    pub read_error: Option<String>,
    pub unsure_fields: Vec<String>,
    pub offline: bool,
    pub written_at: Option<String>,
    pub created_by: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub version: i64,
}

impl Bill {
    fn m(&self, f: &str) -> Option<i64> {
        MONEY_FIELDS
            .iter()
            .position(|x| *x == f)
            .and_then(|i| self.money[i])
    }
    fn set_m(&mut self, f: &str, v: Option<i64>) {
        if let Some(i) = MONEY_FIELDS.iter().position(|x| *x == f) {
            self.money[i] = v;
        }
    }
    /// The business whose permissions govern the bill.
    fn governing(&self) -> &str {
        self.ws.as_deref().unwrap_or(&self.entry_ws)
    }
    fn editable(&self) -> bool {
        matches!(self.status.as_str(), "to_check" | "read_failed")
    }
}

const BILL_COLS: &str = "id, organisation_id, entry_workspace_id, workspace_id, status, kind, source, supplier_gstin, supplier_name,
    supplier_ledger, buyer_gstin, bill_no, bill_date, irn, from_qr, qr_json, qr_conflicts, taxable, cgst, sgst, igst, cess,
    other_charges, round_off, total, godown, notes, checked_by, checked_at, ready_by, ready_at, discarded_by, discarded_at,
    discard_reason, read_seq, read_started_at, read_started_by, read_at, read_model, read_error, unsure_fields, offline, written_at,
    created_by, created_at, updated_at, version";

fn bill_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Bill> {
    let unsure: Option<String> = r.get(40)?;
    Ok(Bill {
        id: r.get(0)?,
        org: r.get(1)?,
        entry_ws: r.get(2)?,
        ws: r.get(3)?,
        status: r.get(4)?,
        kind: r.get(5)?,
        source: r.get(6)?,
        supplier_gstin: r.get(7)?,
        supplier_name: r.get(8)?,
        supplier_ledger: r.get(9)?,
        buyer_gstin: r.get(10)?,
        bill_no: r.get(11)?,
        bill_date: r.get(12)?,
        irn: r.get(13)?,
        from_qr: r.get(14)?,
        qr_json: r.get(15)?,
        qr_conflicts: r.get(16)?,
        money: [
            r.get(17)?,
            r.get(18)?,
            r.get(19)?,
            r.get(20)?,
            r.get(21)?,
            r.get(22)?,
            r.get(23)?,
            r.get(24)?,
        ],
        godown: r.get(25)?,
        notes: r.get(26)?,
        checked_by: r.get(27)?,
        checked_at: r.get(28)?,
        ready_by: r.get(29)?,
        ready_at: r.get(30)?,
        discarded_by: r.get(31)?,
        discarded_at: r.get(32)?,
        discard_reason: r.get(33)?,
        read_seq: r.get(34)?,
        read_started_at: r.get(35)?,
        read_started_by: r.get(36)?,
        read_at: r.get(37)?,
        read_model: r.get(38)?,
        read_error: r.get(39)?,
        unsure_fields: unsure
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        offline: r.get(41)?,
        written_at: r.get(42)?,
        created_by: r.get(43)?,
        created_at: r.get(44)?,
        updated_at: r.get(45)?,
        version: r.get(46)?,
    })
}

pub fn load_bill(c: &Connection, id: &str) -> rusqlite::Result<Option<Bill>> {
    c.query_row(
        &format!("SELECT {BILL_COLS} FROM purchase_bill WHERE id = ?1"),
        [id],
        bill_row,
    )
    .optional()
}

/// Save every header field of the bill (and bump its version).
fn save_bill(tx: &Transaction<'_>, b: &Bill, me: Option<&str>) -> rusqlite::Result<()> {
    let unsure = (!b.unsure_fields.is_empty()).then(|| json!(b.unsure_fields).to_string());
    let fy = b.bill_date.as_deref().and_then(fy_of);
    tx.execute(
        "UPDATE purchase_bill SET workspace_id = ?2, status = ?3, kind = ?4, supplier_gstin = ?5, supplier_name = ?6, supplier_ledger = ?7,
            buyer_gstin = ?8, bill_no = ?9, bill_no_norm = ?10, bill_date = ?11, bill_fy = ?12, irn = ?13, from_qr = ?14, qr_json = ?15,
            qr_conflicts = ?16, taxable = ?17, cgst = ?18, sgst = ?19, igst = ?20, cess = ?21, other_charges = ?22, round_off = ?23,
            total = ?24, godown = ?25, notes = ?26, checked_by = ?27, checked_at = ?28, ready_by = ?29, ready_at = ?30,
            discarded_by = ?31, discarded_at = ?32, discard_reason = ?33, read_at = ?34, read_model = ?35, read_error = ?36,
            unsure_fields = ?37, updated_at = ?38, updated_by = COALESCE(?39, updated_by), version = version + 1
         WHERE id = ?1",
        params![
            b.id, b.ws, b.status, b.kind, b.supplier_gstin, b.supplier_name, b.supplier_ledger, b.buyer_gstin, b.bill_no,
            b.bill_no.as_deref().map(norm_bill_no), b.bill_date, fy, b.irn, b.from_qr, b.qr_json, b.qr_conflicts, b.money[0],
            b.money[1], b.money[2], b.money[3], b.money[4], b.money[5], b.money[6], b.money[7], b.godown, b.notes, b.checked_by,
            b.checked_at, b.ready_by, b.ready_at, b.discarded_by, b.discarded_at, b.discard_reason, b.read_at, b.read_model,
            b.read_error, unsure, now_ms(), me
        ],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub line_no: i64,
    pub description: Option<String>,
    pub hsn: Option<String>,
    pub qty: Option<i64>,
    pub unit: Option<String>,
    pub rate: Option<i64>,
    pub discount_bp: Option<i64>,
    pub discount: Option<i64>,
    pub gst_rate_bp: Option<i64>,
    pub taxable: Option<i64>,
    pub tax: Option<i64>,
    pub amount: Option<i64>,
    pub stock_item: Option<String>,
    pub stock_item_source: Option<String>,
    pub ledger: Option<String>,
    pub batch: Option<String>,
    pub expiry: Option<String>,
    pub mrp: Option<i64>,
    pub free_qty: Option<i64>,
    pub serial: Option<String>,
    pub extra: Map<String, Value>,
    pub unsure: Vec<String>,
}

impl Line {
    fn is_empty(&self) -> bool {
        let n = Line {
            line_no: self.line_no,
            ..Default::default()
        };
        *self == n
    }
    fn json(&self) -> Value {
        json!({
            "line_no": self.line_no, "description": self.description, "hsn": self.hsn, "qty": self.qty, "unit": self.unit,
            "rate": self.rate, "discount_bp": self.discount_bp, "discount": self.discount, "gst_rate_bp": self.gst_rate_bp,
            "taxable": self.taxable, "tax": self.tax, "amount": self.amount, "stock_item": self.stock_item,
            "stock_item_source": self.stock_item_source, "ledger": self.ledger, "batch": self.batch, "expiry": self.expiry,
            "mrp": self.mrp, "free_qty": self.free_qty, "serial": self.serial, "extra": self.extra, "unsure": self.unsure,
        })
    }
}

fn load_lines(c: &Connection, bill: &str) -> rusqlite::Result<Vec<Line>> {
    c.prepare_cached(
        "SELECT line_no, description, hsn, qty, unit, rate, discount_bp, discount, gst_rate_bp, taxable, tax, amount, stock_item,
                stock_item_source, ledger, batch, expiry, mrp, free_qty, serial, extra_json, unsure
         FROM purchase_bill_line WHERE bill_id = ?1 ORDER BY line_no",
    )?
    .query_map([bill], |r| {
        let extra: Option<String> = r.get(20)?;
        let unsure: Option<String> = r.get(21)?;
        Ok(Line {
            line_no: r.get(0)?,
            description: r.get(1)?,
            hsn: r.get(2)?,
            qty: r.get(3)?,
            unit: r.get(4)?,
            rate: r.get(5)?,
            discount_bp: r.get(6)?,
            discount: r.get(7)?,
            gst_rate_bp: r.get(8)?,
            taxable: r.get(9)?,
            tax: r.get(10)?,
            amount: r.get(11)?,
            stock_item: r.get(12)?,
            stock_item_source: r.get(13)?,
            ledger: r.get(14)?,
            batch: r.get(15)?,
            expiry: r.get(16)?,
            mrp: r.get(17)?,
            free_qty: r.get(18)?,
            serial: r.get(19)?,
            extra: extra.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
            unsure: unsure.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        })
    })?
    .collect()
}

fn save_lines(tx: &Transaction<'_>, bill: &str, lines: &[Line]) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM purchase_bill_line WHERE bill_id = ?1", [bill])?;
    let mut st = tx.prepare_cached(
        "INSERT INTO purchase_bill_line (bill_id, line_no, description, hsn, qty, unit, rate, discount_bp, discount, gst_rate_bp,
            taxable, tax, amount, stock_item, stock_item_source, ledger, batch, expiry, mrp, free_qty, serial, extra_json, unsure)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
    )?;
    for l in lines {
        let extra = (!l.extra.is_empty()).then(|| Value::Object(l.extra.clone()).to_string());
        let unsure = (!l.unsure.is_empty()).then(|| json!(l.unsure).to_string());
        st.execute(params![
            bill,
            l.line_no,
            l.description,
            l.hsn,
            l.qty,
            l.unit,
            l.rate,
            l.discount_bp,
            l.discount,
            l.gst_rate_bp,
            l.taxable,
            l.tax,
            l.amount,
            l.stock_item,
            l.stock_item_source,
            l.ledger,
            l.batch,
            l.expiry,
            l.mrp,
            l.free_qty,
            l.serial,
            extra,
            unsure
        ])?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub position: i64,
    pub heading: String,
    pub field: String,
}

fn load_columns(c: &Connection, bill: &str) -> rusqlite::Result<Vec<Column>> {
    c.prepare_cached("SELECT position, heading, field FROM purchase_bill_column WHERE bill_id = ?1 ORDER BY position")?
        .query_map([bill], |r| Ok(Column { position: r.get(0)?, heading: r.get(1)?, field: r.get(2)? }))?
        .collect()
}

fn save_columns(tx: &Transaction<'_>, bill: &str, cols: &[Column]) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM purchase_bill_column WHERE bill_id = ?1",
        [bill],
    )?;
    let mut st = tx.prepare_cached("INSERT INTO purchase_bill_column (bill_id, position, heading, field) VALUES (?1, ?2, ?3, ?4)")?;
    for c in cols {
        st.execute(params![bill, c.position, c.heading, c.field])?;
    }
    Ok(())
}

/// The bill's pages (active attachments), oldest first: (id, workspace, mime, name, size, width,
/// height, created_at).
type PageRow = (
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<i64>,
    i64,
);

fn page_rows(c: &Connection, b: &Bill) -> rusqlite::Result<Vec<PageRow>> {
    c.prepare_cached(
        "SELECT id, workspace_id, mime, file_name, size_bytes, width, height, created_at FROM attachment
         WHERE organisation_id = ?1 AND target_kind = 'purchase_bill' AND target_id = ?2 AND status = 'active' AND clean_state <> 1
         ORDER BY created_at, id",
    )?
    .query_map(params![b.org, b.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?
    .collect()
}

// ---------- who may do what ----------

struct Access {
    me: String,
    org: String,
    cos: Vec<Company>,
}

impl Access {
    fn load(c: &Connection, ctx: &WsCtx) -> ApiResult<Access> {
        let (org, cos) = companies(c, ctx)?;
        Ok(Access {
            me: ctx.auth.user_id.clone(),
            org,
            cos,
        })
    }
    fn co(&self, ws: &str) -> Option<&Company> {
        self.cos.iter().find(|c| c.ctx.workspace_id == ws)
    }
    fn scope(&self, ws: &str, action: &str) -> Option<Scope> {
        self.co(ws)?.ctx.perms.scope("purchases", action)
    }
    fn allows(&self, b: &Bill, action: &str) -> bool {
        match self.scope(b.governing(), action) {
            Some(Scope::Own) => b.created_by == self.me,
            Some(_) => true,
            None => false,
        }
    }
    fn maker_here(&self, b: &Bill, action: &str) -> bool {
        b.created_by == self.me && self.scope(&b.entry_ws, action).is_some()
    }
    fn sees(&self, b: &Bill) -> bool {
        b.org == self.org && (self.allows(b, "view") || self.maker_here(b, "view"))
    }
    /// Is the person a member of the bill's company with purchases rights there (or has the bill
    /// no company yet)? Only then are that company's Tally masters (ledgers, stock items,
    /// godowns) shown and checked against; otherwise the bill is view-only for them.
    fn in_company(&self, b: &Bill) -> bool {
        match &b.ws {
            None => true,
            Some(ws) => ["view", "create", "edit"]
                .iter()
                .any(|a| self.scope(ws, a).is_some()),
        }
    }
    fn may_edit(&self, b: &Bill) -> bool {
        self.in_company(b)
            && (self.allows(b, "edit") || (b.status != "ready" && self.maker_here(b, "create")))
    }
    fn may_ready(&self, b: &Bill) -> bool {
        self.in_company(b) && self.allows(b, "edit")
    }
    fn may_discard(&self, b: &Bill) -> bool {
        self.in_company(b)
            && (self.allows(b, "delete") || (b.status != "ready" && self.maker_here(b, "create")))
    }
    /// The companies this person may file purchase bills in.
    fn file_in(&self) -> Vec<String> {
        self.cos
            .iter()
            .map(|c| c.ctx.workspace_id.clone())
            .filter(|ws| self.may_file_in(ws))
            .collect()
    }
    /// May file this bill under this company: purchases.create or edit there.
    fn may_file_in(&self, ws: &str) -> bool {
        self.scope(ws, "create").is_some() || self.scope(ws, "edit").is_some()
    }
}

fn visible(c: &Connection, acc: &Access, id: &str) -> ApiResult<Bill> {
    load_bill(c, id)?
        .filter(|b| acc.sees(b))
        .ok_or(ApiError::NotFound)
}

/// Phase 5d attachments: the pages of a bill. Seeing: the bill is visible to the person. Adding:
/// they may change it and it is waiting to be checked (not while it is being read).
pub fn attachment_access(
    c: &Connection,
    ctx: &WsCtx,
    id: &str,
) -> ApiResult<super::attachments::TargetAccess> {
    let acc = Access::load(c, ctx)?;
    let b = visible(c, &acc, id)?;
    Ok(super::attachments::TargetAccess::new(
        acc.may_edit(&b) && b.editable(),
    ))
}

/// A purchase bill marked ready or discarded keeps its pages: none may be removed.
pub fn pages_locked(c: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(c.query_row(
        "SELECT status FROM purchase_bill WHERE id = ?1",
        [id],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .is_some_and(|s| s == "ready" || s == "discarded"))
}

/// A bill's active pages, in every business (its pages are filed where each was uploaded).
pub fn page_count(c: &Connection, ws: &str, id: &str) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT COUNT(*) FROM attachment WHERE organisation_id = (SELECT organisation_id FROM workspace WHERE id = ?1)
           AND target_kind = 'purchase_bill' AND target_id = ?2 AND status = 'active'",
        params![ws, id],
        |r| r.get(0),
    )
}

// ---------- matching with Tally ----------

fn company_for_gstin(c: &Connection, org: &str, gstin: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT id FROM workspace WHERE organisation_id = ?1 AND upper(gstin) = ?2 AND deleted_at IS NULL ORDER BY created_at, id LIMIT 1",
        params![org, gstin],
        |r| r.get(0),
    )
    .optional()
}

/// The supplier's ledger in the company's Tally copy: same GSTIN, under Sundry Creditors first.
fn supplier_ledger_for(c: &Connection, ws: &str, gstin: &str) -> rusqlite::Result<Option<String>> {
    let found: Vec<String> = c
        .prepare_cached(
            "SELECT name FROM tally_ledger WHERE workspace_id = ?1 AND upper(replace(gstin, ' ', '')) = ?2 AND deleted_in_tally = 0
             ORDER BY name COLLATE NOCASE",
        )?
        .query_map(params![ws, gstin], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if found.len() > 1 {
        let creditors: HashSet<String> = c
            .prepare(&books::ledgers_under(&["Sundry Creditors"]))?
            .query_map([ws], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(n) = found.iter().find(|n| creditors.contains(*n)) {
            return Ok(Some(n.clone()));
        }
    }
    Ok(found.into_iter().next())
}

fn ledger_named(c: &Connection, ws: &str, name: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT name FROM tally_ledger WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND deleted_in_tally = 0 LIMIT 1",
        params![ws, name],
        |r| r.get(0),
    )
    .optional()
}

fn stock_item_named(c: &Connection, ws: &str, name: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT name FROM tally_stock_item WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND deleted_in_tally = 0 LIMIT 1",
        params![ws, name],
        |r| r.get(0),
    )
    .optional()
}

fn godowns(c: &Connection, ws: &str) -> rusqlite::Result<Vec<String>> {
    c.prepare_cached("SELECT name FROM tally_master WHERE workspace_id = ?1 AND kind = 'godown' AND deleted_in_tally = 0 ORDER BY name COLLATE NOCASE")?
        .query_map([ws], |r| r.get(0))?
        .collect()
}

fn default_godown(c: &Connection, ws: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT godown FROM purchase_godown_default WHERE workspace_id = ?1",
        [ws],
        |r| r.get(0),
    )
    .optional()
}

fn mapped_item(
    c: &Connection,
    b: &Bill,
    ws: &str,
    description: &str,
) -> rusqlite::Result<Option<String>> {
    let Some(g) = &b.supplier_gstin else {
        return Ok(None);
    };
    let found: Option<String> = c
        .query_row(
            "SELECT stock_item FROM supplier_item_map WHERE organisation_id = ?1 AND supplier_gstin = ?2 AND supplier_text_norm = ?3 AND workspace_id = ?4",
            params![b.org, g, norm_text(description), ws],
            |r| r.get(0),
        )
        .optional()?;
    match found {
        Some(n) => stock_item_named(c, ws, &n),
        None => Ok(None),
    }
}

/// What a person set by hand in the same change, so it is not filled in again.
#[derive(Default, Clone, Copy)]
struct Keep {
    ledger: bool,
    godown: bool,
}

/// Fill in what can be found in the bill's company (never chosen here): the supplier's ledger
/// when it has none, the default godown, and stock items for lines that have none (remembered
/// for this supplier first, then the same name in Tally). Stock items not in the company's Tally
/// are taken off first. What `keep` names was set by a person just now and is left alone.
fn match_bill(
    c: &Connection,
    b: &mut Bill,
    lines: &mut [Line],
    keep: Keep,
) -> rusqlite::Result<()> {
    let Some(ws) = b.ws.clone() else {
        return Ok(());
    };
    if !keep.ledger
        && b.supplier_ledger.is_none()
        && let Some(g) = &b.supplier_gstin
    {
        b.supplier_ledger = supplier_ledger_for(c, &ws, g)?;
    }
    if !keep.godown && b.godown.is_none() {
        b.godown = default_godown(c, &ws)?;
    }
    for l in lines.iter_mut() {
        if let Some(it) = &l.stock_item
            && stock_item_named(c, &ws, it)?.is_none()
        {
            l.stock_item = None;
            l.stock_item_source = None;
        }
        if b.kind != "goods" || l.stock_item.is_some() {
            continue;
        }
        let Some(d) = l.description.clone() else {
            continue;
        };
        if let Some(it) = mapped_item(c, b, &ws, &d)? {
            l.stock_item = Some(it);
            l.stock_item_source = Some("map".into());
        } else if let Some(it) = stock_item_named(c, &ws, &d)? {
            l.stock_item = Some(it);
            l.stock_item_source = Some("name".into());
        }
    }
    Ok(())
}

// ---------- checks ----------

fn check(code: &str, level: &str, message: String) -> Value {
    json!({ "code": code, "level": level, "message": message })
}

fn qr_of(b: &Bill) -> Option<Value> {
    b.qr_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
}

fn qr_field(q: &Value, k: &str) -> Option<String> {
    match &q[k] {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Another bill (not discarded) from the same supplier with the same number in the same
/// financial year.
fn duplicate_of(c: &Connection, b: &Bill) -> rusqlite::Result<Option<(String, String)>> {
    let (Some(g), Some(no), Some(fy)) = (
        &b.supplier_gstin,
        b.bill_no.as_deref().map(norm_bill_no),
        b.bill_date.as_deref().and_then(fy_of),
    ) else {
        return Ok(None);
    };
    c.query_row(
        "SELECT id, status FROM purchase_bill WHERE organisation_id = ?1 AND supplier_gstin = ?2 AND bill_no_norm = ?3 AND bill_fy = ?4
           AND status <> 'discarded' AND id <> ?5 ORDER BY created_at LIMIT 1",
        params![b.org, g, no, fy, b.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// The checks on a bill, as the person looking at it sees them: {code, level ("block" or
/// "warn"), message, lines?}.
fn checks(c: &Connection, acc: &Access, b: &Bill, lines: &[Line]) -> rusqlite::Result<Vec<Value>> {
    let mut out = Vec::new();
    // The buyer GSTIN is a company of the organisation, but not the bill's, and this person
    // cannot enter purchases there (the QR code is not verified, so this is never trusted).
    let buyer_co = match &b.buyer_gstin {
        Some(g) => company_for_gstin(c, &b.org, g)?,
        None => None,
    };
    if let Some(co) = &buyer_co
        && b.ws.as_deref() != Some(co.as_str())
        && !acc.may_file_in(co)
    {
        out.push(check(
            "company_not_allowed",
            "block",
            "This bill's buyer GSTIN belongs to a company you cannot enter purchases for.".into(),
        ));
    }
    if b.ws.is_none() {
        let msg = if buyer_co.is_some() {
            "Choose the company this bill is for."
        } else {
            "Choose the company this bill is for. Its buyer GSTIN matched none of your companies."
        };
        out.push(check("missing_company", "block", msg.into()));
    }
    if b.supplier_gstin.is_none() && b.supplier_name.is_none() {
        out.push(check(
            "missing_supplier",
            "block",
            "Enter the supplier.".into(),
        ));
    } else if b.ws.is_some() && b.supplier_ledger.is_none() {
        out.push(check(
            "supplier_unmatched",
            "block",
            "Choose the supplier's ledger in Tally.".into(),
        ));
    }
    if b.bill_no.is_none() {
        out.push(check(
            "missing_bill_no",
            "block",
            "Enter the bill number.".into(),
        ));
    }
    if b.bill_date.is_none() {
        out.push(check(
            "missing_bill_date",
            "block",
            "Enter the bill date.".into(),
        ));
    }
    // A bill already marked ready keeps its place; the later copy carries the duplicate block.
    let dup = if matches!(b.status.as_str(), "ready" | "discarded") {
        None
    } else {
        duplicate_of(c, b)?
    };
    if let Some((other, status)) = dup {
        // Named only to someone who may see the other bill.
        let shown = load_bill(c, &other)?.is_some_and(|o| acc.sees(&o));
        let mut v = check(
            "duplicate",
            "block",
            format!(
                "This supplier's bill {} is already in Vahikosha for this financial year.",
                b.bill_no.clone().unwrap_or_default()
            ),
        );
        if shown {
            v["other_bill_id"] = json!(other);
            v["other_status"] = json!(status);
        }
        out.push(v);
    }
    if lines.is_empty() {
        out.push(check("no_lines", "block", "Add the bill's lines.".into()));
    }
    let need: Vec<i64> = if b.kind == "goods" {
        lines
            .iter()
            .filter(|l| l.stock_item.is_none())
            .map(|l| l.line_no)
            .collect()
    } else {
        lines
            .iter()
            .filter(|l| l.ledger.is_none())
            .map(|l| l.line_no)
            .collect()
    };
    if !need.is_empty() {
        let (code, what) = if b.kind == "goods" {
            ("unmatched_item", "Tally stock item")
        } else {
            ("unmatched_ledger", "Tally expense ledger")
        };
        let mut v = check(
            code,
            "block",
            format!("Choose the {what} for line {}.", list_text(&need)),
        );
        v["lines"] = json!(need);
        out.push(v);
    }

    // Arithmetic: warnings.
    let line_taxable: Option<i64> = lines.iter().map(|l| l.taxable).sum();
    if let (Some(sum), Some(t)) = (line_taxable, b.m("taxable"))
        && !lines.is_empty()
        && (sum - t).abs() > TOLERANCE
    {
        out.push(check(
            "lines_vs_taxable",
            "warn",
            format!(
                "The lines add up to {} but the bill's taxable value is {}.",
                rupees(sum),
                rupees(t)
            ),
        ));
    }
    if let (Some(taxable), Some(total)) = (b.m("taxable"), b.m("total")) {
        let sum: i64 = taxable
            + ["cgst", "sgst", "igst", "cess", "other_charges", "round_off"]
                .iter()
                .filter_map(|f| b.m(f))
                .sum::<i64>();
        if (sum - total).abs() > TOLERANCE {
            out.push(check(
                "total_mismatch",
                "warn",
                format!(
                    "Taxable value, taxes and charges add up to {} but the total is {}.",
                    rupees(sum),
                    rupees(total)
                ),
            ));
        }
    }
    let qr = qr_of(b);
    if let Some(q) = &qr {
        if let (Some(qt), Some(total)) = (
            qr_field(q, "TotInvVal").and_then(|t| bill_read::parse_scaled(&t, 2)),
            b.m("total"),
        ) && (qt - total).abs() > TOLERANCE
        {
            out.push(check(
                "qr_total",
                "warn",
                format!(
                    "The QR code says the total is {} but the bill's total is {}.",
                    rupees(qt),
                    rupees(total)
                ),
            ));
        }
        let mut differ = Vec::new();
        let same = |a: &Option<String>, k: &str, f: fn(&str) -> String| match (a, qr_field(q, k)) {
            (Some(a), Some(x)) => f(a) == f(&x),
            (None, None) => true,
            _ => false,
        };
        if !same(&b.supplier_gstin, "SellerGstin", clean_gstin) {
            differ.push("supplier GSTIN");
        }
        if !same(&b.buyer_gstin, "BuyerGstin", clean_gstin) {
            differ.push("buyer GSTIN");
        }
        if !same(&b.bill_no, "DocNo", norm_bill_no) {
            differ.push("bill number");
        }
        let qr_date = qr_field(q, "DocDt").and_then(|d| bill_read::dmy_to_iso(&d));
        if qr_date.is_some() && qr_date != b.bill_date {
            differ.push("bill date");
        }
        if !differ.is_empty() {
            out.push(check(
                "qr_mismatch",
                "warn",
                format!("The {} differ from the QR code.", differ.join(", ")),
            ));
        }
    }
    let conflicts: Vec<Value> = b
        .qr_conflicts
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    if !conflicts.is_empty() {
        let names: Vec<String> = conflicts
            .iter()
            .filter_map(|v| v["field"].as_str().map(|s| s.replace('_', " ")))
            .collect();
        let mut v = check(
            "qr_read_differs",
            "warn",
            format!(
                "The reading of the page differed from the QR code for: {}. The QR code's values are used.",
                names.join(", ")
            ),
        );
        v["details"] = json!(conflicts);
        out.push(v);
    }
    let mut off = Vec::new();
    for l in lines {
        if let (Some(q), Some(r), Some(t)) = (l.qty, l.rate, l.taxable) {
            let gross = books_div(q as i128 * r as i128, 1000);
            let disc = l.discount.unwrap_or_else(|| {
                l.discount_bp
                    .map_or(0, |bp| books_div(gross as i128 * bp as i128, 10_000))
            });
            if (gross - disc - t).abs() > TOLERANCE {
                off.push(l.line_no);
            }
        }
    }
    if !off.is_empty() {
        let mut v = check(
            "line_math",
            "warn",
            format!(
                "Quantity × rate less discount does not match the taxable value on line {}.",
                list_text(&off)
            ),
        );
        v["lines"] = json!(off);
        out.push(v);
    }
    let (cg, sg, ig) = (
        b.m("cgst").unwrap_or(0),
        b.m("sgst").unwrap_or(0),
        b.m("igst").unwrap_or(0),
    );
    if ig != 0 && (cg != 0 || sg != 0) {
        out.push(check(
            "gst_split",
            "warn",
            "A bill has either CGST and SGST, or IGST only; this one has both.".into(),
        ));
    } else if cg != sg {
        out.push(check(
            "gst_split",
            "warn",
            format!(
                "CGST ({}) and SGST ({}) should be equal.",
                rupees(cg),
                rupees(sg)
            ),
        ));
    }
    if let (Some(s), Some(byr)) = (&b.supplier_gstin, &b.buyer_gstin) {
        let same_state = s.get(..2) == byr.get(..2);
        if same_state && ig != 0 {
            out.push(check("gst_state", "warn", "Supplier and buyer are in the same state, so the bill should have CGST and SGST, not IGST.".into()));
        } else if !same_state && (cg != 0 || sg != 0) {
            out.push(check("gst_state", "warn", "Supplier and buyer are in different states, so the bill should have IGST, not CGST and SGST.".into()));
        }
    }
    let unsure_lines: Vec<i64> = lines
        .iter()
        .filter(|l| !l.unsure.is_empty())
        .map(|l| l.line_no)
        .collect();
    if !b.unsure_fields.is_empty() || !unsure_lines.is_empty() {
        let mut v = check(
            "unsure",
            "warn",
            "The reader was unsure of some values (marked). Check them against the bill.".into(),
        );
        v["fields"] = json!(b.unsure_fields);
        v["lines"] = json!(unsure_lines);
        out.push(v);
    }
    Ok(out)
}

fn books_div(n: i128, d: i128) -> i64 {
    let q = if n >= 0 {
        (n + d / 2) / d
    } else {
        (n - d / 2) / d
    };
    i64::try_from(q).unwrap_or(i64::MAX)
}

fn summary_of(checks: &[Value]) -> Value {
    let n = |lvl: &str| checks.iter().filter(|c| c["level"] == lvl).count();
    json!({ "block": n("block"), "warn": n("warn") })
}

// ---------- answers ----------

fn company_json(c: &Connection, ws: Option<&str>) -> rusqlite::Result<Value> {
    Ok(match ws {
        Some(ws) => json!({ "id": ws, "name": workspace_name(c, ws)? }),
        None => Value::Null,
    })
}

fn can_json(acc: &Access, b: &Bill) -> Value {
    json!({
        "edit": acc.may_edit(b) && b.editable(),
        "read": acc.may_edit(b) && (b.editable() || b.status == "reading"),
        "add_pages": acc.may_edit(b) && b.editable(),
        "ready": acc.may_ready(b) && b.status == "to_check",
        "reopen": acc.may_ready(b) && b.status == "ready",
        "discard": acc.may_discard(b) && b.status != "discarded",
    })
}

/// Checks that name what was matched in the company's Tally: left out of a view-only bill.
const MASTER_CHECKS: &[&str] = &["supplier_unmatched", "unmatched_item", "unmatched_ledger"];

/// The checks as this person may see them.
fn checks_for(
    c: &Connection,
    acc: &Access,
    b: &Bill,
    lines: &[Line],
) -> rusqlite::Result<Vec<Value>> {
    let mut found = checks(c, acc, b, lines)?;
    if !acc.in_company(b) {
        found.retain(|v| {
            !v["code"]
                .as_str()
                .is_some_and(|code| MASTER_CHECKS.contains(&code))
        });
    }
    Ok(found)
}

fn full_bill(c: &Connection, acc: &Access, b: &Bill) -> ApiResult<Value> {
    // Someone who is not in the bill's company sees it view-only, without that company's Tally
    // masters (the supplier's ledger, godowns, matched stock items and ledgers).
    let inside = acc.in_company(b);
    let mut lines = load_lines(c, &b.id)?;
    let cols = load_columns(c, &b.id)?;
    let checks = checks_for(c, acc, b, &lines)?;
    if !inside {
        for l in lines.iter_mut() {
            l.stock_item = None;
            l.stock_item_source = None;
            l.ledger = None;
        }
    }
    let pages = page_rows(c, b)?;
    let files: Vec<Value> = pages
        .iter()
        .filter(|p| acc.co(&p.1).is_some_and(|co| co.ctx.perms.allows("attachments", "view")))
        .map(|(id, ws, mime, name, size, w, h, at)| {
            json!({
                "id": id, "workspace_id": ws, "mime": mime, "file_name": name, "size_bytes": size, "width": w, "height": h,
                "created_at": at, "url": format!("/api/v1/w/{ws}/attachments/{id}/file"),
            })
        })
        .collect();
    let mut v = summary_json(c, b, pages.len(), &checks, inside)?;
    let at = |by: &Option<String>, t: Option<i64>| -> rusqlite::Result<Value> {
        Ok(match (by, t) {
            (Some(by), Some(t)) => json!({ "by": person(c, Some(by))?, "at": t }),
            _ => Value::Null,
        })
    };
    let ws_godowns = match &b.ws {
        Some(ws) if inside => godowns(c, ws)?,
        _ => Vec::new(),
    };
    let more = json!({
        "source": b.source,
        "entry_workspace": company_json(c, Some(&b.entry_ws))?,
        "buyer_gstin": b.buyer_gstin,
        "irn": b.irn,
        "from_qr": b.from_qr,
        "qr": qr_of(b),
        "taxable": b.m("taxable"), "cgst": b.m("cgst"), "sgst": b.m("sgst"), "igst": b.m("igst"), "cess": b.m("cess"),
        "other_charges": b.m("other_charges"), "round_off": b.m("round_off"),
        "godown": if inside { json!(b.godown) } else { Value::Null },
        "godowns": ws_godowns,
        "view_only": !inside,
        "notes": b.notes,
        "checked": at(&b.checked_by, b.checked_at)?,
        "ready": at(&b.ready_by, b.ready_at)?,
        "discarded": match (&b.discarded_by, b.discarded_at) {
            (Some(by), Some(t)) => json!({ "by": person(c, Some(by))?, "at": t, "reason": b.discard_reason }),
            _ => Value::Null,
        },
        "read": {
            "started_at": b.read_started_at, "started_by": person(c, b.read_started_by.as_deref())?, "read_at": b.read_at,
            "model": b.read_model, "error": b.read_error,
        },
        "unsure_fields": b.unsure_fields,
        "columns": cols.iter().map(|c| json!({ "position": c.position, "heading": c.heading, "field": c.field })).collect::<Vec<_>>(),
        "lines": lines.iter().map(Line::json).collect::<Vec<_>>(),
        "checks": checks,
        "files": files,
        "offline": b.offline,
        "written_at": b.written_at,
        "updated_at": b.updated_at,
        "can": can_json(acc, b),
    });
    if let (Value::Object(m), Value::Object(extra)) = (&mut v, more) {
        m.extend(extra);
    }
    Ok(v)
}

fn summary_json(
    c: &Connection,
    b: &Bill,
    pages: usize,
    checks: &[Value],
    inside: bool,
) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": b.id,
        "status": b.status,
        "kind": b.kind,
        "company": company_json(c, b.ws.as_deref())?,
        "supplier_name": b.supplier_name,
        "supplier_gstin": b.supplier_gstin,
        "supplier_ledger": if inside { json!(b.supplier_ledger) } else { Value::Null },
        "bill_no": b.bill_no,
        "bill_date": b.bill_date,
        "total": b.m("total"),
        "page_count": pages,
        "checks_summary": summary_of(checks),
        "read_error": if b.status == "read_failed" { json!(b.read_error) } else { Value::Null },
        "discard_reason": if b.status == "discarded" { json!(b.discard_reason) } else { Value::Null },
        "created_by": person(c, Some(&b.created_by))?,
        "created_at": b.created_at,
        "version": b.version,
    }))
}

// ---------- settings ----------

struct Settings {
    reading_enabled: bool,
    api_key: Option<String>,
    model: String,
}

fn settings(c: &Connection, org: &str) -> rusqlite::Result<Settings> {
    Ok(c.query_row(
        "SELECT reading_enabled, api_key, model FROM purchase_settings WHERE organisation_id = ?1",
        [org],
        |r| {
            Ok(Settings {
                reading_enabled: r.get(0)?,
                api_key: r.get(1)?,
                model: r.get(2)?,
            })
        },
    )
    .optional()?
    .unwrap_or(Settings {
        reading_enabled: false,
        api_key: None,
        model: bill_read::DEFAULT_MODEL.into(),
    }))
}

fn settings_json(c: &Connection, acc: &Access, ctx: &WsCtx) -> ApiResult<Value> {
    let s = settings(c, &acc.org)?;
    let last4: Option<String> = s.api_key.as_deref().map(|k| {
        let v: Vec<char> = k.chars().rev().take(4).collect();
        v.into_iter().rev().collect()
    });
    let mut defaults = Vec::new();
    for co in &acc.cos {
        let ws = &co.ctx.workspace_id;
        defaults.push(json!({ "workspace_id": ws, "company": co.name, "godown": default_godown(c, ws)?, "godowns": godowns(c, ws)? }));
    }
    Ok(json!({
        "reading_enabled": s.reading_enabled,
        "reading_available": s.reading_enabled && s.api_key.is_some(),
        "model": s.model,
        "key_set": s.api_key.is_some(),
        "key_last4": last4,
        "default_godowns": defaults,
        "can_change": ctx.role_code == "owner",
    }))
}

pub async fn get_settings(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("purchases", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                Ok(Json(settings_json(c, &acc, &ctx)?))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct GodownInput {
    workspace_id: String,
    godown: Option<String>,
}

#[derive(Deserialize)]
pub struct SettingsInput {
    reading_enabled: Option<bool>,
    model: Option<String>,
    /// A new key (replaces the saved one). Never sent back.
    api_key: Option<String>,
    clear_key: Option<bool>,
    default_godowns: Option<Vec<GodownInput>>,
}

/// The Owner only: reading costs money and sends bill pages to Anthropic.
pub async fn put_settings(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<SettingsInput>,
) -> ApiResult<Json<Value>> {
    if ctx.role_code != "owner" {
        return Err(ApiError::Denied(
            "owner_only",
            "Only the Owner can change purchase settings".into(),
        ));
    }
    let key = match b.api_key.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(k) if (20..=300).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_graphic()) => {
            Some(k.to_string())
        }
        // Never echo the value back, not even in part.
        Some(_) => {
            return Err(ApiError::BadRequest(
                "the API key does not look right; paste it again".into(),
            ));
        }
    };
    if key.is_some() && b.clear_key == Some(true) {
        return Err(ApiError::BadRequest(
            "either save a new key or clear it, not both".into(),
        ));
    }
    let model = match b.model.as_deref().map(str::trim) {
        None => None,
        Some(m)
            if !m.is_empty()
                && m.len() <= 100
                && m.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._:@".contains(&c)) =>
        {
            Some(m.to_string())
        }
        Some(_) => {
            return Err(ApiError::BadRequest(
                "choose a model name such as claude-opus-5-5".into(),
            ));
        }
    };
    state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let old = settings(tx, &acc.org)?;
                let new_key = if b.clear_key == Some(true) { None } else { key.clone().or(old.api_key.clone()) };
                let enabled = b.reading_enabled.unwrap_or(old.reading_enabled && new_key.is_some());
                if enabled && new_key.is_none() {
                    return Err(ApiError::BadRequest("save an API key before turning reading on".into()));
                }
                let model = model.clone().unwrap_or(old.model.clone());
                tx.execute(
                    "INSERT INTO purchase_settings (organisation_id, reading_enabled, api_key, model, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (organisation_id) DO UPDATE SET reading_enabled = ?2, api_key = ?3, model = ?4, updated_at = ?5, updated_by = ?6",
                    params![acc.org, enabled, new_key, model, now_ms(), ctx.auth.user_id],
                )?;
                let mut godown_changes = Vec::new();
                for g in b.default_godowns.iter().flatten() {
                    if acc.co(&g.workspace_id).is_none() {
                        return Err(ApiError::BadRequest("choose one of your companies".into()));
                    }
                    let name = g.godown.as_deref().map(str::trim).filter(|s| !s.is_empty());
                    if name.is_some_and(|n| n.chars().count() > 200) {
                        return Err(ApiError::BadRequest("keep the godown name under 200 characters".into()));
                    }
                    let known = godowns(tx, &g.workspace_id)?;
                    let name = match name {
                        Some(n) if !known.is_empty() => Some(
                            known
                                .iter()
                                .find(|k| k.eq_ignore_ascii_case(n))
                                .cloned()
                                .ok_or_else(|| ApiError::BadRequest(format!("Tally has no godown named \"{n}\"")))?,
                        ),
                        other => other.map(str::to_string),
                    };
                    let before = default_godown(tx, &g.workspace_id)?;
                    match &name {
                        Some(n) => tx.execute(
                            "INSERT INTO purchase_godown_default (workspace_id, godown, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
                             ON CONFLICT (workspace_id) DO UPDATE SET godown = ?2, updated_at = ?3, updated_by = ?4",
                            params![g.workspace_id, n, now_ms(), ctx.auth.user_id],
                        )?,
                        None => tx.execute("DELETE FROM purchase_godown_default WHERE workspace_id = ?1", [&g.workspace_id])?,
                    };
                    if before != name {
                        godown_changes.push(json!({ "workspace_id": g.workspace_id, "from": before, "to": name }));
                    }
                }
                let key_change = if b.clear_key == Some(true) && old.api_key.is_some() {
                    "cleared"
                } else if key.is_some() {
                    "replaced"
                } else {
                    "unchanged"
                };
                // Never the key itself, nor any part of it.
                ctx.audit(
                    tx,
                    "purchase.settings_changed",
                    "purchase_settings",
                    Some(&acc.org),
                    json!({
                        "reading_enabled": [old.reading_enabled, enabled], "model": [old.model, model], "api_key": key_change,
                        "default_godowns": godown_changes,
                    }),
                )?;
                Ok(Json(settings_json(tx, &acc, &ctx)?))
            })
        })
        .await
}

// ---------- creating and listing ----------

#[derive(Deserialize)]
pub struct CreateInput {
    id: Option<String>,
    source: Option<String>,
    kind: Option<String>,
    notes: Option<String>,
    offline: Option<bool>,
    written_at: Option<String>,
}

/// Start a bill (its pages are uploaded next, then reading is started). A phone with no signal
/// makes the ID; sending it again returns the same bill.
pub async fn create_bill(
    State(state): State<AppState>,
    ctx: WsCtx,
    Json(b): Json<CreateInput>,
) -> Result<Json<Value>, PurchaseError> {
    ctx.require("purchases", "create")?;
    let id = client_id(&b.id)?;
    let source = b.source.clone().unwrap_or_else(|| "camera".into());
    if !matches!(source.as_str(), "camera" | "upload") {
        return Err(ApiError::BadRequest("source must be camera or upload".into()).into());
    }
    let kind = b.kind.clone().unwrap_or_else(|| "goods".into());
    if !matches!(kind.as_str(), "goods" | "expense") {
        return Err(ApiError::BadRequest("kind must be goods or expense".into()).into());
    }
    let notes = match b.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) if n.chars().count() > 1000 => {
            return Err(ApiError::BadRequest("keep the notes under 1000 characters".into()).into());
        }
        n => n.map(str::to_string),
    };
    let offline = b.offline.unwrap_or(false);
    let written_at = match b
        .written_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(w) if !books::valid_date(w) => {
            return Err(ApiError::Denied(
                "bad_written_at",
                "the day this was saved on the phone is not valid".into(),
            )
            .into());
        }
        w => w.filter(|_| offline).map(str::to_string),
    };
    Ok(state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let me = &ctx.auth.user_id;
                // Sent again by a phone that did not hear the answer: the same bill, once.
                if let Some((by, org)) = tx
                    .query_row("SELECT created_by, organisation_id FROM purchase_bill WHERE id = ?1", [&id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .optional()?
                {
                    if &by == me && org == acc.org {
                        let bill = visible(tx, &acc, &id)?;
                        return Ok(Json(full_bill(tx, &acc, &bill)?));
                    }
                    return Err(ApiError::Conflict("this bill ID is already used".into()));
                }
                let now = now_ms();
                tx.execute(
                    "INSERT INTO purchase_bill (id, organisation_id, entry_workspace_id, status, kind, source, notes, offline, written_at,
                        created_by, created_at, updated_by, updated_at)
                     VALUES (?1, ?2, ?3, 'to_check', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?9, ?10)",
                    params![id, acc.org, ctx.workspace_id, kind, source, notes, offline, written_at, me, now],
                )?;
                ctx.audit(tx, "purchase.created", "purchase_bill", Some(&id), json!({ "source": source, "kind": kind, "offline": offline, "written_at": written_at }))?;
                let bill = visible(tx, &acc, &id)?;
                Ok(Json(full_bill(tx, &acc, &bill)?))
            })
        })
        .await?)
}

#[derive(Deserialize)]
pub struct ListQuery {
    status: Option<String>,
    /// Paging: the bills made before this bill (the last ID of the previous page).
    before: Option<String>,
    limit: Option<i64>,
}

pub async fn list_bills(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    ctx.require("purchases", "view")?;
    let status = q.status.filter(|s| !s.trim().is_empty());
    if let Some(s) = &status
        && !STATUSES.contains(&s.as_str())
    {
        return Err(ApiError::BadRequest(
            "status must be reading, to_check, ready, read_failed or discarded".into(),
        ));
    }
    let limit = match q.limit {
        None => MAX_LIST,
        Some(n) if (1..=MAX_LIST).contains(&n) => n,
        Some(_) => {
            return Err(ApiError::BadRequest(format!(
                "limit must be from 1 to {MAX_LIST}"
            )));
        }
    };
    let before = q.before.filter(|s| !s.trim().is_empty());
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                // Who sees what, in the query itself (before the limit): bills governed by a company
                // where the person views all purchases; their own bills where they view their own;
                // and bills they made through a company where they view purchases.
                let (mut all, mut own) = (Vec::new(), Vec::new());
                for co in &acc.cos {
                    match co.ctx.perms.scope("purchases", "view") {
                        Some(Scope::Own) => own.push(co.ctx.workspace_id.clone()),
                        Some(_) => all.push(co.ctx.workspace_id.clone()),
                        None => {}
                    }
                }
                let any: Vec<&String> = all.iter().chain(own.iter()).collect();
                let cursor: Option<(i64, String)> = match &before {
                    Some(id) => Some(
                        c.query_row(
                            "SELECT created_at, id FROM purchase_bill WHERE id = ?1 AND organisation_id = ?2",
                            params![id, acc.org],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?
                        .ok_or_else(|| ApiError::BadRequest("before: no such bill".into()))?,
                    ),
                    None => None,
                };
                let bills: Vec<Bill> = c
                    .prepare(&format!(
                        "SELECT {BILL_COLS} FROM purchase_bill
                         WHERE organisation_id = ?1 AND (?2 IS NULL OR status = ?2)
                           AND (COALESCE(workspace_id, entry_workspace_id) IN (SELECT value FROM json_each(?3))
                                OR (created_by = ?6 AND COALESCE(workspace_id, entry_workspace_id) IN (SELECT value FROM json_each(?4)))
                                OR (created_by = ?6 AND entry_workspace_id IN (SELECT value FROM json_each(?5))))
                           AND (?7 IS NULL OR created_at < ?7 OR (created_at = ?7 AND id < ?8))
                         ORDER BY created_at DESC, id DESC LIMIT ?9"
                    ))?
                    .query_map(
                        params![
                            acc.org,
                            status,
                            json!(all).to_string(),
                            json!(own).to_string(),
                            json!(any).to_string(),
                            acc.me,
                            cursor.as_ref().map(|c| c.0),
                            cursor.as_ref().map(|c| c.1.clone()),
                            limit
                        ],
                        bill_row,
                    )?
                    .collect::<rusqlite::Result<_>>()?;
                let next = (bills.len() as i64 == limit).then(|| bills.last().map(|b| b.id.clone())).flatten();
                let mut out = Vec::new();
                for b in bills.iter().filter(|b| acc.sees(b)) {
                    let lines = load_lines(c, &b.id)?;
                    let checks = checks_for(c, &acc, b, &lines)?;
                    let pages = page_rows(c, b)?.len();
                    out.push(summary_json(c, b, pages, &checks, acc.in_company(b))?);
                }
                let can_create = acc.scope(&ctx.workspace_id, "create").is_some();
                let st = settings(c, &acc.org)?;
                let available = st.reading_enabled && st.api_key.is_some();
                Ok(Json(json!({ "bills": out, "next_before": next, "can_create": can_create, "reading_available": available })))
            })
        })
        .await
}

pub async fn get_bill(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    ctx.require("purchases", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let acc = Access::load(c, &ctx)?;
                let b = visible(c, &acc, &id)?;
                Ok(Json(full_bill(c, &acc, &b)?))
            })
        })
        .await
}

// ---------- editing ----------

fn not_editable(b: &Bill) -> ApiError {
    match b.status.as_str() {
        "reading" => ApiError::Denied(
            "reading",
            "This bill is being read. Wait for the reading to finish.".into(),
        ),
        "ready" => ApiError::Denied(
            "not_editable",
            "This bill is marked ready. Reopen it to change it.".into(),
        ),
        _ => ApiError::Denied("not_editable", "This bill was discarded.".into()),
    }
}

fn version_check(b: &Bill, v: Option<i64>) -> ApiResult<()> {
    match v {
        Some(v) if v == b.version => Ok(()),
        Some(_) => Err(ApiError::Conflict(
            "Someone else changed this bill. Open it again to see the latest.".into(),
        )),
        None => Err(ApiError::BadRequest("send the bill's version".into())),
    }
}

fn gstin_input(v: Option<Option<String>>, what: &str) -> ApiResult<Option<Option<String>>> {
    Ok(match v {
        Some(Some(g)) => {
            let g = clean_gstin(&g);
            if !valid_gstin(&g) {
                return Err(ApiError::BadRequest(format!(
                    "the {what} GSTIN is not valid"
                )));
            }
            Some(Some(g))
        }
        other => other,
    })
}

fn opt_text(v: &Value, k: &str, max: usize, line: i64) -> ApiResult<Option<String>> {
    match &v[k] {
        Value::Null => Ok(None),
        Value::String(s) => {
            let t = s.trim();
            if t.chars().count() > max {
                return Err(ApiError::BadRequest(format!(
                    "line {line}: keep {k} under {max} characters"
                )));
            }
            Ok((!t.is_empty()).then(|| t.chars().filter(|c| !c.is_control()).collect()))
        }
        _ => Err(ApiError::BadRequest(format!(
            "line {line}: {k} must be text"
        ))),
    }
}

fn opt_int(v: &Value, k: &str, min: i64, max: i64, line: i64) -> ApiResult<Option<i64>> {
    match &v[k] {
        Value::Null => Ok(None),
        x => match x.as_i64() {
            Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
            _ => Err(ApiError::BadRequest(format!(
                "line {line}: {k} must be a whole number from {min} to {max}"
            ))),
        },
    }
}

fn line_input(v: &Value, line_no: i64) -> ApiResult<Line> {
    if !v.is_object() {
        return Err(ApiError::BadRequest(format!(
            "line {line_no} must be an object"
        )));
    }
    let mut extra = Map::new();
    match &v["extra"] {
        Value::Null => {}
        Value::Object(m) => {
            if m.len() > MAX_COLUMNS {
                return Err(ApiError::BadRequest(format!(
                    "line {line_no}: too many extra values"
                )));
            }
            for (k, x) in m {
                let k = k.trim();
                let val = match x {
                    Value::Null => continue,
                    Value::String(s) => s.trim().to_string(),
                    Value::Number(n) => n.to_string(),
                    _ => {
                        return Err(ApiError::BadRequest(format!(
                            "line {line_no}: extra values must be text"
                        )));
                    }
                };
                if k.is_empty() || k.chars().count() > 100 || val.chars().count() > 500 {
                    return Err(ApiError::BadRequest(format!(
                        "line {line_no}: an extra value is too long"
                    )));
                }
                if !val.is_empty() {
                    extra.insert(k.to_string(), json!(val));
                }
            }
        }
        _ => {
            return Err(ApiError::BadRequest(format!(
                "line {line_no}: extra must be an object"
            )));
        }
    }
    let unsure: Vec<String> = match &v["unsure"] {
        Value::Null => Vec::new(),
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str())
            .map(|s| s.chars().take(100).collect())
            .take(MAX_COLUMNS)
            .collect(),
        _ => {
            return Err(ApiError::BadRequest(format!(
                "line {line_no}: unsure must be a list"
            )));
        }
    };
    const BIG: i64 = 1_000_000_000_000;
    Ok(Line {
        line_no,
        description: opt_text(v, "description", 500, line_no)?,
        hsn: opt_text(v, "hsn", 20, line_no)?,
        qty: opt_int(v, "qty", -BIG, BIG, line_no)?,
        unit: opt_text(v, "unit", 30, line_no)?,
        rate: opt_int(v, "rate", -LIMIT_MONEY, LIMIT_MONEY, line_no)?,
        discount_bp: opt_int(v, "discount_bp", 0, 10_000, line_no)?,
        discount: opt_int(v, "discount", -LIMIT_MONEY, LIMIT_MONEY, line_no)?,
        gst_rate_bp: opt_int(v, "gst_rate_bp", 0, 10_000, line_no)?,
        taxable: opt_int(v, "taxable", -LIMIT_MONEY, LIMIT_MONEY, line_no)?,
        tax: opt_int(v, "tax", -LIMIT_MONEY, LIMIT_MONEY, line_no)?,
        amount: opt_int(v, "amount", -LIMIT_MONEY, LIMIT_MONEY, line_no)?,
        stock_item: opt_text(v, "stock_item", 200, line_no)?,
        stock_item_source: None,
        ledger: opt_text(v, "ledger", 200, line_no)?,
        batch: opt_text(v, "batch", 60, line_no)?,
        expiry: opt_text(v, "expiry", 30, line_no)?,
        mrp: opt_int(v, "mrp", 0, LIMIT_MONEY, line_no)?,
        free_qty: opt_int(v, "free_qty", 0, BIG, line_no)?,
        serial: opt_text(v, "serial", 200, line_no)?,
        extra,
        unsure,
    })
}

fn columns_input(v: &Value) -> ApiResult<Vec<Column>> {
    let a = v
        .as_array()
        .ok_or_else(|| ApiError::BadRequest("columns must be a list".into()))?;
    if a.len() > MAX_COLUMNS {
        return Err(ApiError::BadRequest(format!(
            "a bill can have up to {MAX_COLUMNS} columns"
        )));
    }
    a.iter()
        .enumerate()
        .map(|(i, c)| {
            let heading = c["heading"].as_str().map(str::trim).unwrap_or_default();
            let field = c["field"].as_str().map(str::trim).unwrap_or_default();
            if heading.is_empty() || heading.chars().count() > 100 {
                return Err(ApiError::BadRequest(format!(
                    "column {}: enter its heading (up to 100 characters)",
                    i + 1
                )));
            }
            if !FIELDS.contains(&field) {
                return Err(ApiError::BadRequest(format!(
                    "column {}: choose what it means",
                    i + 1
                )));
            }
            Ok(Column {
                position: i as i64,
                heading: heading.to_string(),
                field: field.to_string(),
            })
        })
        .collect()
}

fn remember_item(
    tx: &Transaction<'_>,
    b: &Bill,
    ws: &str,
    description: &str,
    item: &str,
    me: &str,
) -> rusqlite::Result<bool> {
    let (Some(g), d) = (&b.supplier_gstin, norm_text(description)) else {
        return Ok(false);
    };
    if d.is_empty() || d.chars().count() > 500 {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO supplier_item_map (organisation_id, supplier_gstin, supplier_text_norm, workspace_id, stock_item, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (organisation_id, supplier_gstin, supplier_text_norm, workspace_id) DO UPDATE SET stock_item = ?5, updated_at = ?6, updated_by = ?7",
        params![b.org, g, d, ws, item, now_ms(), me],
    )?;
    Ok(true)
}

fn remember_column(
    tx: &Transaction<'_>,
    b: &Bill,
    heading: &str,
    field: &str,
    me: &str,
) -> rusqlite::Result<bool> {
    let (Some(g), h) = (&b.supplier_gstin, norm_text(heading)) else {
        return Ok(false);
    };
    if h.is_empty() || h.chars().count() > 100 {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO supplier_column_map (organisation_id, supplier_gstin, heading_norm, field, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (organisation_id, supplier_gstin, heading_norm) DO UPDATE SET field = ?4, updated_at = ?5, updated_by = ?6",
        params![b.org, g, h, field, now_ms(), me],
    )?;
    Ok(true)
}

/// PATCH: change the header, the lines (all of them, replaced) and the columns (all of them).
/// Choosing a line's stock item or a column's meaning remembers it for this supplier.
pub async fn update_bill(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, PurchaseError> {
    ctx.require("purchases", "view")?;
    let Value::Object(map) = body else {
        return Err(ApiError::BadRequest("send the changes as an object".into()).into());
    };
    Ok(state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let mut b = visible(tx, &acc, &id)?;
                if !acc.may_edit(&b) {
                    return Err(ApiError::Forbidden);
                }
                if !b.editable() {
                    return Err(not_editable(&b));
                }
                let body = Body(&map);
                version_check(&b, body.int("version", 0, i64::MAX)?.flatten())?;
                let me = ctx.auth.user_id.clone();
                let old = b.clone();
                let old_lines = load_lines(tx, &b.id)?;
                let old_cols = load_columns(tx, &b.id)?;
                let mut changed: Vec<&str> = Vec::new();

                if let Some(k) = body.text("kind", 10)? {
                    let k = k.unwrap_or_else(|| "goods".into());
                    if !matches!(k.as_str(), "goods" | "expense") {
                        return Err(ApiError::BadRequest("kind must be goods or expense".into()));
                    }
                    b.kind = k;
                    changed.push("kind");
                }
                if let Some(v) = body.text("supplier_name", 200)? {
                    b.supplier_name = v;
                    changed.push("supplier_name");
                }
                if let Some(v) = gstin_input(body.text("supplier_gstin", 20)?, "supplier")? {
                    b.supplier_gstin = v;
                    changed.push("supplier_gstin");
                }
                if let Some(v) = gstin_input(body.text("buyer_gstin", 20)?, "buyer")? {
                    b.buyer_gstin = v;
                    changed.push("buyer_gstin");
                }
                if let Some(v) = body.text("bill_no", 60)? {
                    b.bill_no = v;
                    changed.push("bill_no");
                }
                if let Some(v) = body.text("bill_date", 10)? {
                    if v.as_deref().is_some_and(|d| !books::valid_date(d)) {
                        return Err(ApiError::BadRequest("dates must be YYYY-MM-DD".into()));
                    }
                    b.bill_date = v;
                    changed.push("bill_date");
                }
                if let Some(v) = body.text("irn", 100)? {
                    b.irn = v;
                    changed.push("irn");
                }
                for f in MONEY_FIELDS {
                    if let Some(v) = body.int(f, -LIMIT_MONEY, LIMIT_MONEY)? {
                        b.set_m(f, v);
                        changed.push(f);
                    }
                }
                if let Some(v) = body.text("notes", 1000)? {
                    b.notes = v;
                    changed.push("notes");
                }
                // The company: chosen by a person, or found again from a changed buyer GSTIN.
                let chose_company = body.has("workspace_id");
                if chose_company {
                    let ws = body.text("workspace_id", 64)?.flatten();
                    if let Some(w) = &ws
                        && !acc.may_file_in(w)
                    {
                        return Err(ApiError::BadRequest("choose one of your companies where you can enter purchases".into()));
                    }
                    b.ws = ws;
                    changed.push("workspace_id");
                }
                let refind_company = !chose_company && old.buyer_gstin != b.buyer_gstin;
                let company_changed_by_gstin = refind_company && {
                    let found = match &b.buyer_gstin {
                        Some(g) => company_for_gstin(tx, &b.org, g)?,
                        None => None,
                    };
                    if found.is_some() {
                        b.ws = found;
                    }
                    old.ws != b.ws
                };
                if let Some(w) = &b.ws
                    && old.ws.as_deref() != Some(w.as_str())
                    && !acc.may_file_in(w)
                {
                    return Err(ApiError::Denied("company_not_allowed", "The buyer GSTIN is a company where you cannot enter purchases.".into()));
                }
                let company_changed = old.ws != b.ws;
                let supplier_changed = old.supplier_gstin != b.supplier_gstin;
                if company_changed && !body.has("godown") {
                    b.godown = None;
                }
                if let Some(v) = body.text("supplier_ledger", 200)? {
                    b.supplier_ledger = match v {
                        Some(name) => {
                            let ws = b.ws.clone().ok_or_else(|| ApiError::BadRequest("choose the company first".into()))?;
                            Some(ledger_named(tx, &ws, &name)?.ok_or_else(|| ApiError::BadRequest(format!("Tally has no ledger named \"{name}\"")))?)
                        }
                        None => None,
                    };
                    changed.push("supplier_ledger");
                } else if company_changed || supplier_changed {
                    b.supplier_ledger = None;
                }
                if let Some(v) = body.text("godown", 200)? {
                    b.godown = match (v, &b.ws) {
                        (Some(g), Some(ws)) => {
                            let known = godowns(tx, ws)?;
                            if known.is_empty() {
                                Some(g)
                            } else {
                                Some(known.into_iter().find(|k| k.eq_ignore_ascii_case(&g)).ok_or_else(|| ApiError::BadRequest(format!("Tally has no godown named \"{g}\"")))?)
                            }
                        }
                        (Some(_), None) => return Err(ApiError::BadRequest("choose the company first".into())),
                        (None, _) => None,
                    };
                    changed.push("godown");
                }

                // Columns: replaced; a changed meaning is remembered for the supplier.
                let mut remembered_columns = 0;
                if let Some(v) = map.get("columns") {
                    let cols = columns_input(v)?;
                    for c in &cols {
                        let before = old_cols.iter().find(|o| norm_text(&o.heading) == norm_text(&c.heading)).map(|o| o.field.as_str());
                        if before != Some(c.field.as_str()) && remember_column(tx, &b, &c.heading, &c.field, &me)? {
                            remembered_columns += 1;
                        }
                    }
                    save_columns(tx, &b.id, &cols)?;
                    changed.push("columns");
                }

                // Lines: replaced wholesale (the old ones are kept in the audit log).
                let mut remembered_items = 0;
                let mut lines = old_lines.clone();
                let lines_given = map.get("lines").is_some();
                if let Some(v) = map.get("lines") {
                    let a = v.as_array().ok_or_else(|| ApiError::BadRequest("lines must be a list".into()))?;
                    if a.len() > MAX_LINES {
                        return Err(ApiError::BadRequest(format!("a bill can have up to {MAX_LINES} lines")));
                    }
                    let mut new = Vec::with_capacity(a.len());
                    for (i, x) in a.iter().enumerate() {
                        let mut l = line_input(x, i as i64 + 1)?;
                        let prev = old_lines.get(i);
                        if let Some(item) = l.stock_item.clone() {
                            let ws = b.ws.clone().ok_or_else(|| ApiError::BadRequest("choose the company before choosing stock items".into()))?;
                            let name = stock_item_named(tx, &ws, &item)?
                                .ok_or_else(|| ApiError::BadRequest(format!("line {}: Tally has no stock item named \"{item}\"", l.line_no)))?;
                            let same = prev.is_some_and(|p| p.stock_item.as_deref() == Some(name.as_str()) && p.description == l.description);
                            l.stock_item_source = if same { prev.and_then(|p| p.stock_item_source.clone()) } else { Some("person".into()) };
                            if !same
                                && let Some(d) = &l.description
                                && remember_item(tx, &b, &ws, d, &name, &me)?
                            {
                                remembered_items += 1;
                            }
                            l.stock_item = Some(name);
                        }
                        if let Some(led) = l.ledger.clone() {
                            let ws = b.ws.clone().ok_or_else(|| ApiError::BadRequest("choose the company before choosing ledgers".into()))?;
                            l.ledger = Some(
                                ledger_named(tx, &ws, &led)?
                                    .ok_or_else(|| ApiError::BadRequest(format!("line {}: Tally has no ledger named \"{led}\"", l.line_no)))?,
                            );
                        }
                        new.push(l);
                    }
                    lines = new;
                    changed.push("lines");
                }
                let keep = Keep { ledger: body.has("supplier_ledger"), godown: body.has("godown") };
                match_bill(tx, &mut b, &mut lines, keep)?;
                if lines_given || company_changed || supplier_changed || company_changed_by_gstin {
                    save_lines(tx, &b.id, &lines)?;
                }

                // A header field the person has typed or confirmed is no longer "unsure".
                b.unsure_fields.retain(|f| !changed.contains(&f.as_str()));

                // "I checked": set or cleared on request; any other change clears it.
                match body.bool("checked")? {
                    // "I checked" is the tick needed to mark a bill ready: only someone who may mark
                    // it ready may give it.
                    Some(true) if !acc.may_ready(&b) => return Err(ApiError::Forbidden),
                    Some(true) => {
                        b.checked_by = Some(me.clone());
                        b.checked_at = Some(now_ms());
                    }
                    Some(false) => {
                        b.checked_by = None;
                        b.checked_at = None;
                    }
                    None if !changed.is_empty() => {
                        b.checked_by = None;
                        b.checked_at = None;
                    }
                    None => {}
                }
                if b.status == "read_failed" && !changed.is_empty() {
                    b.status = "to_check".into();
                }
                save_bill(tx, &b, Some(&me))?;
                let mut detail = json!({
                    "changed": changed, "checked": body.bool("checked")?, "remembered_items": remembered_items,
                    "remembered_columns": remembered_columns, "status": b.status,
                });
                if company_changed {
                    detail["company"] = json!([old.ws, b.ws]);
                }
                let fields = header_diff(&old, &b);
                if !fields.is_empty() {
                    detail["fields"] = Value::Object(fields);
                }
                if lines_given {
                    detail["lines_replaced"] = json!(old_lines.iter().map(Line::json).collect::<Vec<_>>());
                }
                ctx.audit(tx, "purchase.edited", "purchase_bill", Some(&b.id), detail)?;
                let b = load_bill(tx, &b.id)?.ok_or(ApiError::NotFound)?;
                Ok(Json(full_bill(tx, &acc, &b)?))
            })
        })
        .await?)
}

/// The bill's header values by field, for the audit log.
fn header_values(b: &Bill) -> Vec<(&'static str, Value)> {
    let mut v = vec![
        ("workspace_id", json!(b.ws)),
        ("kind", json!(b.kind)),
        ("supplier_name", json!(b.supplier_name)),
        ("supplier_gstin", json!(b.supplier_gstin)),
        ("supplier_ledger", json!(b.supplier_ledger)),
        ("buyer_gstin", json!(b.buyer_gstin)),
        ("bill_no", json!(b.bill_no)),
        ("bill_date", json!(b.bill_date)),
        ("irn", json!(b.irn)),
    ];
    for f in MONEY_FIELDS {
        v.push((f, json!(b.m(f))));
    }
    v.push(("godown", json!(b.godown)));
    v.push(("notes", json!(b.notes)));
    v
}

/// The header fields that differ: {field: [before, after]}.
fn header_diff(old: &Bill, new: &Bill) -> Map<String, Value> {
    header_values(old)
        .into_iter()
        .zip(header_values(new))
        .filter(|((_, a), (_, b))| a != b)
        .map(|((k, a), (_, b))| (k.to_string(), json!([a, b])))
        .collect()
}

// ---------- actions: read, ready, reopen, discard ----------

#[derive(Deserialize, Default)]
pub struct ActionInput {
    version: Option<i64>,
    checked: Option<bool>,
    reason: Option<String>,
}

/// Who started a reading, for its audit entry when it finishes, and the companies they could
/// enter purchases in at that moment: a reading files the bill under the company of its buyer
/// GSTIN only when that is one of them.
#[derive(Clone)]
struct Actor {
    user: String,
    device: String,
    ws: String,
    file_in: Vec<String>,
}

pub async fn bill_action(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id, action)): Path<(String, String, String)>,
    Json(b): Json<ActionInput>,
) -> Result<Json<Value>, PurchaseError> {
    ctx.require("purchases", "view")?;
    if !matches!(action.as_str(), "read" | "ready" | "reopen" | "discard") {
        return Err(ApiError::NotFound.into());
    }
    if action == "ready" && b.checked == Some(true) && b.version.is_none() {
        return Err(ApiError::BadRequest("send the bill's version".into()).into());
    }
    let (out, start) = state
        .db(move |s| {
            s.store.write(|tx| {
                let acc = Access::load(tx, &ctx)?;
                let actor = Actor {
                    user: ctx.auth.user_id.clone(),
                    device: ctx.auth.device_id.clone(),
                    ws: ctx.workspace_id.clone(),
                    file_in: acc.file_in(),
                };
                let mut bill = visible(tx, &acc, &id)?;
                if let Some(v) = b.version
                    && v != bill.version
                {
                    return Err(ApiError::Conflict("Someone else changed this bill. Open it again to see the latest.".into()));
                }
                let me = ctx.auth.user_id.clone();
                let now = now_ms();
                let mut start = None;
                match action.as_str() {
                    "read" => {
                        if !acc.may_edit(&bill) {
                            return Err(ApiError::Forbidden);
                        }
                        let fresh = bill.status == "reading" && bill.read_started_at.is_some_and(|t| now - t < STALE_READ_MS);
                        if fresh {
                            // Already being read: the same answer, no second reading.
                            return Ok((full_bill(tx, &acc, &bill)?, None));
                        }
                        if !(bill.editable() || bill.status == "reading") {
                            return Err(not_editable(&bill));
                        }
                        let pages = page_rows(tx, &bill)?.len();
                        if pages == 0 {
                            return Err(ApiError::BadRequest("Add a photo or PDF of the bill first.".into()));
                        }
                        tx.execute(
                            "UPDATE purchase_bill SET status = 'reading', read_seq = read_seq + 1, read_started_at = ?2, read_started_by = ?3,
                                read_error = NULL, updated_at = ?2, updated_by = ?3, version = version + 1 WHERE id = ?1",
                            params![bill.id, now, me],
                        )?;
                        ctx.audit(tx, "purchase.read_started", "purchase_bill", Some(&bill.id), json!({ "pages": pages, "seq": bill.read_seq + 1 }))?;
                        start = Some((bill.read_seq + 1, actor));
                    }
                    "ready" => {
                        if !acc.may_ready(&bill) {
                            return Err(ApiError::Forbidden);
                        }
                        if bill.status != "to_check" {
                            return Err(match bill.status.as_str() {
                                "read_failed" => ApiError::Denied("wrong_status", "Check and correct the bill before marking it ready.".into()),
                                _ => not_editable(&bill),
                            });
                        }
                        let lines = load_lines(tx, &bill.id)?;
                        let found = checks(tx, &acc, &bill, &lines)?;
                        let blocks: Vec<&Value> = found.iter().filter(|c| c["level"] == "block").collect();
                        if !blocks.is_empty() {
                            let msgs: Vec<&str> = blocks.iter().filter_map(|c| c["message"].as_str()).collect();
                            return Err(ApiError::Denied("blocked", format!("Not ready yet: {}", msgs.join(" "))));
                        }
                        let warns: Vec<Value> = found.iter().filter(|c| c["level"] == "warn").map(|c| c["code"].clone()).collect();
                        if b.checked == Some(true) {
                            bill.checked_by = Some(me.clone());
                            bill.checked_at = Some(now);
                        }
                        if !warns.is_empty() && bill.checked_by.is_none() {
                            return Err(ApiError::Denied("needs_check", "Some things need a look. Tick \"I checked\" once you have checked them against the bill.".into()));
                        }
                        bill.status = "ready".into();
                        bill.ready_by = Some(me.clone());
                        bill.ready_at = Some(now);
                        save_bill(tx, &bill, Some(&me))?;
                        ctx.audit(tx, "purchase.ready", "purchase_bill", Some(&bill.id), json!({ "warnings": warns, "checked_by": bill.checked_by }))?;
                    }
                    "reopen" => {
                        if !acc.may_ready(&bill) {
                            return Err(ApiError::Forbidden);
                        }
                        if bill.status != "ready" {
                            return Err(ApiError::Denied("wrong_status", "Only a bill marked ready can be reopened.".into()));
                        }
                        let was = (bill.ready_by.clone(), bill.ready_at);
                        bill.status = "to_check".into();
                        bill.ready_by = None;
                        bill.ready_at = None;
                        save_bill(tx, &bill, Some(&me))?;
                        ctx.audit(tx, "purchase.reopened", "purchase_bill", Some(&bill.id), json!({ "was_ready_by": was.0, "was_ready_at": was.1 }))?;
                    }
                    _ => {
                        if !acc.may_discard(&bill) {
                            return Err(ApiError::Forbidden);
                        }
                        if bill.status == "discarded" {
                            return Err(ApiError::Denied("wrong_status", "This bill is already discarded.".into()));
                        }
                        let reason = b.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).ok_or_else(|| ApiError::BadRequest("say why the bill is discarded".into()))?;
                        if reason.chars().count() > 500 {
                            return Err(ApiError::BadRequest("keep the reason under 500 characters".into()));
                        }
                        let from = bill.status.clone();
                        bill.status = "discarded".into();
                        bill.discarded_by = Some(me.clone());
                        bill.discarded_at = Some(now);
                        bill.discard_reason = Some(reason.to_string());
                        save_bill(tx, &bill, Some(&me))?;
                        ctx.audit(tx, "purchase.discarded", "purchase_bill", Some(&bill.id), json!({ "reason": reason, "from": from }))?;
                    }
                }
                let bill = load_bill(tx, &bill.id)?.ok_or(ApiError::NotFound)?;
                Ok((full_bill(tx, &acc, &bill)?, start.map(|(seq, actor)| (bill.id.clone(), seq, actor))))
            })
        })
        .await?;
    if let Some((id, seq, actor)) = start {
        let task = tokio::spawn(run_read(state.clone(), id.clone(), seq, actor.clone()));
        // A reading that panics still ends: the bill is marked failed so it can be read again.
        tokio::spawn(async move {
            if task.await.is_err() {
                tracing::warn!("bill reading: the reading stopped unexpectedly");
                mark_read_failed(
                    &state,
                    id,
                    seq,
                    actor,
                    "Reading stopped unexpectedly. Try reading it again.",
                )
                .await;
            }
        });
    }
    Ok(Json(out))
}

// ---------- reading in the background ----------

/// Read the bill's pages and save what was found (only if this is still the newest reading).
async fn run_read(state: AppState, id: String, seq: i64, actor: Actor) {
    // At most READS_AT_ONCE readings at a time (decoding photos takes memory); the rest wait.
    let Ok(_permit) = bill_read::READS.acquire().await else {
        return;
    };
    let loaded = {
        let id = id.clone();
        state
            .db(move |s| {
                s.store.read(|c| -> ApiResult<_> {
                    let b = load_bill(c, &id)?.ok_or(ApiError::NotFound)?;
                    let st = settings(c, &b.org)?;
                    let mut pages = Vec::new();
                    for (pid, _, mime, ..) in page_rows(c, &b)? {
                        let bytes: Vec<u8> = c.query_row(
                            "SELECT bytes FROM attachment_blob WHERE attachment_id = ?1",
                            [&pid],
                            |r| r.get(0),
                        )?;
                        pages.push(Page { mime, bytes });
                    }
                    Ok((st, pages))
                })
            })
            .await
    };
    let (st, pages) = match loaded {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!(error = %e, "bill reading: could not load the bill");
            let fail = Err(ReadFailure(
                "The bill's pages could not be loaded. Try reading it again.".into(),
            ));
            save_reading(&state, id, seq, actor, None, fail, None).await;
            return;
        }
    };
    let qr_pages = pages.clone();
    let qr = tokio::task::spawn_blocking(move || bill_read::find_einvoice(&qr_pages))
        .await
        .ok()
        .flatten();
    let (ai, model): (Result<Option<ReadBill>, ReadFailure>, Option<String>) = match st.api_key {
        Some(key) if st.reading_enabled => {
            let reader = state.bill_reader();
            let req = ReadRequest {
                api_key: key,
                model: st.model.clone(),
                pages,
            };
            let res = match tokio::time::timeout(
                bill_read::READ_TIMEOUT + std::time::Duration::from_secs(60),
                reader.read(req),
            )
            .await
            {
                Ok(r) => r.map(Some),
                Err(_) => Err(ReadFailure(
                    "Reading took too long and was stopped. Try reading it again.".into(),
                )),
            };
            (res, Some(st.model))
        }
        _ => (Ok(None), None),
    };
    save_reading(&state, id, seq, actor, qr, ai, model).await;
}

async fn save_reading(
    state: &AppState,
    id: String,
    seq: i64,
    actor: Actor,
    qr: Option<QrInvoice>,
    ai: Result<Option<ReadBill>, ReadFailure>,
    model: Option<String>,
) {
    let res = {
        let (id, actor) = (id.clone(), actor.clone());
        state
            .db(move |s| {
                s.store.write(|tx| {
                    apply_reading(
                        tx,
                        &id,
                        seq,
                        &actor,
                        qr.as_ref(),
                        ai.as_ref().map(Option::as_ref),
                        model.as_deref(),
                    )
                })
            })
            .await
    };
    if let Err(e) = res {
        tracing::warn!(error = %e, "bill reading: could not save the result");
        mark_read_failed(
            state,
            id,
            seq,
            actor,
            "What was read could not be saved. Try reading it again.",
        )
        .await;
    }
}

/// Best effort: mark this reading failed (only if it is still the bill's newest reading and the
/// bill is still being read), so the bill does not stay "reading".
async fn mark_read_failed(state: &AppState, id: String, seq: i64, actor: Actor, why: &'static str) {
    let res = state
        .db(move |s| {
            s.store.write(|tx| -> ApiResult<()> {
                let n = tx.execute(
                    "UPDATE purchase_bill SET status = 'read_failed', read_error = ?3, read_at = ?4, updated_at = ?4, version = version + 1
                     WHERE id = ?1 AND read_seq = ?2 AND status = 'reading'",
                    params![id, seq, why, now_ms()],
                )?;
                if n > 0 {
                    audit::append(
                        tx,
                        &AuditEntry {
                            workspace_id: Some(&actor.ws),
                            actor_user_id: Some(&actor.user),
                            actor_device_id: Some(&actor.device),
                            action: "purchase.read",
                            entity_type: "purchase_bill",
                            entity_id: Some(&id),
                            detail: json!({ "status": "read_failed", "error": why, "seq": seq }),
                        },
                    )?;
                }
                Ok(())
            })
        })
        .await;
    if let Err(e) = res {
        tracing::warn!(error = %e, "bill reading: could not mark the reading failed");
    }
}

fn text_val(s: &Option<String>, max: usize) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.chars().filter(|c| !c.is_control()).take(max).collect())
}

/// Lines from the reader's cells, by what each column means.
fn lines_from(read: &ReadBill, cols: &[Column]) -> Vec<Line> {
    let mut out = Vec::new();
    for rl in read.lines.iter().take(MAX_LINES) {
        let mut l = Line {
            line_no: out.len() as i64 + 1,
            ..Default::default()
        };
        let mut tax: Option<i64> = None;
        for (i, col) in cols.iter().enumerate() {
            let Some(v) = rl
                .cells
                .get(i)
                .cloned()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let money = || bill_read::parse_scaled(&v, 2);
            let set_text = |slot: &mut Option<String>, max: usize| {
                if slot.is_none() {
                    *slot = Some(v.chars().take(max).collect());
                }
            };
            // A number that could not be understood: kept as printed, and marked unsure.
            let mut parsed = true;
            match col.field.as_str() {
                "description" => set_text(&mut l.description, 500),
                "hsn" => set_text(&mut l.hsn, 20),
                "qty" => {
                    let (q, unit) = bill_read::parse_qty(&v);
                    parsed = q.is_some();
                    l.qty = l.qty.or(q);
                    if l.unit.is_none() {
                        l.unit = unit;
                    }
                }
                "unit" => l.unit = Some(v.chars().take(30).collect()),
                "rate" => {
                    let m = money();
                    parsed = m.is_some();
                    l.rate = l.rate.or(m);
                }
                "discount" => {
                    if v.contains('%') {
                        let p = bill_read::parse_percent(&v);
                        parsed = p.is_some();
                        l.discount_bp = l.discount_bp.or(p);
                    } else {
                        let m = money();
                        parsed = m.is_some();
                        l.discount = l.discount.or(m);
                    }
                }
                "gst_rate" => {
                    let p = bill_read::parse_percent(&v);
                    parsed = p.is_some();
                    l.gst_rate_bp = l.gst_rate_bp.or(p);
                }
                "taxable" => {
                    let m = money();
                    parsed = m.is_some();
                    l.taxable = l.taxable.or(m);
                }
                "tax" => match money() {
                    Some(m) => tax = Some(tax.unwrap_or(0) + m),
                    None => parsed = false,
                },
                "amount" => {
                    let m = money();
                    parsed = m.is_some();
                    l.amount = l.amount.or(m);
                }
                "batch" => set_text(&mut l.batch, 60),
                "expiry" => {
                    if l.expiry.is_none() {
                        l.expiry = Some(
                            bill_read::dmy_to_iso(&v)
                                .unwrap_or_else(|| v.chars().take(30).collect()),
                        );
                    }
                }
                "mrp" => {
                    let m = money().filter(|m| *m >= 0);
                    parsed = m.is_some();
                    l.mrp = l.mrp.or(m);
                }
                "free_qty" => {
                    let q = bill_read::parse_qty(&v).0.filter(|q| *q >= 0);
                    parsed = q.is_some();
                    l.free_qty = l.free_qty.or(q);
                }
                "serial" => set_text(&mut l.serial, 200),
                f @ ("model" | "colour" | "size") => {
                    l.extra
                        .entry(f.to_string())
                        .or_insert(json!(v.chars().take(500).collect::<String>()));
                }
                _ => {
                    l.extra
                        .entry(col.heading.clone())
                        .or_insert(json!(v.chars().take(500).collect::<String>()));
                }
            }
            if !parsed {
                l.extra
                    .entry(format!("{} (as printed)", col.field))
                    .or_insert(json!(v.chars().take(500).collect::<String>()));
                if !l.unsure.contains(&col.field) {
                    l.unsure.push(col.field.clone());
                }
            }
        }
        l.tax = tax;
        for u in &rl.unsure {
            if let Some(c) = cols.iter().find(|c| norm_text(&c.heading) == norm_text(u)) {
                let name = if c.field == "extra" {
                    c.heading.clone()
                } else {
                    c.field.clone()
                };
                if !l.unsure.contains(&name) {
                    l.unsure.push(name);
                }
            }
        }
        if !l.is_empty() {
            out.push(l);
        }
    }
    out
}

fn apply_reading(
    tx: &Transaction<'_>,
    id: &str,
    seq: i64,
    actor: &Actor,
    qr: Option<&QrInvoice>,
    ai: Result<Option<&ReadBill>, &ReadFailure>,
    model: Option<&str>,
) -> ApiResult<()> {
    let Some(mut b) = load_bill(tx, id)? else {
        return Ok(());
    };
    // Discarded, or read again since: this result is no longer wanted.
    if b.read_seq != seq || b.status != "reading" {
        return Ok(());
    }
    let before = (b.ws.clone(), b.supplier_gstin.clone());
    let old_bill = b.clone();
    let old_lines = load_lines(tx, &b.id)?;
    let mut lines = old_lines.clone();
    let mut cols_saved = None;
    let mut conflicts = Vec::new();
    if let Ok(Some(r)) = ai {
        if let Some(k) = text_val(&r.kind, 10).filter(|k| k == "goods" || k == "expense") {
            b.kind = k;
        }
        let mut unsure: Vec<String> = r
            .unsure_fields
            .iter()
            .filter(|f| HEADER_FIELDS.contains(&f.as_str()))
            .cloned()
            .collect();
        let mut gst = |v: &Option<String>, field: &str, slot: &mut Option<String>| {
            if let Some(g) = text_val(v, 30).map(|g| clean_gstin(&g)) {
                if g.len() == 15 && valid_gstin(&g) {
                    *slot = Some(g);
                } else if !unsure.iter().any(|u| u == field) {
                    unsure.push(field.to_string());
                }
            }
        };
        gst(&r.supplier_gstin, "supplier_gstin", &mut b.supplier_gstin);
        gst(&r.buyer_gstin, "buyer_gstin", &mut b.buyer_gstin);
        if let Some(n) = text_val(&r.supplier_name, 200) {
            b.supplier_name = Some(n);
        }
        if let Some(n) = text_val(&r.bill_no, 60) {
            b.bill_no = Some(n);
        }
        if let Some(d) = text_val(&r.bill_date, 20) {
            match bill_read::dmy_to_iso(&d) {
                Some(iso) => b.bill_date = Some(iso),
                None => {
                    if !unsure.iter().any(|u| u == "bill_date") {
                        unsure.push("bill_date".into());
                    }
                }
            }
        }
        if let Some(n) = text_val(&r.irn, 100) {
            b.irn = Some(n);
        }
        for (f, v) in [
            ("taxable", &r.taxable),
            ("cgst", &r.cgst),
            ("sgst", &r.sgst),
            ("igst", &r.igst),
            ("cess", &r.cess),
            ("other_charges", &r.other_charges),
            ("round_off", &r.round_off),
            ("total", &r.total),
        ] {
            if let Some(t) = text_val(v, 40) {
                match bill_read::parse_scaled(&t, 2).filter(|m| m.abs() < LIMIT_MONEY) {
                    Some(m) => b.set_m(f, Some(m)),
                    None => {
                        if !unsure.iter().any(|u| u == f) {
                            unsure.push(f.to_string());
                        }
                    }
                }
            }
        }
        b.unsure_fields = unsure;
        if !r.columns.is_empty() || !r.lines.is_empty() {
            let mut cols = Vec::new();
            for (i, c) in r.columns.iter().take(MAX_COLUMNS).enumerate() {
                let heading = c
                    .heading
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(100)
                    .collect::<String>();
                let heading = if heading.is_empty() {
                    format!("Column {}", i + 1)
                } else {
                    heading
                };
                let field = if FIELDS.contains(&c.field.as_str()) {
                    c.field.clone()
                } else {
                    "extra".into()
                };
                cols.push(Column {
                    position: i as i64,
                    heading,
                    field,
                });
            }
            cols_saved = Some(cols);
        }
    }
    // The QR code wins for what it carries; a different reading is kept as a warning.
    if let Some(q) = qr {
        let mut take = |field: &str,
                        slot: &mut Option<String>,
                        qv: &Option<String>,
                        norm: fn(&str) -> String| {
            if let Some(x) = qv {
                if let Some(cur) = slot.as_deref()
                    && norm(cur) != norm(x)
                {
                    conflicts.push(json!({ "field": field, "read": cur, "qr": x }));
                }
                *slot = Some(x.clone());
            }
        };
        let seller = q.seller_gstin.clone().filter(|g| valid_gstin(g));
        let buyer = q.buyer_gstin.clone().filter(|g| valid_gstin(g));
        take(
            "supplier_gstin",
            &mut b.supplier_gstin,
            &seller,
            clean_gstin,
        );
        take("buyer_gstin", &mut b.buyer_gstin, &buyer, clean_gstin);
        let doc_no = q.doc_no.clone().map(|d| d.chars().take(60).collect());
        take("bill_no", &mut b.bill_no, &doc_no, norm_bill_no);
        take("bill_date", &mut b.bill_date, &q.doc_date, |s| {
            s.to_string()
        });
        let irn = q.irn.clone().map(|d| d.chars().take(100).collect());
        take("irn", &mut b.irn, &irn, |s| s.to_string());
        if b.m("total").is_none() {
            b.set_m("total", q.total);
        }
        b.from_qr = true;
        b.qr_json = Some(q.raw.to_string());
        b.unsure_fields.retain(|f| {
            !matches!(
                f.as_str(),
                "supplier_gstin" | "buyer_gstin" | "bill_no" | "bill_date" | "irn"
            )
        });
    } else {
        // No QR code on the pages this time: nothing is "read from QR" any more.
        b.from_qr = false;
        b.qr_json = None;
    }
    b.qr_conflicts = (!conflicts.is_empty()).then(|| Value::Array(conflicts.clone()).to_string());
    // Saved column meanings for this supplier win over the reader's choice.
    if let Some(cols) = cols_saved.as_mut() {
        if let Some(g) = &b.supplier_gstin {
            for c in cols.iter_mut() {
                if let Some(f) = tx
                    .query_row(
                        "SELECT field FROM supplier_column_map WHERE organisation_id = ?1 AND supplier_gstin = ?2 AND heading_norm = ?3",
                        params![b.org, g, norm_text(&c.heading)],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    c.field = f;
                }
            }
        }
        if let Ok(Some(r)) = ai {
            lines = lines_from(r, cols);
        }
        save_columns(tx, &b.id, cols)?;
    }
    // The company of the buyer GSTIN, only when the person who started the reading may enter
    // purchases there. Otherwise the bill is left without a company (a check blocks it): the QR
    // code is not verified, and a bill must never bring someone into another company's Tally data.
    if let Some(g) = &b.buyer_gstin
        && let Some(ws) = company_for_gstin(tx, &b.org, g)?
    {
        b.ws = actor.file_in.contains(&ws).then_some(ws);
    }
    if b.ws != before.0 || b.supplier_gstin != before.1 {
        b.supplier_ledger = None;
    }
    if b.ws != before.0 {
        b.godown = None;
    }
    match_bill(tx, &mut b, &mut lines, Keep::default())?;
    save_lines(tx, &b.id, &lines)?;
    let (status, error) = match ai {
        Err(f) => ("read_failed", Some(f.0.clone())),
        Ok(_) => ("to_check", None),
    };
    b.status = status.into();
    b.read_error = error.clone();
    b.read_at = Some(now_ms());
    b.read_model = model
        .map(str::to_string)
        .filter(|_| matches!(ai, Ok(Some(_)) | Err(_)));
    b.checked_by = None;
    b.checked_at = None;
    save_bill(tx, &b, None)?;
    let mut detail = json!({
        "status": status, "from_qr": qr.is_some(), "ai": matches!(ai, Ok(Some(_))), "model": b.read_model, "error": error,
        "lines": lines.len(), "columns": cols_saved.as_ref().map(Vec::len), "qr_conflicts": conflicts.len(), "seq": seq,
    });
    // Header values the reading changed, with what they were before: {field: [before, after]}.
    let fields = header_diff(&old_bill, &b);
    if !fields.is_empty() {
        detail["fields"] = Value::Object(fields);
    }
    if cols_saved.is_some() && !old_lines.is_empty() {
        detail["lines_replaced"] = json!(old_lines.iter().map(Line::json).collect::<Vec<_>>());
    }
    audit::append(
        tx,
        &AuditEntry {
            workspace_id: Some(&actor.ws),
            actor_user_id: Some(&actor.user),
            actor_device_id: Some(&actor.device),
            action: "purchase.read",
            entity_type: "purchase_bill",
            entity_id: Some(&b.id),
            detail,
        },
    )?;
    Ok(())
}

/// At start-up: readings cut off by a restart are marked failed, so they can be read again.
pub fn recover_interrupted_reads(store: &vk_store::Store) -> usize {
    let res = store.write(|tx| -> ApiResult<usize> {
        let ids: Vec<(String, String)> = tx
            .prepare("SELECT id, entry_workspace_id FROM purchase_bill WHERE status = 'reading'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, ws) in &ids {
            tx.execute(
                "UPDATE purchase_bill SET status = 'read_failed', read_error = ?2, updated_at = ?3, version = version + 1 WHERE id = ?1",
                params![id, "Reading stopped when the server restarted. Read it again.", now_ms()],
            )?;
            audit::append(
                tx,
                &AuditEntry {
                    workspace_id: Some(ws),
                    action: "purchase.read_interrupted",
                    entity_type: "purchase_bill",
                    entity_id: Some(id),
                    detail: json!({}),
                    ..Default::default()
                },
            )?;
        }
        Ok(ids.len())
    });
    match res {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(error = %e, "could not mark interrupted bill readings");
            0
        }
    }
}

// ---------- errors ----------

pub struct PurchaseError(ApiError);

impl From<ApiError> for PurchaseError {
    fn from(e: ApiError) -> Self {
        PurchaseError(e)
    }
}

impl axum::response::IntoResponse for PurchaseError {
    fn into_response(self) -> axum::response::Response {
        match self.0 {
            ApiError::Denied(
                code @ ("reading" | "not_editable" | "wrong_status" | "blocked" | "needs_check"),
                message,
            ) => (
                axum::http::StatusCode::CONFLICT,
                Json(json!({ "error": code, "message": message })),
            )
                .into_response(),
            ApiError::Denied(code @ "bad_written_at", message) => (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({ "error": code, "message": message })),
            )
                .into_response(),
            e => e.into_response(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_follow_the_columns_meanings() {
        let read = ReadBill {
            lines: vec![bill_read::ReadLine {
                cells: vec![
                    Some("Ceiling Fan 1200mm".into()),
                    Some("10 Nos".into()),
                    Some("1,250.00".into()),
                    Some("5%".into()),
                    Some("Brown".into()),
                    Some("W-17".into()),
                    Some("118.75".into()),
                    Some("118.75".into()),
                ],
                unsure: vec!["Shade".into()],
            }],
            ..Default::default()
        };
        let cols: Vec<Column> = [
            ("Item", "description"),
            ("Qty", "qty"),
            ("Rate", "rate"),
            ("Disc", "discount"),
            ("Shade", "colour"),
            ("Warranty Code", "extra"),
            ("CGST", "tax"),
            ("SGST", "tax"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (h, f))| Column {
            position: i as i64,
            heading: h.to_string(),
            field: f.to_string(),
        })
        .collect();
        let l = &lines_from(&read, &cols)[0];
        assert_eq!(l.description.as_deref(), Some("Ceiling Fan 1200mm"));
        assert_eq!((l.qty, l.unit.as_deref()), (Some(10_000), Some("Nos")));
        assert_eq!(l.rate, Some(125_000));
        assert_eq!(l.discount_bp, Some(500));
        assert_eq!(l.tax, Some(23_750));
        assert_eq!(l.extra["colour"], "Brown");
        assert_eq!(l.extra["Warranty Code"], "W-17");
        assert_eq!(l.unsure, vec!["colour".to_string()]);
    }

    #[test]
    fn cells_that_are_not_numbers_are_kept_and_marked_unsure() {
        let read = ReadBill {
            lines: vec![bill_read::ReadLine {
                cells: vec![
                    Some("Fan".into()),
                    Some("ten".into()),
                    Some("1,2O0.00".into()),
                    Some("12.5".into()),
                ],
                unsure: vec![],
            }],
            ..Default::default()
        };
        let cols: Vec<Column> = [
            ("Item", "description"),
            ("Qty", "qty"),
            ("Rate", "rate"),
            ("Amount", "amount"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (h, f))| Column {
            position: i as i64,
            heading: h.to_string(),
            field: f.to_string(),
        })
        .collect();
        let l = &lines_from(&read, &cols)[0];
        assert_eq!((l.qty, l.rate, l.amount), (None, None, Some(1250)));
        assert_eq!(l.unsure, vec!["qty".to_string(), "rate".to_string()]);
        assert_eq!(l.extra["qty (as printed)"], "ten");
        assert_eq!(l.extra["rate (as printed)"], "1,2O0.00");
    }

    #[test]
    fn bill_numbers_compare_without_case_or_spaces() {
        assert_eq!(norm_bill_no(" inv / 0042 "), "INV/0042");
        assert_eq!(norm_text("  Ceiling   FAN "), "ceiling fan");
    }
}
