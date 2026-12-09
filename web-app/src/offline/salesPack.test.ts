import { describe, expect, it } from "vitest";
import { toPaise } from "../shell/pages/money/shared";
import { Draft, emptyDraft } from "../shell/pages/sales/logic";
import { requestBody } from "./outbox";
import {
  aboveMrp, bestScheme, bothSides, draftQuotes, invoiceProducts, offlineInput, offlineProblems, offlineTotals, outboxItemFor, packAge,
  PackCompany, PackParty, PackProduct, PackScheme, quoteLine, resolvePrice, SalesPack,
} from "./salesPack";

// The server test shop: Ceiling Fan and LED Bulb, 18% GST, Dealer list before GST: Fan 2,400, Bulb 60.
const fan: PackProduct = { id: "fan", name: "Ceiling Fan", unit: "Nos", gst_rate_bp: 1800, mrp_paise: 300_000, brand: null, pack_size: null, barcode: null, tally_item: "Ceiling Fan", other_names: [], free_stock: { tally_qty: 12_000, on_orders_qty: 2_000, free_qty: 10_000 } };
const bulb: PackProduct = { ...fan, id: "bulb", name: "LED Bulb", mrp_paise: null, tally_item: "LED Bulb", free_stock: { tally_qty: 300_000, on_orders_qty: 0, free_qty: 300_000 } };
const scheme = (over: Partial<PackScheme>): PackScheme => ({
  id: "s", party_id: null, group_id: null, product_id: null, kind: "discount", min_qty: 0, rate_paise: null, gst_mode: null, discount_bp: null,
  buy_qty: null, free_qty: null, valid_from: null, valid_to: null, text: "", ...over,
});
const ganesh: PackParty = { id: "ganesh", name: "Ganesh Agencies", phone: null, invoices: [], linked: [], group_id: "big", lists: ["dealer"], own_prices: {} };
const lakshmi: PackParty = {
  id: "lakshmi", name: "Lakshmi Stores", phone: null, linked: [{ company_id: "vam", party_id: "shree", name: "Shree Metals" }], group_id: null, lists: ["special", "dealer"],
  own_prices: { bulb: { price_paise: 5_500, gst_mode: "before" } },
  invoices: [{ guid: "g1", number: "S-41", date: "2026-11-14", voucher_type: "Sales", amount_paise: 240_000, items: [{ item: "Ceiling Fan", qty: 1_000, unit: "Nos", rate_paise: 240_000, amount_paise: 240_000 }, { item: "Old Thing", qty: 1_000, unit: null, rate_paise: null, amount_paise: null }] }],
};
const co = (over: Partial<PackCompany> = {}): PackCompany => ({
  id: "ws1", name: "Demo Traders", sees_prices: true, sees_products: true, freshness: { state: "live", last_success_at: 1, stale_after_s: 86400, interval_s: 300 } as PackCompany["freshness"],
  parties: [ganesh, lakshmi], products: [fan, bulb],
  lists: [
    { id: "dealer", name: "Dealer", gst_mode: "before", is_default: true, prices: { fan: { price_paise: 240_000, gst_mode: "before" }, bulb: { price_paise: 6_000, gst_mode: "before" } } },
    { id: "special", name: "Special", gst_mode: "with", is_default: false, prices: { fan: { price_paise: 283_200, gst_mode: "with" } } },
  ],
  schemes: [], ...over,
});
const vam: PackCompany = {
  id: "vam", name: "Vamana Enterprises", sees_prices: false, sees_products: true, freshness: co().freshness,
  parties: [{ id: "shree", name: "Shree Metals", phone: null, invoices: [], linked: [] }], products: [{ ...fan, id: "bolt", name: "Bolt M8", gst_rate_bp: null, mrp_paise: null }],
};
const pack = (c: PackCompany = co()): SalesPack => ({ made_at: 1_000, today: "2026-12-04", organisation_id: "org", user_id: "u", invoice_days: 90, workspace_id: "ws1", companies: [c, vam] });

