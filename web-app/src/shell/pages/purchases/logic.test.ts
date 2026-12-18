import { describe, expect, it } from "vitest";
import {
  cellText, closeEnough, emptyLine, expectedTotal, explain, fromQr, headerOf, lineFlags, lineSum, listNos, parseMoney, parsePercent, parseQty,
  listState, parseScaled, patchBody, qtyText, readyState, remapColumn, renumber, setCell, splitChecks,
} from "./logic";
import type { Bill, Column, Line } from "./types";

const line = (over: Partial<Line> = {}): Line => ({ ...emptyLine(1), ...over });

/** The fan bill from the server's own test: CGST and SGST both mean "tax", plus custom columns. */
const fanCols: Column[] = [
  { heading: "Item", field: "description" },
  { heading: "Qty", field: "qty" },
  { heading: "Rate", field: "rate" },
  { heading: "Disc", field: "discount" },
  { heading: "Shade", field: "colour" },
  { heading: "Warranty Code", field: "extra" },
  { heading: "CGST", field: "tax" },
  { heading: "SGST", field: "tax" },
];
const fan = line({
  description: "Ceiling Fan 1200mm", qty: 10_000, unit: "Nos", rate: 125_000, discount_bp: 500, tax: 23_750,
  extra: { colour: "Brown", "Warranty Code": "W-17" }, unsure: ["colour"],
});

function bill(over: Partial<Bill> = {}): Bill {
  return {
    id: "b1", status: "to_check", kind: "goods", company: { id: "ws1", name: "Sharma Traders" }, supplier_name: "Fan House", supplier_gstin: "29ABCDE1234F1Z5",
    supplier_ledger: "Fan House", bill_no: "INV/42", bill_date: "2026-12-10", total: 1_000_000, page_count: 1, checks_summary: { block: 0, warn: 0 },
    created_by: { id: "u1", name: "Ravi" }, created_at: 1, version: 3, source: "camera", entry_workspace: { id: "ws1", name: "Sharma Traders" },
    buyer_gstin: "29AAAAA0000A1Z5", irn: null, from_qr: false, qr: null, taxable: 900_000, cgst: 50_000, sgst: 50_000, igst: null, cess: null,
    other_charges: null, round_off: null, godown: null, godowns: [], notes: null, checked: null, ready: null, discarded: null,
    read: { started_at: 1, started_by: null, read_at: 2, model: "claude-opus-5-5", error: null }, unsure_fields: [], columns: fanCols, lines: [fan],
    checks: [], files: [], offline: false, written_at: null, updated_at: 2, can: { edit: true, read: true, add_pages: true, ready: true, reopen: false, discard: true },
    ...over,
  };
}

describe("numbers typed by a person", () => {
  it("reads rupees exactly, with commas, ₹ and a minus", () => {
    expect(parseMoney("1,250.50")).toBe(125_050);
    expect(parseMoney("₹ 12,34,567.8")).toBe(123_456_780);
    expect(parseMoney("-0.49")).toBe(-49);
    expect(parseMoney("0.1")).toBe(10);
    expect(parseMoney("")).toBeNull();
    expect(parseMoney("12.345")).toBeUndefined();
    expect(parseMoney("abc")).toBeUndefined();
    expect(parseMoney(".")).toBeUndefined();
    expect(parseScaled("2.5", 3)).toBe(2_500);
  });
  it("reads a quantity with or without its unit", () => {
    expect(parseQty("10 Nos")).toEqual({ qty: 10_000, unit: "Nos" });
    expect(parseQty("2.5kg")).toEqual({ qty: 2_500, unit: "kg" });
    expect(parseQty("1,200")).toEqual({ qty: 1_200_000, unit: null });
    expect(parseQty("")).toEqual({ qty: null, unit: null });
    expect(parseQty("Nos")).toBeUndefined();
  });
  it("reads a percent from 0 to 100", () => {
    expect(parsePercent("18%")).toBe(1_800);
    expect(parsePercent("2.5")).toBe(250);
    expect(parsePercent("120%")).toBeUndefined();
  });
  it("shows thousandths without trailing zeros", () => {
    expect(qtyText(10_500)).toBe("10.5");
    expect(qtyText(10_000)).toBe("10");
    expect(qtyText(-1_250)).toBe("-1.25");
    expect(qtyText(null)).toBe("");
  });
  it("lists line numbers in words", () => {
    expect(listNos([3])).toBe("3");
    expect(listNos([1, 2, 5])).toBe("1, 2 and 5");
  });
});

