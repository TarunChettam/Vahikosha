// Orders and return requests with no signal: the server's pack (GET /sales/offline-pack) and the
// sums the phone does with it. Prices, schemes and free quantities are worked out the same way as
// the server (sales.rs: compute, best_scheme, price_line); the server works them out again when
// the document arrives, and an offline line whose rate differs from the server's waits for
// approval. Kept free of React and IndexedDB so it can be tested.

import type { GstMode } from "../shell/pages/products/prices";
import type { Freshness } from "../shell/pages/Tally";
import { Draft, DraftLine, groupByCompany, lineMoney, parseQty, sumTotals, TotalsT } from "../shell/pages/sales/logic";
import { indiaDate, OutboxItem } from "./outbox";

export type PackPrice = { price_paise: number; gst_mode: GstMode };
export type PackInvoice = {
  guid: string; number: string | null; date: string; voucher_type: string; amount_paise: number | null;
  items: { item: string; qty: number; unit: string | null; rate_paise: number | null; amount_paise: number | null }[];
};
export type PackParty = {
  id: string; name: string; phone: string | null;
  invoices: PackInvoice[];
  /** The same party in the pack's other companies. */
  linked: { company_id: string; party_id: string; name: string }[];
  // Only when the person sees prices in this company:
  group_id?: string | null; lists?: string[]; own_prices?: Record<string, PackPrice>;
};
export type PackProduct = {
  id: string; name: string; unit: string | null; gst_rate_bp: number | null; mrp_paise: number | null; brand: string | null;
  pack_size: string | null; barcode: string | null; tally_item: string | null; other_names: string[];
  free_stock: { tally_qty: number | null; on_orders_qty: number; free_qty: number | null };
};
export type PackScheme = {
  id: string; party_id: string | null; group_id: string | null; product_id: string | null; kind: "slab" | "discount" | "free";
  min_qty: number; rate_paise: number | null; gst_mode: GstMode | null; discount_bp: number | null; buy_qty: number | null; free_qty: number | null;
  valid_from: string | null; valid_to: string | null; text: string;
};
export type PackCompany = {
  id: string; name: string; sees_prices: boolean; sees_products: boolean; freshness: Freshness;
  parties: PackParty[]; products: PackProduct[];
  lists?: { id: string; name: string; gst_mode: GstMode; is_default: boolean; prices: Record<string, PackPrice> }[];
  schemes?: PackScheme[];
};
export type SalesPack = {
  made_at: number; today: string; organisation_id: string; user_id: string; invoice_days: number; companies: PackCompany[];
  /** Added on the phone: the company the pack was fetched through. */
  workspace_id: string;
};

// ---------- the pack's age ----------

/** After this long the phone warns that prices and stock may have changed. */
export const PACK_STALE_MS = 24 * 3600_000;

export function packAge(madeAt: number, now: number): { text: string; stale: boolean } {
  const mins = Math.max(0, Math.floor((now - madeAt) / 60_000));
  const text = mins < 1 ? "just now" : mins < 60 ? `${mins} min ago` : mins < 48 * 60 ? `${Math.floor(mins / 60)} h ago` : `${Math.floor(mins / 1440)} days ago`;
  return { text, stale: now - madeAt > PACK_STALE_MS };
}

// ---------- money, the server's way ----------

function divRound(a: bigint, b: bigint): bigint {
  return a >= 0n ? (2n * a + b) / (2n * b) : -((-2n * a + b) / (2n * b));
}

/** prices::both_sides: the same price before and with GST (null when the GST rate is not known). */
export function bothSides(price: number, mode: GstMode, gst: number | null): [number | null, number | null] {
  if (mode === "with") return gst == null ? [null, price] : [Number(divRound(BigInt(price) * 10_000n, 10_000n + BigInt(gst))), price];
  return gst == null ? [price, null] : [price, Number(divRound(BigInt(price) * (10_000n + BigInt(gst)), 10_000n))];
}

const beforeOf = (price: number, mode: GstMode, gst: number | null) => bothSides(price, mode, gst)[0] ?? price;

// ---------- the price a party pays ----------

export type Resolved = PackPrice & { from: "party" | "list"; list_name: string | null };