describe("the price a party pays, from the phone's copy", () => {
  it("own price first, then the party's lists in order, then the default", () => {
    expect(resolvePrice(co(), lakshmi, "bulb")).toMatchObject({ price_paise: 5_500, from: "party" });
    expect(resolvePrice(co(), lakshmi, "fan")).toMatchObject({ price_paise: 283_200, gst_mode: "with", list_name: "Special" });
    expect(resolvePrice(co(), ganesh, "fan")).toMatchObject({ price_paise: 240_000, list_name: "Dealer" });
    expect(resolvePrice(co(), ganesh, "nothing")).toBeNull();
    expect(resolvePrice(co({ sees_prices: false }), ganesh, "fan")).toBeNull();
  });
  it("converts with and before GST like the server", () => {
    expect(bothSides(283_200, "with", 1800)).toEqual([240_000, 283_200]);
    expect(bothSides(240_000, "before", 1800)).toEqual([240_000, 283_200]);
    expect(bothSides(100, "with", null)).toEqual([null, 100]);
  });
});

describe("schemes, as the server picks them", () => {
  const schemes = [
    scheme({ id: "slab", party_id: "ganesh", product_id: "fan", kind: "slab", min_qty: 10_000, rate_paise: 230_000, gst_mode: "before" }),
    scheme({ id: "disc", party_id: "ganesh", product_id: "fan", kind: "discount", min_qty: 5_000, discount_bp: 500 }),
    scheme({ id: "free", party_id: "ganesh", product_id: "fan", kind: "free", buy_qty: 10_000, free_qty: 1_000 }),
  ];
  const c = co({ schemes });
  it("10 fans: 1 free on every 10 beats the slab and the discount", () => {
    const q = quoteLine(c, ganesh, fan, 10_000, "2026-12-04");
    expect([q.scheme?.id, q.free_qty, q.list_rate_paise, q.discount_bp]).toEqual(["free", 1_000, 240_000, 0]);
  });
  it("5 fans: only the discount helps; 4 fans: none", () => {
    const q = quoteLine(c, ganesh, fan, 5_000, "2026-12-04");
    expect([q.scheme?.id, q.discount_bp]).toEqual(["disc", 500]);
    expect(quoteLine(c, ganesh, fan, 4_000, "2026-12-04").scheme).toBeNull();
  });
  it("a slab sets the rate and its GST mode", () => {
    const only = co({ schemes: [scheme({ id: "slab", party_id: "ganesh", kind: "slab", rate_paise: 271_400, gst_mode: "with" })] });
    const q = quoteLine(only, ganesh, fan, 1_000, "2026-12-04");
    expect([q.list_rate_paise, q.gst_mode]).toEqual([271_400, "with"]);
  });
  it("a group's scheme reaches its parties; the party's own wins a tie; dates and other groups count", () => {
    const g = scheme({ id: "group", group_id: "big", discount_bp: 300 });
    const own = scheme({ id: "own", party_id: "ganesh", discount_bp: 300 });
    expect(quoteLine(co({ schemes: [g] }), ganesh, bulb, 1_000, "2026-12-04").scheme?.id).toBe("group");
    expect(quoteLine(co({ schemes: [g, own] }), ganesh, bulb, 1_000, "2026-12-04").scheme?.id).toBe("own");
    expect(quoteLine(co({ schemes: [g] }), lakshmi, bulb, 1_000, "2026-12-04").scheme).toBeNull();
    const ended = scheme({ id: "ended", party_id: "ganesh", discount_bp: 300, valid_to: "2026-12-03" });
    expect(quoteLine(co({ schemes: [ended] }), ganesh, bulb, 1_000, "2026-12-04").scheme).toBeNull();
  });
  it("a scheme that costs more than the list is not used", () => {
    expect(bestScheme([scheme({ kind: "slab", rate_paise: 250_000, gst_mode: "before" })], 240_000, 1800, 1_000)).toBeNull();
  });
  it("without prices: no rate, no scheme on the phone (worked out when sent)", () => {
    const q = quoteLine(co({ sees_prices: false, schemes }), ganesh, fan, 10_000, "2026-12-04");
    expect([q.sees_prices, q.list_rate_paise, q.scheme, q.free_qty]).toEqual([false, null, null, 0]);
  });
  it("warns above the MRP (with GST)", () => {
    expect(aboveMrp(254_300, "before", 1800, 300_000)).toBe(true);
    expect(aboveMrp(254_200, "before", 1800, 300_000)).toBe(false);
    expect(aboveMrp(1, "before", 1800, null)).toBe(false);
  });
});

