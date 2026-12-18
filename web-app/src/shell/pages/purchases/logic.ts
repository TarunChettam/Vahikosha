// Rules for supplier bills, kept out of the screens so they can be tested: labels, numbers typed
// by a person, what each printed column shows, moving values when a column's meaning changes,
// totals, checks and the changes sent to the server. Nothing here talks to the network.
//
// Nothing in Purchases writes to Tally (P1). The server decides who may do what (the bill's `can`
// flags) and runs the checks; the screen only shows them.

import type { BridgeError } from "../../../bridge/types";
import { percent, rupees } from "../../../ui/money";
import { sentence } from "../attachments/logic";
import type { Bill, BillKind, BillSummary, Check, Column, Field, Line, Status } from "./types";

// ---------- labels ----------

export const STATUS: Record<Status, [string, "neutral" | "success" | "warning" | "danger" | "info"]> = {
  reading: ["Reading", "info"],
  to_check: ["To check", "warning"],
  ready: ["Ready to push", "success"],
  read_failed: ["Could not read", "danger"],
  discarded: ["Discarded", "neutral"],
};

/** The list's tabs, in the order the work flows. */
export const TABS: { id: Status; label: string; empty: string }[] = [
  { id: "to_check", label: "To check", empty: "No bill is waiting to be checked." },
  { id: "reading", label: "Reading", empty: "No bill is being read right now." },
  { id: "ready", label: "Ready to push", empty: "No bill is marked ready yet. Pushing to Tally comes in a later update." },
  { id: "read_failed", label: "Could not read", empty: "Every bill was read." },
  { id: "discarded", label: "Discarded", empty: "No bill was discarded." },
];

/** How a bill shows in the list: the supplier text, a short note under it, and the badge (null:
 *  the counts of checks). A bill that could not be read or was discarded never shows "OK": its
 *  checks do not matter until it is read or reopened. */
export function listState(b: Pick<BillSummary, "status" | "supplier_ledger" | "supplier_name" | "read_error" | "discard_reason">): {
  supplier: string; note: string | null; badge: [string, "neutral" | "success" | "warning" | "danger" | "info"] | null;
} {
  const named = b.supplier_ledger ?? b.supplier_name;
  const reason = (t: string | null | undefined) => (t?.trim() ? t.trim() : null);
  switch (b.status) {
    case "reading":
      return { supplier: named ?? "Being read…", note: null, badge: STATUS.reading };
    case "read_failed":
      return { supplier: named ?? "Could not read", note: reason(b.read_error) ?? "The pages could not be read. Open it to read again or type it in.", badge: STATUS.read_failed };
    case "discarded":
      return { supplier: named ?? "Not read", note: reason(b.discard_reason) ? `Why: ${reason(b.discard_reason)}` : "Open it to see who discarded it and why.", badge: STATUS.discarded };
    default:
      return { supplier: named ?? "Not read yet", note: null, badge: null };
  }
}

export const KIND_LABEL: Record<BillKind, string> = { goods: "Goods", expense: "Expense" };

/** What a column can mean, in the order offered in the dropdown. */
export const FIELD_LABEL: Record<Field, string> = {
  description: "Item description",
  hsn: "HSN/SAC",
  qty: "Quantity",
  unit: "Unit",
  rate: "Rate",
  discount: "Discount",
  gst_rate: "GST rate",
  taxable: "Taxable value",
  tax: "Tax amount",
  amount: "Amount",
  batch: "Batch",
  expiry: "Expiry",
  mrp: "MRP",
  free_qty: "Free quantity",
  serial: "Serial number",
  model: "Model",
  colour: "Colour",
  size: "Size",
  extra: "Other (kept as printed)",
};
export const FIELDS = Object.keys(FIELD_LABEL) as Field[];

/** Columns offered when the bill had none (typed in by hand, or not read). */
export const DEFAULT_COLUMNS: Column[] = [
  { heading: "Description", field: "description" },
  { heading: "HSN", field: "hsn" },
  { heading: "Qty", field: "qty" },
  { heading: "Unit", field: "unit" },
  { heading: "Rate", field: "rate" },
  { heading: "GST %", field: "gst_rate" },
  { heading: "Taxable", field: "taxable" },
  { heading: "Amount", field: "amount" },
];