/** prices::resolve: the party's own price, then its lists in order (own, group, default). */
export function resolvePrice(co: PackCompany, party: PackParty, productId: string): Resolved | null {
  if (!co.sees_prices) return null;
  const own = party.own_prices?.[productId];
  if (own) return { ...own, from: "party", list_name: null };
  for (const id of party.lists ?? []) {
    const l = co.lists?.find((x) => x.id === id);
    const p = l?.prices[productId];
    if (l && p) return { ...p, from: "list", list_name: l.name };
  }
  return null;
}

// ---------- schemes ----------

/** sales::applicable_schemes: the party's own and its group's schemes for this product, quantity and day. */
export function applicableSchemes(co: PackCompany, party: PackParty, productId: string, qty: number, day: string): PackScheme[] {
  return (co.schemes ?? []).filter(
    (s) =>
      (s.party_id === party.id || (s.group_id != null && s.group_id === (party.group_id ?? null))) &&
      (s.product_id == null || s.product_id === productId) &&
      qty >= s.min_qty &&
      (s.valid_from == null || s.valid_from <= day) &&
      (s.valid_to == null || s.valid_to >= day),
  );
}

export function freeFor(s: PackScheme, qty: number): number {
  return s.kind === "free" && s.buy_qty && s.buy_qty > 0 && s.free_qty != null ? Math.floor(qty / s.buy_qty) * s.free_qty : 0;
}

/** Scheme::effective, scaled by a million (exact, with BigInt). */
export function effective(s: PackScheme, listBefore: number | null, gst: number | null, qty: number): bigint | null {
  if (s.kind === "slab") return s.rate_paise == null ? null : BigInt(beforeOf(s.rate_paise, s.gst_mode ?? "before", gst)) * 1_000_000n;
  if (listBefore == null) return null;
  if (s.kind === "discount") return BigInt(listBefore) * BigInt(10_000 - (s.discount_bp ?? 0)) * 100n;
  if (s.kind === "free") {
    const f = freeFor(s, qty);
    return (BigInt(listBefore) * 1_000_000n * BigInt(qty)) / BigInt(Math.max(qty + f, 1));
  }
  return null;
}

/** sales::best_scheme: the lowest effective price below the list price; the party's own wins a tie. */
export function bestScheme(schemes: PackScheme[], listBefore: number | null, gst: number | null, qty: number): number | null {
  const cap = listBefore == null ? null : BigInt(listBefore) * 1_000_000n;
  let best: { i: number; e: bigint; group: boolean } | null = null;
  schemes.forEach((s, i) => {
    const e = effective(s, listBefore, gst, qty);
    if (e == null || (cap != null && e >= cap)) return;
    const group = s.party_id == null;
    if (!best || e < best.e || (e === best.e && !group && best.group)) best = { i, e, group };
  });
  return best ? (best as { i: number }).i : null;
}

// ---------- one line ----------

export type OfflineQuote = {
  sees_prices: boolean;
  /** The rate the list (or a slab scheme) gives, in `gst_mode`; null when there is none on the phone. */
  list_rate_paise: number | null;
  gst_mode: GstMode;
  gst_rate_bp: number | null;
  discount_bp: number;
  free_qty: number;
  scheme: PackScheme | null;
  price_from: string | null;
  mrp_paise: number | null;
};

/** sales::compute for a line, from the pack. */
export function quoteLine(co: PackCompany, party: PackParty, product: PackProduct, qty: number, day: string): OfflineQuote {
  const gst = product.gst_rate_bp;
  const base: OfflineQuote = { sees_prices: co.sees_prices, list_rate_paise: null, gst_mode: "before", gst_rate_bp: gst, discount_bp: 0, free_qty: 0, scheme: null, price_from: null, mrp_paise: product.mrp_paise };
  if (!co.sees_prices) return base;
  const r = resolvePrice(co, party, product.id);
  const out: OfflineQuote = { ...base, list_rate_paise: r?.price_paise ?? null, gst_mode: r?.gst_mode ?? "before", price_from: r ? (r.from === "party" ? "Their own price" : r.list_name) : null };
  const listBefore = r ? beforeOf(r.price_paise, r.gst_mode, gst) : null;
  const schemes = applicableSchemes(co, party, product.id, qty, day);
  const i = bestScheme(schemes, listBefore, gst, qty);
  if (i != null) {
    const s = schemes[i]!;
    out.scheme = s;
    if (s.kind === "slab") {
      out.list_rate_paise = s.rate_paise;
      out.gst_mode = s.gst_mode ?? "before";
    } else if (s.kind === "discount") out.discount_bp = s.discount_bp ?? 0;
    else out.free_qty = freeFor(s, qty);
  }
  return out;
}

