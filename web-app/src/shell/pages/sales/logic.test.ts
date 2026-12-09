import { describe, expect, it } from "vitest";
import { toPaise } from "../money/shared";
import {
  Draft, LineQuote, docToDraft, isDateError, lineDiscount, replacedLabel, draftProblems, draftToInput, draftTotals, emptyDraft, groupByCompany, historyText, lineMoney,
  parsePercent, parseQty, priceChanged, qtyText, rateText, shortBy,
} from "./logic";
import type { Doc } from "./types";

const line = (key: string, company_id: string, qty: string, rate = "", product = "p1") => ({
  key, company_id, product: { id: product, name: product, unit: "Nos" }, qty, rate, reason: "", note: "",
});
const q = (list: number | null, over: Partial<LineQuote> = {}): LineQuote => ({ list_rate_paise: list, gst_mode: "before", gst_rate_bp: 1800, discount_bp: 0, sees_prices: true, ...over });

describe("quantities and rates as typed", () => {
  it("reads quantities into thousandths", () => {
    expect(parseQty("2.5")).toBe(2500);
    expect(parseQty("1,200")).toBe(1_200_000);
    expect(parseQty(" 3 ")).toBe(3000);
    expect(parseQty("0.001")).toBe(1);
  });
  it("refuses quantities that are not above zero or too precise", () => {
    expect(parseQty("")).toBeNull();
    expect(parseQty("0")).toBeNull();
    expect(parseQty("-1")).toBeNull();
    expect(parseQty("1.2345")).toBeNull();
    expect(parseQty("abc")).toBeNull();
  });
  it("writes thousandths and paise back for the boxes", () => {
    expect(qtyText(2500)).toBe("2.5");
    expect(qtyText(12000)).toBe("12");
    expect(qtyText(1)).toBe("0.001");
    expect(rateText(165050)).toBe("1650.50");
    expect(rateText(5)).toBe("0.05");
  });
  it("reads percentages into basis points", () => {
    expect(parsePercent("2.5")).toBe(250);
    expect(parsePercent("100")).toBe(10_000);
    expect(parsePercent("0")).toBeNull();
    expect(parsePercent("101")).toBeNull();
  });
});

describe("money the way the server works it out", () => {
  it("prices a line before GST with GST on top", () => {
    // 12 Nos at 2,400.00 before GST, 18% GST
    expect(lineMoney(240_000, "before", 1800, 12_000)).toEqual({ before: 2_880_000, gst: 518_400 });
  });
  it("takes a with-GST rate back to before GST and applies a discount", () => {
    // 1,180.00 with 18% GST is 1,000.00 before; 2.5 units, 10% off
    expect(lineMoney(118_000, "with", 1800, 2500, 1000)).toEqual({ before: 225_000, gst: 40_500 });
  });
  it("rounds half away from zero on paise", () => {
    // 3 x 0.333 = 0.999 -> 1 paisa
    expect(lineMoney(1, "before", null, 999).before).toBe(1);
  });
});

describe("one order across companies", () => {
  it("groups lines by company in the order they appear", () => {
    const d = { parties: { A: { id: "pa", name: "Ganesh" }, B: { id: "pb", name: "Ganesh" } }, lines: [line("1", "B", "1"), line("2", "A", "1"), line("3", "B", "2")] };
    const parts = groupByCompany(d, "A");
    expect(parts.map((p) => p.company_id)).toEqual(["B", "A"]);
    expect(parts[0]!.lines.map((l) => l.key)).toEqual(["1", "3"]);
    expect(parts[0]!.party?.id).toBe("pb");
  });
  it("keeps a company with a party and no lines, and the anchor when empty", () => {
    expect(groupByCompany({ parties: { A: { id: "pa", name: "x" } }, lines: [] }, "Z").map((p) => p.company_id)).toEqual(["A"]);
    expect(groupByCompany({ parties: {}, lines: [] }, "Z").map((p) => p.company_id)).toEqual(["Z"]);
  });
  it("asks for the party in each company that has lines", () => {
    const d: Draft = { ...emptyDraft("order", "2026-12-04"), parties: { A: { id: "pa", name: "Ganesh" } }, lines: [line("1", "A", "1"), line("2", "B", "x")] };
    const problems = draftProblems(d, "A", (id) => `Co ${id}`, toPaise);
    expect(problems).toContain("Choose the party in Co B.");
    expect(problems).toContain("Line 2: enter a quantity above zero.");
  });
});