export const NUMERIC: ReadonlySet<Field> = new Set(["qty", "rate", "discount", "gst_rate", "taxable", "tax", "amount", "mrp", "free_qty"]);

// ---------- numbers typed by a person ----------

/**
 * "1,250.50" with `decimals` 2 -> 125050. Commas, spaces and ₹ are ignored; a leading minus is
 * kept. Null for empty text, undefined when it is not a number (or has too many decimals).
 * Exact: no floating point.
 */
export function parseScaled(text: string, decimals: number): number | null | undefined {
  const t = text.replace(/[,\s₹]/g, "").replace(/^Rs\.?/i, "");
  if (!t) return null;
  const m = /^(-)?(\d{0,13})(?:\.(\d*))?$/.exec(t);
  if (!m || (!m[2] && !m[3])) return undefined;
  const frac = m[3] ?? "";
  if (frac.length > decimals) return undefined;
  const n = Number(m[2] || "0") * 10 ** decimals + Number((frac + "0".repeat(decimals)).slice(0, decimals) || "0");
  if (!Number.isSafeInteger(n)) return undefined;
  return m[1] && n !== 0 ? -n : n;
}

export const parseMoney = (t: string) => parseScaled(t, 2);
export const parseQtyNumber = (t: string) => parseScaled(t, 3);

/** "10 Nos" -> 10000 thousandths and "Nos"; "10" -> no unit. Undefined when not a quantity. */
export function parseQty(text: string): { qty: number | null; unit: string | null } | undefined {
  const t = text.trim();
  if (!t) return { qty: null, unit: null };
  const m = /^(-?[\d,]*\.?\d*)\s*([A-Za-z][A-Za-z.\s]{0,29})?$/.exec(t);
  if (!m || !m[1]) return undefined;
  const q = parseQtyNumber(m[1]);
  if (q === undefined || q === null) return undefined;
  return { qty: q, unit: m[2]?.trim() || null };
}

/** "18%" or "18" -> 1800 basis points (0 to 100%). */
export function parsePercent(text: string): number | null | undefined {
  const v = parseScaled(text.replace(/%/g, ""), 2);
  if (v === null || v === undefined) return v;
  return v >= 0 && v <= 10_000 ? v : undefined;
}

/** 10500 thousandths -> "10.5" (no grouping, for a box a person edits). */
export function qtyText(thousandths: number | null): string {
  if (thousandths == null) return "";
  const neg = thousandths < 0;
  const a = Math.abs(thousandths);
  const whole = Math.floor(a / 1000);
  const frac = String(a % 1000).padStart(3, "0").replace(/0+$/, "");
  return `${neg ? "-" : ""}${whole}${frac ? `.${frac}` : ""}`;
}

/** Paise for a box: "1,250.00"; empty for none. */
export const moneyText = (p: number | null | undefined) => (p == null ? "" : rupees(p));

const percentText = (bp: number | null | undefined) => (bp == null ? "" : percent(bp));

// ---------- what a printed column shows ----------

/** The name a line's `unsure` list uses for this column: its field, or its heading when it is
 *  kept as printed. */
export const unsureKey = (c: Column) => (c.field === "extra" ? c.heading : c.field);

/** The first column with this meaning: values of a meaning shown in two columns (CGST and SGST
 *  both "Tax amount") are added together and shown in the first. */
export function firstOf(columns: Column[], field: Field, heading?: string): number {
  return columns.findIndex((c) => c.field === field && (field !== "extra" || c.heading === heading));
}

/** The text a cell shows for one line. `columns` decides whether the unit goes with the quantity
 *  (when no column of its own shows it). */