/** prices::mrp_problem, roughly: is the rate with GST above the MRP? Online this is refused;
 *  offline the order is kept and waits for approval, so the phone only warns. */
export function aboveMrp(rate: number, mode: GstMode, gst: number | null, mrp: number | null): boolean {
  if (mrp == null) return false;
  const withGst = bothSides(rate, mode, gst)[1];
  return withGst != null && withGst > mrp;
}

// ---------- the form ----------

export function findCompany(pack: SalesPack, id: string) {
  return pack.companies.find((c) => c.id === id);
}

/** Quotes for every line of a form, by line key (null when the party or product is missing). */
export function draftQuotes(pack: SalesPack, d: Draft): Record<string, OfflineQuote | null> {
  const out: Record<string, OfflineQuote | null> = {};
  for (const l of d.lines) {
    const co = findCompany(pack, l.company_id);
    const party = d.parties[l.company_id];
    const pp = co && party ? co.parties.find((p) => p.id === party.id) : undefined;
    const pr = co && l.product ? co.products.find((p) => p.id === l.product!.id) : undefined;
    const n = parseQty(l.qty);
    out[l.key] = co && pp && pr && n != null ? quoteLine(co, pp, pr, n, d.doc_date || pack.today) : null;
  }
  return out;
}

/** The rate a line goes with: what the person typed, else the phone's list price. */
export function lineRate(l: Pick<DraftLine, "rate">, q: OfflineQuote | null, toPaise: (s: string) => number | null): number | null {
  const typed = l.rate.trim() ? toPaise(l.rate) : null;
  return typed ?? q?.list_rate_paise ?? null;
}

/** Did the person type a rate other than the list (or slab) rate? Then that rate is final: the
 *  scheme's discount does not come off it (its free quantity still applies), as on the server. */
export function typedRate(l: Pick<DraftLine, "rate">, q: OfflineQuote | null, toPaise: (s: string) => number | null): boolean {
  if (!l.rate.trim()) return false;
  const r = toPaise(l.rate);
  return r != null && r !== (q?.list_rate_paise ?? null);
}

/** The discount a line gets: the scheme's, unless the rate was typed by hand. */
export function lineDiscount(l: Pick<DraftLine, "rate">, q: OfflineQuote | null, toPaise: (s: string) => number | null): number {
  return !q || typedRate(l, q, toPaise) ? 0 : q.discount_bp;
}

export function offlineTotals(d: Draft, quotes: Record<string, OfflineQuote | null>, toPaise: (s: string) => number | null): TotalsT & { missing: number } {
  const rows: { before: number; gst: number }[] = [];
  let missing = 0;
  for (const l of d.lines) {
    const q = quotes[l.key] ?? null;
    const n = parseQty(l.qty);
    const rate = lineRate(l, q, toPaise);
    if (!q || !q.sees_prices || n == null || rate == null) {
      missing++;
      continue;
    }
    rows.push(lineMoney(rate, q.gst_mode, q.gst_rate_bp, n, lineDiscount(l, q, toPaise)));
  }
  return { ...sumTotals(rows), missing };
}

/** Problems that stop an offline form being saved. */
export function offlineProblems(pack: SalesPack, d: Draft, toPaise: (s: string) => number | null): string[] {
  const out: string[] = [];
  const parts = groupByCompany(d, pack.workspace_id);
  if (parts.every((p) => !p.party)) out.push("Choose the party.");
  for (const p of parts) {
    const co = findCompany(pack, p.company_id);
    if (!co) out.push("A company on this form is not in the phone's copy any more.");
    else if (!p.party && p.lines.length) out.push(`Choose the party in ${co.name}.`);
  }
  if (!d.lines.some((l) => l.product)) out.push("Add at least one product.");
  d.lines.forEach((l, i) => {
    if (!l.product) return;
    if (parseQty(l.qty) == null) out.push(`Line ${i + 1}: enter a quantity above zero.`);
    if (l.rate.trim() && toPaise(l.rate) == null) out.push(`Line ${i + 1}: the rate is not a valid amount.`);
  });
  return out;
}

