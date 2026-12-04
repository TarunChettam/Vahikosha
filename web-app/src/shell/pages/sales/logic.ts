// Sales rules that are not about how things look: reading quantities and rates as typed,
// grouping an order's lines by company, estimating totals, and turning the form into the
// request the server takes. Kept free of React so it can be tested and reused by the phone's
// offline outbox later.

import type { GstMode } from "../products/prices";
import type { ApprovalReason, Doc, DocStatus, Kind, Progress } from "./types";

// ---------- names ----------

export const KIND: Record<Kind, { one: string; many: string; icon: "sales-order" | "quotation" | "note" | "back" }> = {
  enquiry: { one: "Enquiry", many: "Enquiries", icon: "note" },
  quotation: { one: "Quotation", many: "Quotations", icon: "quotation" },
  order: { one: "Order", many: "Orders", icon: "sales-order" },
  return: { one: "Return", many: "Returns", icon: "back" },
};

type Tone = "neutral" | "success" | "warning" | "danger" | "info";

export const STATUS: Record<DocStatus, [string, Tone]> = {
  draft: ["Draft", "neutral"],
  open: ["Open", "info"],
  quoted: ["Quotation made", "success"],
  lost: ["Lost", "neutral"],
  sent: ["Sent", "info"],
  accepted: ["Order made", "success"],
  submitted: ["Submitted", "info"],
  waiting_approval: ["Waiting for approval", "warning"],
  confirmed: ["Confirmed", "success"],
  received: ["Goods received", "info"],
  closed: ["Closed", "neutral"],
  cancelled: ["Cancelled", "neutral"],
};

export const PROGRESS: Record<Progress, [string, Tone]> = {
  not_invoiced: ["Tally invoice not made yet", "neutral"],
  partly_invoiced: ["Partly invoiced", "info"],
  invoiced: ["Invoiced", "success"],
};

/** The statuses a kind can be in, for the list's filter. */
export const STATUSES_OF: Record<Kind, DocStatus[]> = {
  enquiry: ["open", "quoted", "lost", "cancelled"],
  quotation: ["draft", "sent", "accepted", "cancelled"],
  order: ["draft", "waiting_approval", "confirmed", "closed", "cancelled"],
  return: ["draft", "submitted", "received", "closed", "cancelled"],
};

export const SOURCE_LABEL: Record<string, string> = {
  party: "Party's own price",
  party_list: "Party's price list",
  group_list: "Party group's price list",
  default_list: "Default price list",
};

const HISTORY_LABEL: Record<string, string> = {
  "sales.doc_created": "Made",
  "sales.doc_changed": "Changed",
  "sales.doc_submitted": "Sent on",
  "sales.doc_approved": "Approved",
  "sales.doc_converted": "Converted",
  "sales.doc_revised": "Revised",
  "sales.doc_lost": "Marked lost",
  "sales.doc_cancelled": "Cancelled",
  "sales.doc_received": "Goods received",
  "sales.doc_closed": "Closed",
  "sales.invoice_linked": "Tally invoice linked",
  "sales.invoice_unlinked": "Tally invoice unlinked",
  "sales.invoice_rejected": "Suggested invoice marked not this one",
};

/** One history row as a sentence head, e.g. "Sent on: Waiting for approval". */
export function historyText(action: string, detail: Record<string, unknown> | null): string {
  const d = detail ?? {};
  if (action === "sales.doc_submitted" && d.status === "waiting_approval") return "Sent for approval";
  const head = HISTORY_LABEL[action] ?? action.replace(/^sales\./, "").replace(/_/g, " ");
  const bits: string[] = [];
  if (action === "sales.doc_submitted" && typeof d.status === "string") bits.push(STATUS[d.status as DocStatus]?.[0] ?? d.status);
  if (typeof d.label === "string") bits.push(d.label);
  if (typeof d.from === "string") bits.push(`from ${d.from}`);
  if (typeof d.revises === "string") bits.push(`revises ${d.revises}`);
  if (typeof d.reason === "string" && d.reason) bits.push(d.reason);
  if (typeof d.note === "string" && d.note) bits.push(d.note);
  if (typeof d.prices_changed === "number" && d.prices_changed > 0) bits.push(`${d.prices_changed} price${d.prices_changed === 1 ? "" : "s"} changed`);
  return bits.length ? `${head}: ${bits.join(" · ")}` : head;
}