export function cellText(l: Line, c: Column, columns: Column[]): string {
  switch (c.field) {
    case "description": case "hsn": case "unit": case "batch": case "expiry": case "serial":
      return l[c.field] ?? "";
    case "qty": {
      const q = qtyText(l.qty);
      return q && l.unit && firstOf(columns, "unit") < 0 ? `${q} ${l.unit}` : q;
    }
    case "free_qty": return qtyText(l.free_qty);
    case "rate": case "taxable": case "tax": case "amount": case "mrp":
      return moneyText(l[c.field]);
    case "discount": return l.discount_bp != null ? percentText(l.discount_bp) : moneyText(l.discount);
    case "gst_rate": return percentText(l.gst_rate_bp);
    case "model": case "colour": case "size": return l.extra[c.field] ?? "";
    case "extra": return l.extra[c.heading] ?? "";
  }
}

/** Put a typed value into a line. Returns the changed line, or an error in plain words. The
 *  reader's "unsure" mark for this cell goes: the person has looked at it. */
export function setCell(l: Line, c: Column, text: string, columns: Column[]): { line: Line } | { error: string } {
  const t = text.trim();
  const next: Line = { ...l, extra: { ...l.extra }, unsure: l.unsure.filter((u) => u !== unsureKey(c)) };
  const money = (k: "rate" | "taxable" | "tax" | "amount" | "mrp") => {
    const v = parseMoney(t);
    if (v === undefined) return `Enter an amount in rupees, like 1,250.50.`;
    if (k === "mrp" && v != null && v < 0) return "MRP cannot be below zero.";
    next[k] = v;
    return null;
  };
  let err: string | null = null;
  switch (c.field) {
    case "description": case "hsn": case "unit": case "batch": case "expiry": case "serial":
      next[c.field] = t || null;
      break;
    case "qty": {
      const v = parseQty(t);
      if (!v) err = "Enter a quantity, like 10 or 10 Nos.";
      else {
        next.qty = v.qty;
        if (v.unit && firstOf(columns, "unit") < 0) next.unit = v.unit;
      }
      break;
    }
    case "free_qty": {
      const v = parseQtyNumber(t);
      if (v === undefined || (v != null && v < 0)) err = "Enter a free quantity, like 2.";
      else next.free_qty = v;
      break;
    }
    case "rate": case "taxable": case "tax": case "amount": case "mrp":
      err = money(c.field);
      break;
    case "discount":
      if (t.includes("%")) {
        const v = parsePercent(t);
        if (v === undefined) err = "Enter a discount like 5% or an amount like 12.50.";
        else (next.discount_bp = v, next.discount = null);
      } else {
        const v = parseMoney(t);
        if (v === undefined) err = "Enter a discount like 5% or an amount like 12.50.";
        else (next.discount = v, next.discount_bp = null);
      }
      break;
    case "gst_rate": {
      const v = parsePercent(t);
      if (v === undefined) err = "Enter a GST rate from 0 to 100, like 18%.";
      else next.gst_rate_bp = v;
      break;
    }
    case "model": case "colour": case "size": case "extra": {
      const k = c.field === "extra" ? c.heading : c.field;
      if (t) next.extra[k] = t;
      else delete next.extra[k];
      break;
    }
  }
  return err ? { error: err } : { line: next };
}

/** Does the line have a value under this meaning (as a cell would show it)? */
function hasValue(l: Line, c: Column, columns: Column[]): boolean {
  return cellText(l, c, columns) !== "";
}

/** Add an amount typed into a second "Tax amount" column to the tax already on the line. */
function addTax(l: Line, text: string): Line | null {
  const v = parseMoney(text);
  if (v == null) return null;
  return { ...l, tax: (l.tax ?? 0) + v };
}

export type Remap = { lines: Line[]; columns: Column[]; notes: string[] };

/**
 * A person says column `index` means `to`. The column's values move from the old meaning to the
 * new one on every line, so what is on screen stays the same; the server only remembers the new
 * meaning for the supplier (it does not move values itself). When a value cannot move (another
 * column shares the old meaning, the new meaning already has a value, or the text is not a number
 * for a number field) it is left where it was and a note says which lines to look at.
 */