describe("what each printed column shows", () => {
  it("shows every column, custom ones by their heading", () => {
    const shown = fanCols.map((c) => cellText(fan, c, fanCols));
    expect(shown).toEqual(["Ceiling Fan 1200mm", "10 Nos", "1,250.00", "5%", "Brown", "W-17", "237.50", "237.50"]);
  });
  it("puts the unit with the quantity only when no column shows it", () => {
    const cols: Column[] = [...fanCols, { heading: "UOM", field: "unit" }];
    expect(cellText(fan, cols[1]!, cols)).toBe("10");
  });
  it("sets a typed value, clearing the reader's unsure mark for that cell", () => {
    const r = setCell(fan, fanCols[4]!, "Walnut", fanCols);
    expect("line" in r && r.line.extra.colour).toBe("Walnut");
    expect("line" in r && r.line.unsure).toEqual([]);
    const d = setCell(fan, fanCols[3]!, "12.50", fanCols);
    expect("line" in d && [d.line.discount, d.line.discount_bp]).toEqual([1_250, null]);
    expect(setCell(fan, fanCols[2]!, "twelve", fanCols)).toEqual({ error: expect.stringMatching(/amount/) });
    const q = setCell(fan, fanCols[1]!, "12 Box", fanCols);
    expect("line" in q && [q.line.qty, q.line.unit]).toEqual([12_000, "Box"]);
    const cleared = setCell(fan, fanCols[5]!, "", fanCols);
    expect("line" in cleared && cleared.line.extra).toEqual({ colour: "Brown" });
  });
});

describe("changing what a column means", () => {
  it("moves a custom column's values into the new meaning", () => {
    const r = remapColumn([fan], fanCols, 5, "serial");
    expect(r.columns[5]).toEqual({ heading: "Warranty Code", field: "serial", position: undefined });
    expect(r.lines[0]!.serial).toBe("W-17");
    expect(r.lines[0]!.extra).toEqual({ colour: "Brown" });
    expect(r.notes).toEqual([]);
    // What is on screen stays the same.
    expect(cellText(r.lines[0]!, r.columns[5]!, r.columns)).toBe("W-17");
  });
  it("moves a known meaning to 'kept as printed', under the heading, and carries the unsure mark", () => {
    const r = remapColumn([fan], fanCols, 4, "extra");
    expect(r.lines[0]!.extra).toEqual({ Shade: "Brown", "Warranty Code": "W-17" });
    expect(r.lines[0]!.unsure).toEqual(["Shade"]);
  });
  it("converts between number meanings exactly", () => {
    const r = remapColumn([fan], fanCols, 2, "mrp");
    expect([r.lines[0]!.mrp, r.lines[0]!.rate]).toEqual([125_000, null]);
    const p = remapColumn([fan], fanCols, 3, "gst_rate");
    expect([p.lines[0]!.gst_rate_bp, p.lines[0]!.discount_bp]).toEqual([500, null]);
  });
  it("keeps the unit when the quantity column moves", () => {
    const r = remapColumn([fan], fanCols, 1, "free_qty");
    expect([r.lines[0]!.free_qty, r.lines[0]!.qty, r.lines[0]!.unit]).toEqual([10_000, null, "Nos"]);
  });
  it("leaves values that cannot be split (two columns shared the meaning) and says so", () => {
    const r = remapColumn([fan], fanCols, 7, "extra");
    expect(r.lines[0]!.tax).toBe(23_750);
    expect(r.lines[0]!.extra.SGST).toBeUndefined();
    expect(r.notes[0]).toMatch(/CGST/);
  });
  it("leaves text that is not a number and names the line", () => {
    const r = remapColumn([fan, { ...fan, line_no: 2, extra: { colour: "Brown", "Warranty Code": "12" } }], fanCols, 5, "free_qty");
    expect(r.lines[0]!.extra["Warranty Code"]).toBe("W-17");
    expect(r.lines[1]!.free_qty).toBe(12_000);
    expect(r.lines[1]!.extra["Warranty Code"]).toBeUndefined();
    expect(r.notes.join(" ")).toMatch(/line 1 .*not a free quantity/);
  });
  it("does not overwrite a value another column already gives the new meaning", () => {
    const r = remapColumn([fan], fanCols, 4, "description");
    expect(r.lines[0]!.description).toBe("Ceiling Fan 1200mm");
    expect(r.lines[0]!.extra.colour).toBe("Brown");
    expect(r.notes[0]).toMatch(/already had a value/);
  });
  it("adds into a tax column that is already there", () => {
    const cols: Column[] = [{ heading: "Item", field: "description" }, { heading: "IGST", field: "tax" }, { heading: "Cess", field: "extra" }];
    const l = line({ description: "X", tax: 1_000, extra: { Cess: "50.00" } });
    const r = remapColumn([l], cols, 2, "tax");
    expect(r.lines[0]!.tax).toBe(6_000);
    expect(r.lines[0]!.extra).toEqual({});
  });
  it("changes nothing when the meaning is the same", () => {
    const r = remapColumn([fan], fanCols, 0, "description");
    expect(r.lines[0]).toBe(fan);
  });
});