describe("prices that stay on this order", () => {
  it("marks a changed price only when it differs from the list price", () => {
    expect(priceChanged({ rate: "" }, q(240_000), toPaise)).toBe(false);
    expect(priceChanged({ rate: "2400" }, q(240_000), toPaise)).toBe(false);
    expect(priceChanged({ rate: "2350" }, q(240_000), toPaise)).toBe(true);
    expect(priceChanged({ rate: "2350" }, q(null), toPaise)).toBe(true);
  });
  it("estimates totals from quotes and typed rates, counting lines it cannot price", () => {
    const lines = [line("1", "A", "12"), line("2", "A", "10", "50"), line("3", "A", "1")];
    const t = draftTotals(lines, { "1": q(240_000), "2": q(6_000) }, toPaise);
    expect(t.before_gst).toBe(2_880_000 + 50_000);
    expect(t.gst).toBe(518_400 + 9_000);
    expect(t.with_gst).toBe(t.before_gst + t.gst);
    expect(t.missing).toBe(1);
  });
  it("sends a rate only when changed and the person sees prices", () => {
    const d: Draft = {
      ...emptyDraft("order", "2026-12-04"),
      parties: { A: { id: "pa", name: "Ganesh" }, B: { id: "pb", name: "Ganesh" } },
      lines: [{ ...line("1", "A", "12", "2350"), reason: "Festival offer" }, line("2", "B", "2.5"), line("3", "A", "1", "99")],
    };
    const body = draftToInput(d, "A", { "1": q(240_000), "2": q(6_000), "3": q(9_900, { sees_prices: false }) }, toPaise, true);
    expect(body.submit).toBe(true);
    expect(body.id).toBe(d.id);
    expect(body.parts).toHaveLength(2);
    expect(body.parts[0]).toMatchObject({ workspace_id: "A", party_id: "pa" });
    expect(body.parts[0]!.lines[0]).toMatchObject({ product_id: "p1", qty: 12_000, rate_paise: 235_000, gst_mode: "before", price_reason: "Festival offer" });
    expect(body.parts[0]!.lines[1]).not.toHaveProperty("rate_paise");
    expect(body.parts[1]!.lines[0]).toEqual({ product_id: "p1", qty: 2500, note: null });
  });
  it("edits send the version and no new ID", () => {
    const d: Draft = { ...emptyDraft("quotation", "2026-12-04"), version: 3, parties: { A: { id: "pa", name: "x" } }, lines: [line("1", "A", "1")] };
    const body = draftToInput(d, "A", {}, toPaise, false);
    expect(body.version).toBe(3);
    expect(body.id).toBeUndefined();
  });
});

describe("a rate typed by hand is final", () => {
  it("does not take the scheme's discount off a typed rate", () => {
    const sq = q(162_000, { discount_bp: 500 });
    expect(lineDiscount({ rate: "" }, sq, toPaise)).toBe(500);
    expect(lineDiscount({ rate: "1620" }, sq, toPaise)).toBe(500);
    expect(lineDiscount({ rate: "1600" }, sq, toPaise)).toBe(0);
    // 24 Ltr at 1,600 typed: 38,400 before GST, no 5% off
    const t = draftTotals([line("1", "A", "24", "1600")], { "1": sq }, toPaise);
    expect(t.before_gst).toBe(3_840_000);
    // 24 Ltr at the list 1,620 with the scheme's 5% off: 36,936
    expect(draftTotals([line("1", "A", "24")], { "1": sq }, toPaise).before_gst).toBe(3_693_600);
  });
});

describe("other helpers", () => {
  it("labels a replaced quotation", () => {
    expect(replacedLabel("x", "QT/26-27/0004-R1")).toBe("Replaced by -R1");
    expect(replacedLabel("x", null)).toBe("Replaced");
    expect(replacedLabel(null, "QT/26-27/0004-R1")).toBeNull();
  });
  it("short stock stays pending, never blocks", () => {
    expect(shortBy(15_000, 12_000)).toBe(3000);
    expect(shortBy(5000, 12_000)).toBe(0);
    expect(shortBy(5000, -2000)).toBe(5000);
    expect(shortBy(5000, null)).toBe(0);
  });
  it("spots date errors from the server", () => {
    expect(isDateError("sales_backdate", "Only an Owner or Accountant can date a document more than 7 days back")).toBe(true);
    expect(isDateError("bad_request", "the date cannot be more than 30 days ahead")).toBe(true);
    expect(isDateError("bad_request", "add at least one product")).toBe(false);
  });
  it("words the history", () => {
    expect(historyText("sales.doc_submitted", { status: "waiting_approval", approval_reasons: [] })).toBe("Sent for approval");
    expect(historyText("sales.doc_submitted", { status: "confirmed" })).toBe("Sent on: Confirmed");
    expect(historyText("sales.doc_cancelled", { reason: "Party asked", note: null })).toBe("Cancelled: Party asked");
  });
  it("puts a saved draft back in the form with its changed prices", () => {
    const doc = {
      id: "d1", kind: "order", doc_date: "2026-12-01", valid_until: null, follow_up_on: null, notes: "n", return_reason: null, version: 4,
      parts: [{
        company: { id: "A", name: "A" }, party: { id: "pa", name: "Ganesh" }, invoice_guid: null,
        lines: [
          { id: "l1", product: { id: "p1", name: "Fan", tally_item: null }, unit: "Nos", qty: 2500, price_changed: true, rate_paise: 235_000, price_reason: "deal", note: null },
          { id: "l2", product: { id: "p2", name: "Bulb", tally_item: null }, unit: "Nos", qty: 1000, price_changed: false, rate_paise: 6000, price_reason: null, note: "x" },
        ],
      }],
    } as unknown as Doc;
    const d = docToDraft(doc);
    expect(d.version).toBe(4);
    expect(d.parties.A).toEqual({ id: "pa", name: "Ganesh" });
    expect(d.lines.map((l) => [l.qty, l.rate, l.reason])).toEqual([["2.5", "2350.00", "deal"], ["1", "", ""]]);
    expect(d.lines.map((l) => l.line_id)).toEqual(["l1", "l2"]);
    // Editing sends each saved line's ID back, so its price history is kept.
    const body = draftToInput(d, "A", {}, toPaise, false);
    expect(body.parts[0]!.lines.map((l) => (l as { line_id?: string }).line_id)).toEqual(["l1", "l2"]);
  });
});