export function remapColumn(lines: Line[], columns: Column[], index: number, to: Field): Remap {
  const col = columns[index];
  if (!col || col.field === to) return { lines, columns, notes: [] };
  const from = col;
  const target: Column = { heading: col.heading, field: to, position: col.position };
  const newColumns = columns.map((c, i) => (i === index ? target : c));
  const shared = from.field !== "extra" && columns.some((c, i) => i !== index && c.field === from.field);
  const notes: string[] = [];
  if (shared) {
    const other = columns.find((c, i) => i !== index && c.field === from.field)!;
    notes.push(`"${col.heading}" shared its meaning with "${other.heading}", so its values could not be told apart. They stay under "${other.heading}"; type this column's values if they are needed.`);
    return { lines: lines.map((l) => renameUnsure(l, from, target)), columns: newColumns, notes };
  }
  const occupied = to !== "extra" && columns.some((c, i) => i !== index && c.field === to);
  const kept: number[] = [];
  const notNumber: number[] = [];
  const moved = lines.map((l) => {
    const text = from.field === "qty" ? qtyText(l.qty) : cellText(l, from, columns);
    if (!text) return renameUnsure(l, from, target);
    if (occupied && hasValue(l, target, newColumns) && to !== "tax") {
      kept.push(l.line_no);
      return l;
    }
    let next: Line | null;
    if (occupied && to === "tax") next = addTax(l, text);
    else {
      const r = setCell(l, target, text, newColumns);
      next = "line" in r ? r.line : null;
    }
    if (!next) {
      notNumber.push(l.line_no);
      return l;
    }
    // Clear the old meaning (keep the unit: it may come from its own column or the quantity).
    const cleared = setCell({ ...next, unit: next.unit }, from, "", columns);
    const out = "line" in cleared ? { ...cleared.line, unit: next.unit } : next;
    return renameUnsure({ ...out, unsure: [...new Set([...out.unsure, ...l.unsure.filter((u) => u === unsureKey(from))])] }, from, target);
  });
  if (kept.length) notes.push(`On line ${listNos(kept)} "${FIELD_LABEL[to]}" already had a value from another column, so "${col.heading}" was left as it was. Check ${kept.length === 1 ? "it" : "them"}.`);
  if (notNumber.length) notes.push(`On line ${listNos(notNumber)} the value under "${col.heading}" is not a ${FIELD_LABEL[to].toLowerCase()}, so it was not moved. Type ${notNumber.length === 1 ? "it" : "them"} again.`);
  return { lines: moved, columns: newColumns, notes };
}

function renameUnsure(l: Line, from: Column, to: Column): Line {
  const a = unsureKey(from);
  const b = unsureKey(to);
  if (a === b || !l.unsure.includes(a)) return l;
  return { ...l, unsure: [...new Set(l.unsure.map((u) => (u === a ? b : u)))] };
}

/** "1, 2 and 5". */
export function listNos(nos: number[]): string {
  if (nos.length <= 1) return nos.map(String).join("");
  return `${nos.slice(0, -1).join(", ")} and ${nos[nos.length - 1]}`;
}

/** The columns to show: the bill's own, or the usual ones when it had none. */
export function columnsToShow(columns: Column[]): Column[] {
  return columns.length ? columns : DEFAULT_COLUMNS;
}

export function emptyLine(lineNo: number): Line {
  return {
    line_no: lineNo, description: null, hsn: null, qty: null, unit: null, rate: null, discount_bp: null, discount: null, gst_rate_bp: null,
    taxable: null, tax: null, amount: null, stock_item: null, stock_item_source: null, ledger: null, batch: null, expiry: null, mrp: null,
    free_qty: null, serial: null, extra: {}, unsure: [],
  };
}

/** Lines numbered 1, 2, 3 ... again (after one is added or removed). */
export const renumber = (lines: Line[]) => lines.map((l, i) => (l.line_no === i + 1 ? l : { ...l, line_no: i + 1 }));

// ---------- totals ----------