describe("totals", () => {
  it("adds the lines and the header the way the server checks them", () => {
    expect(lineSum([line({ taxable: 100 }), line({ taxable: 250 }), line()], "taxable")).toBe(350);
    expect(lineSum([line()], "taxable")).toBeNull();
    expect(expectedTotal({ taxable: 900_000, cgst: 50_000, sgst: 50_000, igst: null, cess: null, other_charges: 2_000, round_off: -40, total: null })).toBe(1_001_960);
    expect(expectedTotal({ taxable: null, cgst: 1, sgst: 1, igst: null, cess: null, other_charges: null, round_off: null, total: 2 })).toBeNull();
    expect(closeEnough(1_000, 1_100)).toBe(true);
    expect(closeEnough(1_000, 1_101)).toBe(false);
    expect(closeEnough(null, 5)).toBe(true);
  });
});

describe("checks", () => {
  const checks = [
    { code: "unmatched_item", level: "block" as const, message: "Choose…", lines: [2] },
    { code: "line_math", level: "warn" as const, message: "Qty…", lines: [1, 2] },
    { code: "unsure", level: "warn" as const, message: "Unsure", lines: [3] },
  ];
  it("splits blocks from warnings and flags lines by the worst", () => {
    expect(splitChecks(checks).blocks).toHaveLength(1);
    const f = lineFlags(checks);
    expect([f.get(1), f.get(2), f.get(3)]).toEqual(["warn", "block", undefined]);
  });
  it("lets a bill be marked ready only with no block and, with warnings, the tick", () => {
    expect(readyState(bill({ checks }), true, false)).toEqual({ ok: false, why: expect.stringMatching(/red/) });
    const warnOnly = bill({ checks: checks.slice(1) });
    expect(readyState(warnOnly, false, false).ok).toBe(false);
    expect(readyState(warnOnly, true, false)).toEqual({ ok: true, why: null });
    expect(readyState({ ...warnOnly, checked: { by: { id: "u", name: "A" }, at: 1 } }, false, false).ok).toBe(true);
    expect(readyState(bill(), false, true).why).toMatch(/Save/);
    expect(readyState(bill({ can: { ...bill().can, ready: false } }), true, false)).toEqual({ ok: false, why: null });
  });
});