function orderFor(party: PackParty, lines: { co?: string; product: PackProduct; qty: string; rate?: string; reason?: string }[]): Draft {
  const d = emptyDraft("order", "2026-12-04");
  d.id = "phone-order-1";
  d.parties = { ws1: { id: party.id, name: party.name } };
  d.lines = lines.map((l, i) => ({ key: `k${i}`, company_id: l.co ?? "ws1", product: { id: l.product.id, name: l.product.name, unit: "Nos" }, qty: l.qty, rate: l.rate ?? "", reason: l.reason ?? "", note: "" }));
  return d;
}

describe("the offline form becomes the request the server takes", () => {
  it("sends the phone's rate and GST mode on every priced line, and the scheme's discount", () => {
    const c = co({ schemes: [scheme({ id: "disc", party_id: "ganesh", product_id: "fan", kind: "discount", min_qty: 5_000, discount_bp: 500 })] });
    const d = orderFor(ganesh, [{ product: fan, qty: "5" }, { product: bulb, qty: "10", rate: "55", reason: "Festival offer" }]);
    const body = offlineInput(pack(c), d, toPaise);
    expect(body).toMatchObject({ kind: "order", doc_date: "2026-12-04", submit: true, return_reason: null });
    expect(body.parts).toEqual([{
      workspace_id: "ws1", party_id: "ganesh", invoice_guid: null,
      lines: [
        { product_id: "fan", qty: 5_000, rate_paise: 240_000, gst_mode: "before", phone_list_rate_paise: 240_000, discount_bp: 500, note: null },
        { product_id: "bulb", qty: 10_000, rate_paise: 5_500, gst_mode: "before", phone_list_rate_paise: 6_000, price_reason: "Festival offer", note: null },
      ],
    }]);
    // 5 fans at 2,400 less 5% = 11,400; 10 bulbs at 55 = 550; GST 18%.
    expect(offlineTotals(d, draftQuotes(pack(c), d), toPaise)).toEqual({ before_gst: 1_195_000, gst: 215_100, with_gst: 1_410_100, missing: 0 });
  });

  it("a rate typed by hand is final: the scheme's discount does not come off it", () => {
    const c = co({ schemes: [scheme({ id: "disc", party_id: "ganesh", product_id: "fan", kind: "discount", discount_bp: 500, text: "Scheme: 5% off" })] });
    const d = orderFor(ganesh, [{ product: fan, qty: "1", rate: "2300" }]);
    const line = offlineInput(pack(c), d, toPaise).parts[0]!.lines[0]!;
    expect(line).toEqual({ product_id: "fan", qty: 1_000, rate_paise: 230_000, gst_mode: "before", phone_list_rate_paise: 240_000, note: null });
    expect(offlineTotals(d, draftQuotes(pack(c), d), toPaise).before_gst).toBe(230_000);
    // Typing the list rate itself is not a change: the discount stays.
    const same = orderFor(ganesh, [{ product: fan, qty: "1", rate: "2400" }]);
    expect(offlineInput(pack(c), same, toPaise).parts[0]!.lines[0]).toMatchObject({ discount_bp: 500 });
    expect(offlineTotals(same, draftQuotes(pack(c), same), toPaise).before_gst).toBe(228_000);
  });

  it("no price on the phone: the typed rate goes with no list rate to compare", () => {
    const d = orderFor(ganesh, [{ product: { ...fan, id: "nothing" }, qty: "1", rate: "100" }]);
    const c = co({ products: [...co().products, { ...fan, id: "nothing", name: "New" }] });
    expect(offlineInput(pack(c), d, toPaise).parts[0]!.lines[0]).toEqual({ product_id: "nothing", qty: 1_000, rate_paise: 10_000, gst_mode: "before", note: null });
  });

  it("covers several companies: the linked party is used, and a company without prices gets no rate", () => {
    const d = orderFor(lakshmi, [{ product: fan, qty: "1" }, { co: "vam", product: vam.products[0]!, qty: "2" }]);
    d.parties.vam = { id: "shree", name: "Shree Metals" };
    const body = offlineInput(pack(), d, toPaise);
    expect(body.parts.map((p) => [p.workspace_id, p.party_id])).toEqual([["ws1", "lakshmi"], ["vam", "shree"]]);
    expect(body.parts[0]!.lines[0]).toMatchObject({ rate_paise: 283_200, gst_mode: "with", phone_list_rate_paise: 283_200 });
    expect(body.parts[1]!.lines[0]).toEqual({ product_id: "bolt", qty: 2_000, note: null });
    expect(offlineTotals(d, draftQuotes(pack(), d), toPaise).missing).toBe(1);
  });

  it("leaves out a company whose party was picked but that has no products", () => {
    const d = orderFor(lakshmi, [{ co: "vam", product: vam.products[0]!, qty: "1" }]);
    d.parties.vam = { id: "shree", name: "Shree Metals" };
    const body = offlineInput(pack(), d, toPaise);
    expect(body.parts.map((p) => p.workspace_id)).toEqual(["vam"]);
    expect(outboxItemFor(pack(), d, toPaise, 1).party.name).toBe("Shree Metals");
  });

  it("stops a form with no party, no product or a bad quantity", () => {
    const d = orderFor(ganesh, [{ product: fan, qty: "0" }]);
    expect(offlineProblems(pack(), d, toPaise)).toEqual(["Line 1: enter a quantity above zero."]);
    const none = emptyDraft("order", "2026-12-04");
    expect(offlineProblems(pack(), none, toPaise)).toEqual(["Choose the party.", "Add at least one product."]);
    const lines = orderFor(lakshmi, [{ co: "vam", product: vam.products[0]!, qty: "1" }]);
    expect(offlineProblems(pack(), lines, toPaise)).toContain("Choose the party in Vamana Enterprises.");
  });

  it("a return request carries the invoice and the reason", () => {
    const d = { ...orderFor(lakshmi, [{ product: fan, qty: "1" }]), kind: "return" as const, invoices: { ws1: "g1" }, return_reason: "Damaged in transport" };
    const body = offlineInput(pack(), d, toPaise);
    expect(body).toMatchObject({ kind: "return", return_reason: "Damaged in transport" });
    expect(body.parts[0]!.invoice_guid).toBe("g1");
    expect(invoiceProducts(co(), lakshmi.invoices[0]!).map((x) => x.product?.id ?? null)).toEqual(["fan", null]);
  });

  it("makes one outbox item, keeping the form's ID so a resend is one document", () => {
    const d = orderFor(ganesh, [{ product: fan, qty: "2" }]);
    const it = outboxItemFor(pack(), d, toPaise, 5_000);
    expect(it).toMatchObject({ id: "phone-order-1", type: "sales_doc", kind: "order", workspace_id: "ws1", party: { id: "ganesh", name: "Ganesh Agencies" }, created_at: 5_000, summary: "1 line" });
    expect(it.draft).toEqual(d);
    expect(requestBody(it)).toMatchObject({ id: "phone-order-1", offline: true, submit: true });
    // Fixed later: same ID, same place in the queue.
    const fixed = outboxItemFor(pack(), d, toPaise, Date.UTC(2026, 11, 4, 6), Date.UTC(2026, 10, 20, 20));
    expect(fixed.created_at).toBe(Date.UTC(2026, 10, 20, 20));
    expect(fixed.body.written_at).toBe("2026-11-21"); // 20:00 UTC is past midnight in India
    expect(it.body.written_at).toBe("1970-01-01");
  });
});

describe("the copy's age", () => {
  it("says how old it is and warns after a day", () => {
    expect(packAge(0, 30_000)).toEqual({ text: "just now", stale: false });
    expect(packAge(0, 5 * 60_000).text).toBe("5 min ago");
    expect(packAge(0, 3 * 3600_000)).toEqual({ text: "3 h ago", stale: false });
    expect(packAge(0, 25 * 3600_000)).toEqual({ text: "25 h ago", stale: true });
    expect(packAge(0, 3 * 86_400_000).text).toBe("3 days ago");
  });
});