/** The words of an approval reason, whichever shape the server sent. */
export function reasonText(r: ApprovalReason): string {
  return typeof r === "string" ? r : r.text;
}

// ---------- reading what people type ----------

/** A quantity as typed ("2.5", "1,200") -> thousandths, or null when not a valid quantity above zero. */
export function parseQty(s: string): number | null {
  const t = s.replace(/[,\s]/g, "");
  if (!/^\d{1,12}(\.\d{1,3})?$/.test(t)) return null;
  const [w, f = ""] = t.split(".");
  const n = Number(w) * 1000 + Number((f + "000").slice(0, 3));
  return n > 0 && n <= 1_000_000_000_000 ? n : null;
}

/** Thousandths -> what goes back in a quantity box ("2.5"). */
export function qtyText(thousandths: number): string {
  const w = Math.trunc(thousandths / 1000);
  const f = Math.abs(thousandths % 1000);
  return f ? `${w}.${String(f).padStart(3, "0").replace(/0+$/, "")}` : String(w);
}

/** Paise -> what goes in a rate box ("1650.5" stays "1650.50"). */
export function rateText(paise: number): string {
  return `${Math.trunc(paise / 100)}.${String(Math.abs(paise % 100)).padStart(2, "0")}`;
}

/** A percentage as typed ("2.5") -> basis points, or null. */
export function parsePercent(s: string): number | null {
  const t = s.replace(/[%\s]/g, "");
  if (!/^\d{1,3}(\.\d{1,2})?$/.test(t)) return null;
  const [w, f = ""] = t.split(".");
  const bp = Number(w) * 100 + Number((f + "00").slice(0, 2));
  return bp >= 1 && bp <= 10_000 ? bp : null;
}

// ---------- money, worked out the way the server does ----------

/** Half away from zero, on integers (the server's div_round). */
function divRound(a: bigint, b: bigint): bigint {
  return a >= 0n ? (2n * a + b) / (2n * b) : -((-2n * a + b) / (2n * b));
}

/** The rate before GST, when the rate is given with GST. */
export function beforeGst(rate: number, mode: GstMode, gstBp: number | null): number {
  if (mode !== "with" || gstBp == null) return rate;
  return Number(divRound(BigInt(rate) * 10_000n, 10_000n + BigInt(gstBp)));
}

/** One line: amount before GST (after discount) and its GST, in paise. Same sums as the server. */
export function lineMoney(rate: number, mode: GstMode, gstBp: number | null, qty: number, discountBp = 0): { before: number; gst: number } {
  const b = BigInt(beforeGst(rate, mode, gstBp));
  const before = Number(divRound(b * BigInt(qty) * BigInt(10_000 - discountBp), 1000n * 10_000n));
  const gst = gstBp == null ? 0 : Number(divRound(BigInt(before) * BigInt(gstBp), 10_000n));
  return { before, gst };
}

export type TotalsT = { before_gst: number; gst: number; with_gst: number };

export function sumTotals(rows: { before: number; gst: number }[]): TotalsT {
  const before_gst = rows.reduce((s, r) => s + r.before, 0);
  const gst = rows.reduce((s, r) => s + r.gst, 0);
  return { before_gst, gst, with_gst: before_gst + gst };
}

// ---------- the form ----------

export type DraftProduct = { id: string; name: string; unit: string | null };

/** One line as the form holds it. `rate` is empty while the list price applies. */
export type DraftLine = {
  key: string;
  /** The saved line's ID when editing, so the server keeps its price history. */
  line_id?: string;
  company_id: string;
  product: DraftProduct | null;
  qty: string;
  rate: string;
  reason: string;
  note: string;
};

export type DraftParty = { id: string; name: string };

/** The whole form. Plain data, so it can be kept and sent later (the phone's offline outbox). */
export type Draft = {
  id: string;
  kind: Kind;
  doc_date: string;
  valid_until: string;
  follow_up_on: string;
  notes: string;
  return_reason: string;
  /** The party in each company, by company ID. */
  parties: Record<string, DraftParty | null>;
  /** Returns: the Tally invoice the goods came on, by company ID. */
  invoices: Record<string, string>;
  lines: DraftLine[];
  version: number | null;
};