export type Header = {
  kind: BillKind;
  supplier_name: string | null; supplier_gstin: string | null; supplier_ledger: string | null;
  buyer_gstin: string | null; bill_no: string | null; bill_date: string | null; irn: string | null;
  taxable: number | null; cgst: number | null; sgst: number | null; igst: number | null; cess: number | null;
  other_charges: number | null; round_off: number | null; total: number | null;
  godown: string | null; notes: string | null;
  /** The company (its business ID). */
  workspace_id: string | null;
};
export const HEADER_KEYS = [
  "kind", "supplier_name", "supplier_gstin", "supplier_ledger", "buyer_gstin", "bill_no", "bill_date", "irn",
  "taxable", "cgst", "sgst", "igst", "cess", "other_charges", "round_off", "total", "godown", "notes", "workspace_id",
] as const satisfies readonly (keyof Header)[];
export const MONEY_KEYS = ["taxable", "cgst", "sgst", "igst", "cess", "other_charges", "round_off", "total"] as const;
export type MoneyKey = (typeof MONEY_KEYS)[number];

export const MONEY_LABEL: Record<MoneyKey, string> = {
  taxable: "Taxable value", cgst: "CGST", sgst: "SGST", igst: "IGST", cess: "Cess", other_charges: "Other charges", round_off: "Round off", total: "Bill total",
};

export function headerOf(b: Bill): Header {
  const h = {} as Record<string, unknown>;
  for (const k of HEADER_KEYS) h[k] = k === "workspace_id" ? b.company?.id ?? null : (b as unknown as Record<string, unknown>)[k] ?? null;
  return h as Header;
}

/** What the lines add up to (null when no line has the value). */
export function lineSum(lines: Line[], k: "taxable" | "tax" | "amount"): number | null {
  const vals = lines.map((l) => l[k]).filter((v): v is number => v != null);
  return vals.length ? vals.reduce((a, b) => a + b, 0) : null;
}

/** Taxable value + taxes + charges + round off: what the total should be. Null without a taxable value. */
export function expectedTotal(h: Pick<Header, MoneyKey>): number | null {
  if (h.taxable == null) return null;
  return h.taxable + (h.cgst ?? 0) + (h.sgst ?? 0) + (h.igst ?? 0) + (h.cess ?? 0) + (h.other_charges ?? 0) + (h.round_off ?? 0);
}

/** Within a rupee (printed bills round), as the server checks. */
export const TOLERANCE_PAISE = 100;
export const closeEnough = (a: number | null, b: number | null) => a == null || b == null || Math.abs(a - b) <= TOLERANCE_PAISE;

// ---------- checks ----------

export function splitChecks(checks: Check[]): { blocks: Check[]; warns: Check[] } {
  return { blocks: checks.filter((c) => c.level === "block"), warns: checks.filter((c) => c.level === "warn") };
}

/** The worst check that names each line. */
export function lineFlags(checks: Check[]): Map<number, "block" | "warn"> {
  const out = new Map<number, "block" | "warn">();
  for (const c of checks) {
    if (c.code === "unsure") continue; // shown on the cells themselves
    for (const n of c.lines ?? []) if (out.get(n) !== "block") out.set(n, c.level);
  }
  return out;
}

/** "Mark ready": what stops it, from the server's checks and the "I checked" tick. */
export function readyState(b: Pick<Bill, "status" | "checks" | "checked" | "can">, ticked: boolean, dirty: boolean): { ok: boolean; why: string | null } {
  if (!b.can.ready) return { ok: false, why: null };
  if (dirty) return { ok: false, why: "Save your changes first." };
  const { blocks, warns } = splitChecks(b.checks);
  if (blocks.length) return { ok: false, why: `Fix ${blocks.length === 1 ? "the item" : `the ${blocks.length} items`} in red first.` };
  if (warns.length && !ticked && !b.checked) return { ok: false, why: "Tick \"I checked this bill\" after checking the amber items against the pages." };
  return { ok: true, why: null };
}

// ---------- QR ----------