/** The request body for POST /sales/docs, sent later with offline:true. Every line the person
 *  can price carries the rate it goes with and `phone_list_rate_paise`, the rate the phone's copy
 *  gave before any change. The server then tells a deliberate change (kept, no approval) from a
 *  price list that changed since the copy was saved (kept, the order waits for approval). A typed
 *  rate is final: no scheme discount on top. Without prices.view the server prices the line. */
export function offlineInput(pack: SalesPack, d: Draft, toPaise: (s: string) => number | null) {
  const quotes = draftQuotes(pack, d);
  // A company with a party and no products (the party picked first, products added elsewhere) is
  // left out: the server refuses an order part with no lines.
  const parts = groupByCompany(d, pack.workspace_id)
    .filter((p) => p.party && p.lines.some((l) => l.product))
    .map((p) => ({
      workspace_id: p.company_id,
      party_id: p.party!.id,
      invoice_guid: d.kind === "return" ? d.invoices[p.company_id] || null : null,
      lines: p.lines
        .filter((l) => l.product)
        .map((l) => {
          const q = quotes[l.key] ?? null;
          const rate = q?.sees_prices ? lineRate(l, q, toPaise) : null;
          const typed = rate != null && typedRate(l, q, toPaise);
          const discount = rate != null ? lineDiscount(l, q, toPaise) : 0;
          return {
            product_id: l.product!.id,
            qty: parseQty(l.qty) ?? 0,
            ...(rate != null ? { rate_paise: rate, gst_mode: q!.gst_mode } : {}),
            ...(rate != null && q!.list_rate_paise != null ? { phone_list_rate_paise: q!.list_rate_paise } : {}),
            ...(discount > 0 ? { discount_bp: discount } : {}),
            ...(typed && l.reason.trim() ? { price_reason: l.reason.trim() } : {}),
            note: l.note.trim() || null,
          };
        }),
    }));
  return {
    kind: d.kind,
    doc_date: d.doc_date || null,
    notes: d.notes.trim() || "",
    return_reason: d.kind === "return" ? d.return_reason.trim() || "" : null,
    parts,
    submit: true,
  };
}

/** The outbox item for a form: one step, everything the server needs, and the form to fix it later. */
export function outboxItemFor(pack: SalesPack, d: Draft, toPaise: (s: string) => number | null, now: number, keepCreatedAt?: number): OutboxItem {
  const all = groupByCompany(d, pack.workspace_id);
  const first = all.find((p) => p.party && p.lines.some((l) => l.product)) ?? all.find((p) => p.party)!;
  const companies = new Set(d.lines.filter((l) => l.product).map((l) => l.company_id));
  const n = d.lines.filter((l) => l.product).length;
  const kind = d.kind === "return" ? "return" : "order";
  return {
    id: d.id,
    type: "sales_doc",
    workspace_id: pack.workspace_id,
    party: { id: first.party!.id, name: first.party!.name },
    // The day it was written on the phone; a fixed item keeps the day it was first written.
    body: { ...offlineInput(pack, d, toPaise), written_at: indiaDate(keepCreatedAt ?? now) },
    created_at: keepCreatedAt ?? now,
    kind,
    summary: `${n} line${n === 1 ? "" : "s"}${companies.size > 1 ? ` in ${companies.size} companies` : ""}`,
    draft: d,
  };
}

/** Products of a Tally invoice, matched to the company's products by name or Tally item. */
export function invoiceProducts(co: PackCompany, inv: PackInvoice): { item: PackInvoice["items"][number]; product: PackProduct | null }[] {
  const norm = (s: string) => s.trim().toLowerCase();
  return inv.items.map((it) => ({
    item: it,
    product: co.products.find((p) => (p.tally_item && norm(p.tally_item) === norm(it.item)) || norm(p.name) === norm(it.item)) ?? null,
  }));
}