/** What the form knows about one line's price from the server's quote. */
export type LineQuote = { list_rate_paise: number | null; gst_mode: GstMode; gst_rate_bp: number | null; discount_bp: number; sees_prices: boolean };

export type DraftPart = { company_id: string; party: DraftParty | null; lines: DraftLine[] };

/** Lines grouped by company, companies in the order their first line appears; a company with a
 *  party and no lines yet (an enquiry, or a party picked first) is kept too. */
export function groupByCompany(d: Pick<Draft, "lines" | "parties">, anchor: string): DraftPart[] {
  const order: string[] = [];
  for (const l of d.lines) if (!order.includes(l.company_id)) order.push(l.company_id);
  for (const c of Object.keys(d.parties)) if (d.parties[c] && !order.includes(c)) order.push(c);
  if (!order.length) order.push(anchor);
  return order.map((c) => ({ company_id: c, party: d.parties[c] ?? null, lines: d.lines.filter((l) => l.company_id === c) }));
}

/** Is the typed rate different from the list price (so it stays on this order only)? */
export function priceChanged(l: Pick<DraftLine, "rate">, q: LineQuote | null | undefined, toPaise: (s: string) => number | null): boolean {
  if (!l.rate.trim()) return false;
  const r = toPaise(l.rate);
  return r != null && r !== (q?.list_rate_paise ?? null);
}

/** The discount a line gets. A rate typed by hand that differs from the list (or scheme) rate is
 *  final: the scheme's discount is not taken off it again (the server does the same). */
export function lineDiscount(l: Pick<DraftLine, "rate">, q: LineQuote, toPaise: (s: string) => number | null): number {
  return priceChanged(l, q, toPaise) ? 0 : q.discount_bp;
}

/** Why an order waits, as a short heading per kind (the full sentence comes from the server). */
export const REASON_KIND: Record<string, string> = {
  credit_limit: "Over the credit limit",
  overdue: "Bill overdue",
  phone_price: "Price list changed since the phone's copy",
  mrp: "Priced above MRP",
  quotation_expired: "Quotation expired",
  backdated: "Written on the phone N days before it reached the server",
  other: "Needs approval",
};

/** "Replaced by -R1": a revised quotation's chip; null when it is not replaced. */
export function replacedLabel(replacedBy: string | null | undefined, label: string | null | undefined): string | null {
  if (!replacedBy) return null;
  const rev = label?.match(/-R\d+$/)?.[0];
  return rev ? `Replaced by ${rev}` : label ? `Replaced by ${label}` : "Replaced";
}

/** Estimated totals of the form from the quotes it has. Lines without a quote or price are left out. */
export function draftTotals(lines: DraftLine[], quotes: Record<string, LineQuote | null | undefined>, toPaise: (s: string) => number | null): TotalsT & { missing: number } {
  const rows: { before: number; gst: number }[] = [];
  let missing = 0;
  for (const l of lines) {
    const q = quotes[l.key];
    const n = parseQty(l.qty);
    const typed = l.rate.trim() ? toPaise(l.rate) : null;
    const rate = typed ?? q?.list_rate_paise ?? null;
    if (!q || !q.sees_prices || n == null || rate == null) {
      missing++;
      continue;
    }
    rows.push(lineMoney(rate, q.gst_mode, q.gst_rate_bp, n, lineDiscount(l, q, toPaise)));
  }
  return { ...sumTotals(rows), missing };
}

/** Problems that stop the form being saved, in words for the person. */
export function draftProblems(d: Draft, anchor: string, companyName: (id: string) => string, toPaise: (s: string) => number | null): string[] {
  const out: string[] = [];
  const parts = groupByCompany(d, anchor);
  if (parts.every((p) => !p.party)) out.push("Choose the party.");
  for (const p of parts) {
    if (!p.party && p.lines.length) out.push(`Choose the party in ${companyName(p.company_id)}.`);
  }
  if (d.kind !== "enquiry" && !d.lines.some((l) => l.product)) out.push("Add at least one product.");
  d.lines.forEach((l, i) => {
    if (!l.product) return;
    if (parseQty(l.qty) == null) out.push(`Line ${i + 1}: enter a quantity above zero.`);
    if (l.rate.trim() && toPaise(l.rate) == null) out.push(`Line ${i + 1}: the rate is not a valid amount.`);
  });
  if (d.valid_until && d.doc_date && d.valid_until < d.doc_date) out.push("Valid until is before the date.");
  return out;
}