const QR_KEYS: Partial<Record<keyof Header, string>> = { supplier_gstin: "SellerGstin", buyer_gstin: "BuyerGstin", bill_no: "DocNo", bill_date: "DocDt", irn: "Irn" };
const normQr = (k: keyof Header, v: string) => {
  const t = v.trim().toUpperCase().replace(/\s+/g, "");
  if (k === "bill_date") {
    const m = /^(\d{2})\/(\d{2})\/(\d{4})$/.exec(t);
    return m ? `${m[3]}-${m[2]}-${m[1]}` : t;
  }
  return t;
};

/** Is this field's value the one the bill's QR code gives (so it shows "Read from QR")? */
export function fromQr(b: Pick<Bill, "from_qr" | "qr">, k: keyof Header, value: string | null): boolean {
  const key = QR_KEYS[k];
  if (!b.from_qr || !b.qr || !key || !value) return false;
  const q = b.qr[key];
  if (typeof q !== "string" && typeof q !== "number") return false;
  return normQr(k, String(q)) === normQr(k, value);
}

// ---------- what is sent ----------

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** A line as the server takes it (its own fields only). */
export function lineBody(l: Line): Record<string, unknown> {
  const { stock_item_source: _s, ...rest } = l;
  return rest;
}

/**
 * The PATCH body: only what changed, with the version. Lines and columns go whole when changed.
 * Null when nothing changed.
 */
export function patchBody(b: Bill, h: Header, lines: Line[], columns: Column[]): Record<string, unknown> | null {
  const out: Record<string, unknown> = {};
  const was = headerOf(b);
  for (const k of HEADER_KEYS) if (!same(was[k], h[k])) out[k] = h[k];
  const linesChanged = !same(b.lines.map(lineBody), lines.map(lineBody));
  if (linesChanged) out.lines = lines.map(lineBody);
  if (!same(b.columns.map(({ heading, field }) => ({ heading, field })), columns.map(({ heading, field }) => ({ heading, field })))) {
    out.columns = columns.map(({ heading, field }) => ({ heading, field }));
    // The server does not move values between meanings: the lines go too, as they are on screen.
    out.lines = lines.map(lineBody);
  }
  if (!Object.keys(out).length) return null;
  return { ...out, version: b.version };
}

/** "Bill INV/42 from Sharma Traders" or what is known so far. */
export function billTitle(b: Pick<Bill, "bill_no" | "supplier_name" | "supplier_ledger" | "status">): string {
  const who = b.supplier_ledger ?? b.supplier_name;
  if (b.bill_no && who) return `Bill ${b.bill_no} · ${who}`;
  if (b.bill_no) return `Bill ${b.bill_no}`;
  if (who) return `Bill from ${who}`;
  return b.status === "reading" ? "Bill being read" : "Supplier bill";
}

// ---------- errors ----------

/** A failed call on a bill, in plain words. `conflict` says the screen should offer a reload. */
export function explain(err: unknown): { text: string; reload: boolean } {
  const e = (err ?? {}) as Partial<BridgeError> & { message?: string };
  if (e.code === "network") return { text: "Vahikosha cannot be reached. Check the connection and try again. Nothing was lost on this screen.", reload: false };
  if (e.code === "not_signed_in") return { text: "Please sign in again.", reload: false };
  if (e.code === "reading") return { text: "This bill is being read right now. Wait for the reading to finish, then make your changes.", reload: true };
  if (e.code === "conflict" || (e.status === 409 && !e.code)) {
    return { text: "Someone else changed this bill while you had it open. Reload to see the latest; your unsaved changes on this screen will be lost.", reload: true };
  }
  if (e.code === "not_editable" || e.code === "wrong_status") return { text: sentence(e.message || "This bill cannot be changed now."), reload: true };
  if (e.code === "owner_only") return { text: "Only the Owner can change this.", reload: false };
  if (e.status === 403) return { text: sentence(e.message && !/^forbidden$/i.test(e.message) ? e.message : "Your role cannot do this."), reload: false };
  if (e.status === 404) return { text: "This bill was not found, or your role cannot see it.", reload: false };
  return { text: sentence(e.message || "Something went wrong. Try again."), reload: false };
}