describe("QR", () => {
  it("marks a field read from the QR when it matches the QR's value", () => {
    const b = { from_qr: true, qr: { SellerGstin: "29ABCDE1234F1Z5", DocNo: "INV/42", DocDt: "10/12/2026", TotInvVal: 10000 } };
    expect(fromQr(b, "supplier_gstin", "29abcde1234f1z5")).toBe(true);
    expect(fromQr(b, "bill_no", "INV / 42")).toBe(true);
    expect(fromQr(b, "bill_date", "2026-12-10")).toBe(true);
    expect(fromQr(b, "bill_date", "2026-12-11")).toBe(false);
    expect(fromQr({ ...b, from_qr: false }, "bill_no", "INV/42")).toBe(false);
    expect(fromQr(b, "supplier_name", "Fan House")).toBe(false);
  });
});

describe("what is sent", () => {
  it("sends only what changed, with the version", () => {
    const b = bill();
    expect(patchBody(b, headerOf(b), b.lines, b.columns)).toBeNull();
    expect(patchBody(b, { ...headerOf(b), bill_no: "INV/43", round_off: -40 }, b.lines, b.columns)).toEqual({ bill_no: "INV/43", round_off: -40, version: 3 });
  });
  it("sends the moved lines with changed columns, without the stock item source", () => {
    const b = bill({ lines: [{ ...fan, stock_item: "Fan 1200", stock_item_source: "map" }] });
    const r = remapColumn(b.lines, b.columns, 5, "serial");
    const body = patchBody(b, headerOf(b), r.lines, r.columns)!;
    expect(body.columns).toHaveLength(8);
    expect((body.columns as Column[])[5]).toEqual({ heading: "Warranty Code", field: "serial" });
    const sent = (body.lines as Record<string, unknown>[])[0]!;
    expect(sent.serial).toBe("W-17");
    expect(sent.stock_item).toBe("Fan 1200");
    expect("stock_item_source" in sent).toBe(false);
  });
  it("renumbers lines after one is removed", () => {
    expect(renumber([line({ line_no: 2 }), line({ line_no: 5 })]).map((l) => l.line_no)).toEqual([1, 2]);
  });
});

describe("errors in plain words", () => {
  it("offers a reload on a conflict and while reading", () => {
    expect(explain({ code: "conflict", status: 409, message: "x" }).reload).toBe(true);
    expect(explain({ code: "reading", status: 409, message: "x" })).toEqual({ text: expect.stringMatching(/being read/), reload: true });
    expect(explain({ code: "needs_check", status: 409, message: "tick it" }).text).toBe("Tick it.");
    expect(explain({ code: "network" }).reload).toBe(false);
    expect(explain({ code: "owner_only", status: 403 }).text).toMatch(/Owner/);
  });
});

describe("how a bill shows in the list", () => {
  const sum = { supplier_ledger: null, supplier_name: null } as const;
  it("never shows OK for a bill that could not be read or was discarded", () => {
    expect(listState({ ...sum, status: "read_failed" }).badge).toEqual(["Could not read", "danger"]);
    expect(listState({ ...sum, status: "read_failed" }).supplier).toBe("Could not read");
    expect(listState({ ...sum, status: "discarded" }).badge).toEqual(["Discarded", "neutral"]);
    expect(listState({ ...sum, status: "to_check" }).badge).toBeNull();
    expect(listState({ ...sum, status: "reading" }).supplier).toBe("Being read…");
  });
  it("says why when the server sends the reason, and a neutral note when it does not", () => {
    expect(listState({ ...sum, status: "read_failed", read_error: "The pages were blank." }).note).toBe("The pages were blank.");
    expect(listState({ ...sum, status: "read_failed" }).note).toMatch(/could not be read/);
    expect(listState({ ...sum, status: "discarded", discard_reason: " Scanned twice " }).note).toBe("Why: Scanned twice");
    expect(listState({ ...sum, status: "discarded", discard_reason: null }).note).toMatch(/see who discarded it and why/);
    expect(listState({ ...sum, supplier_name: "Fan House", status: "discarded" }).supplier).toBe("Fan House");
    expect(listState({ ...sum, status: "to_check" }).note).toBeNull();
  });
});