/** The request body for POST /sales/docs (or PATCH with version). Rates are sent only when the
 *  person changed them and may see prices; otherwise the server prices the line itself. */
export function draftToInput(d: Draft, anchor: string, quotes: Record<string, LineQuote | null | undefined>, toPaise: (s: string) => number | null, submit: boolean) {
  const parts = groupByCompany(d, anchor)
    .filter((p) => p.party)
    .map((p) => ({
      workspace_id: p.company_id,
      party_id: p.party!.id,
      invoice_guid: d.kind === "return" ? d.invoices[p.company_id] || null : null,
      lines: p.lines
        .filter((l) => l.product)
        .map((l) => {
          const q = quotes[l.key];
          const changed = !!q?.sees_prices && priceChanged(l, q, toPaise);
          return {
            ...(l.line_id ? { line_id: l.line_id } : {}),
            product_id: l.product!.id,
            qty: parseQty(l.qty) ?? 0,
            ...(changed ? { rate_paise: toPaise(l.rate), gst_mode: q!.gst_mode, price_reason: l.reason.trim() || null } : {}),
            note: l.note.trim() || null,
          };
        }),
    }));
  return {
    id: d.version == null ? d.id : undefined,
    kind: d.kind,
    doc_date: d.doc_date || null,
    valid_until: d.kind === "quotation" ? d.valid_until || null : null,
    follow_up_on: d.follow_up_on || null,
    notes: d.notes.trim() || "",
    return_reason: d.kind === "return" ? d.return_reason.trim() || "" : null,
    parts,
    submit,
    ...(d.version != null ? { version: d.version } : {}),
  };
}

let seq = 0;
export function lineKey() {
  seq += 1;
  return `l${Date.now().toString(36)}${seq}`;
}

/** A new ID made here, so a save sent twice (a slow network) makes one document. */
export function newDocId(): string {
  const c = globalThis.crypto as Crypto | undefined;
  if (c?.randomUUID) return c.randomUUID();
  return `d${Date.now().toString(36)}${Math.random().toString(36).slice(2, 12)}`;
}

export function emptyDraft(kind: Kind, today: string): Draft {
  return { id: newDocId(), kind, doc_date: today, valid_until: "", follow_up_on: "", notes: "", return_reason: "", parties: {}, invoices: {}, lines: [], version: null };
}

/** A saved draft back into the form, keeping changed prices and their reasons. */
export function docToDraft(doc: Doc): Draft {
  const parties: Draft["parties"] = {};
  const invoices: Draft["invoices"] = {};
  const lines: DraftLine[] = [];
  for (const p of doc.parts) {
    const cid = p.company.id;
    parties[cid] = p.party;
    if (p.invoice_guid) invoices[cid] = p.invoice_guid;
    for (const l of p.lines) {
      lines.push({
        key: lineKey(),
        line_id: l.id,
        company_id: cid,
        product: { id: l.product.id, name: l.product.name, unit: l.unit },
        qty: qtyText(l.qty),
        rate: l.price_changed && l.rate_paise != null ? rateText(l.rate_paise) : "",
        reason: l.price_reason ?? "",
        note: l.note ?? "",
      });
    }
  }
  return {
    id: doc.id, kind: doc.kind, doc_date: doc.doc_date, valid_until: doc.valid_until ?? "", follow_up_on: doc.follow_up_on ?? "",
    notes: doc.notes ?? "", return_reason: doc.return_reason ?? "", parties, invoices, lines, version: doc.version,
  };
}

/** Is a save error about the document's date (too far back or ahead)? It is then shown at the date. */
export function isDateError(code: string | undefined, message: string): boolean {
  return code === "sales_backdate" || /\bdate\b.*\b(back|ahead)\b/i.test(message);
}

/** Short stock never blocks: a line asks for more than the free stock -> it stays pending. */
export function shortBy(qty: number | null, free: number | null | undefined): number {
  if (qty == null || free == null) return 0;
  return Math.max(0, qty - Math.max(0, free));
}
