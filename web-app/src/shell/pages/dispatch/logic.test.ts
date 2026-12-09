import { describe, expect, it } from "vitest";
import { toPaise } from "../money/shared";
import {
  cancelBlockedBy, daysBetween, liveInvoiceNumbers, deliveryDateProblem, dispatchDateProblem, dsHistoryText, editInput, editLineProblems, editProblems, editedLines, freightText,
  isActive, isClash, lineDispatch, planInput, plannedDateProblem, progressFor, remaining, selectAll, selectionProblems, shipInput, shipProblems, startOf,
  tallyChip, undeliveredCount, type EditForm, type ShipForm,
} from "./logic";
import type { PartDispatch, ReadyLine } from "./types";

const rl = (id: string, remaining_qty: number, over: Partial<ReadyLine> = {}): ReadyLine => ({
  sales_line_id: id, line_no: 1, product: { id: `p-${id}`, name: `Product ${id}`, tally_item: null }, unit: "Nos",
  ordered_qty: remaining_qty, qty: remaining_qty, free_qty: 0, planned_qty: 0, dispatched_qty: 0, remaining_qty, free_stock: null, ...over,
});

describe("what is left to dispatch", () => {
  it("is ordered plus free less live dispatches, never below zero", () => {
    expect(remaining(12_000, 2_000, 3_000)).toBe(7_000);
    expect(remaining(10_000, 0, 0)).toBe(10_000);
    expect(remaining(5_000, 4_000, 3_000)).toBe(0);
  });
  it("treats planned, packed and dispatched as active; delivered and the rest as done", () => {
    expect(["planned", "packed", "dispatched"].every((s) => isActive(s as never))).toBe(true);
    expect(["delivered", "cancelled", "returned_undelivered"].some((s) => isActive(s as never))).toBe(false);
  });
});

describe("choosing lines on Ready to dispatch", () => {
  const lines = [rl("a", 10_000), rl("b", 2_500, { unit: "Ltr" })];
  it("chooses everything left", () => {
    expect(selectAll(lines)).toEqual({ a: "10", b: "2.5" });
  });
  it("needs at least one line", () => {
    expect(selectionProblems(lines, {})[""]).toMatch(/at least one/);
  });
  it("refuses more than is left, zero and nonsense", () => {
    const p = selectionProblems(lines, { a: "11", b: "0" });
    expect(p.a).toBe("Only 10 Nos is left to dispatch.");
    expect(p.b).toMatch(/above zero/);
    expect(selectionProblems(lines, { a: "abc" }).a).toMatch(/above zero/);
  });
  it("accepts part quantities up to what is left", () => {
    expect(selectionProblems(lines, { a: "4", b: "2.5" })).toEqual({});
  });
  it("makes the create request with thousandths and only the chosen lines", () => {
    const body = planInput({ part_id: "pt1", lines }, { b: "1.25" }, { planned_date: "2026-12-10", transporter_id: "", vehicle_no: " KA09 ", ship_to: "", notes: "" }, "client-id-1");
    expect(body).toEqual({
      id: "client-id-1", part_id: "pt1", planned_date: "2026-12-10", lines: [{ sales_line_id: "b", qty: 1250 }],
      transporter_id: null, vehicle_no: "KA09", ship_to: null, notes: null,
    });
  });
});

describe("dates", () => {
  const today = "2026-12-09";
  it("counts days between real dates only", () => {
    expect(daysBetween("2026-12-09", "2026-12-10")).toBe(1);
    expect(daysBetween("2026-12-31", "2027-01-01")).toBe(1);
    expect(daysBetween("2026-02-30", "2026-03-01")).toBeNull();
    expect(daysBetween("09-12-2026", "2026-12-10")).toBeNull();
  });
  it("keeps the planned date within 365 days either way", () => {
    expect(plannedDateProblem("2026-12-09", today)).toBeNull();
    expect(plannedDateProblem("2027-12-09", today)).toBeNull();
    expect(plannedDateProblem("2027-12-10", today)).toMatch(/365 days/);
    expect(plannedDateProblem("2025-12-08", today)).toMatch(/365 days/);
    expect(plannedDateProblem("", today)).toMatch(/Choose/);
  });
  it("refuses a dispatch date in the future", () => {
    expect(dispatchDateProblem("2026-12-09", today)).toBeNull();
    expect(dispatchDateProblem("2026-12-10", today)).toMatch(/future/);
    expect(dispatchDateProblem("", today)).toMatch(/Give/);
  });
  it("refuses a delivery date in the future or before the dispatch", () => {
    expect(deliveryDateProblem("2026-12-08", "2026-12-07", today)).toBeNull();
    expect(deliveryDateProblem("2026-12-06", "2026-12-07", today)).toMatch(/before the dispatch/);
    expect(deliveryDateProblem("2026-12-10", null, today)).toMatch(/future/);
  });
});

describe("the Dispatched form", () => {
  const f: ShipForm = { dispatch_date: "2026-12-09", transporter_id: "", vehicle_no: "", lr_no: "", lr_date: "", freight: "", freight_paid_by: "", packages: "", weight_note: "", note: "" };
  it("checks freight and packages as typed", () => {
    expect(shipProblems({ ...f, freight: "12.345", packages: "0" }, "2026-12-09", toPaise)).toEqual({ freight: expect.any(String), packages: "One or more." });
    expect(shipProblems({ ...f, freight: "1,500.50", packages: "3" }, "2026-12-09", toPaise)).toEqual({});
  });
  it("leaves out empty boxes so the dispatch keeps what it had", () => {
    expect(shipInput(f, 4, toPaise)).toEqual({ version: 4, dispatch_date: "2026-12-09" });
    expect(shipInput({ ...f, transporter_id: "t1", lr_no: " 4471 ", freight: "1500.5", freight_paid_by: "party", packages: "6", note: "own vehicle" }, 4, toPaise)).toEqual({
      version: 4, dispatch_date: "2026-12-09", transporter_id: "t1", lr_no: "4471", freight_paise: 150050, freight_paid_by: "party", packages: 6, note: "own vehicle",
    });
  });
  it("writes freight back for the box", () => {
    expect(freightText(150050)).toBe("1500.50");
    expect(freightText(null)).toBe("");
  });
});

describe("editing a dispatch", () => {
  const f: EditForm = { planned_date: "2026-12-09", transporter_id: "", vehicle_no: "", lr_no: "", lr_date: "", freight: "", freight_paid_by: "", packages: "", weight_note: "", ship_to: "", notes: "" };
  it("checks the planned date only when it changed", () => {
    expect(editProblems({ ...f, planned_date: "2024-01-01" }, "2024-01-01", "2026-12-09", toPaise)).toEqual({});
    expect(editProblems({ ...f, planned_date: "2028-01-01" }, "2026-12-09", "2026-12-09", toPaise).planned_date).toMatch(/365/);
  });
  it("sends only the fields that changed, a cleared box as null, lines only when given", () => {
    const opened = { ...f, vehicle_no: "KA01", lr_no: "L-1", freight: "200" };
    const body = editInput(opened, { ...opened, vehicle_no: " KA02 ", lr_no: "" }, 2, toPaise);
    expect(body).toEqual({ version: 2, vehicle_no: "KA02", lr_no: null });
    expect(editInput(opened, { ...opened, freight: "200.00" }, 2, toPaise)).toEqual({ version: 2 });
    expect(editInput(opened, { ...opened, freight: "250" }, 2, toPaise)).toEqual({ version: 2, freight_paise: 25000 });
    expect(editInput(f, f, 2, toPaise, [{ sales_line_id: "a", qty: 1000 }])).toEqual({ version: 2, lines: [{ sales_line_id: "a", qty: 1000 }] });
  });
  it("never writes back a field someone else changed: the untouched field is left out", () => {
    // Opened with LR "L-1"; someone else then set LR "L-9". Changing only the vehicle must not send lr_no.
    const opened = { ...f, lr_no: "L-1" };
    const body = editInput(opened, { ...opened, vehicle_no: "KA05" }, 7, toPaise);
    expect("lr_no" in body).toBe(false);
    expect(body.version).toBe(7);
  });
  it("recognises the server's clash message", () => {
    expect(isClash("someone else changed this dispatch. Open it again to see the latest.")).toBe(true);
    expect(isClash("the planned date must be within 365 days of today")).toBe(false);
    expect(isClash(null)).toBe(false);
  });
  it("reads edited lines: empty or zero takes a line off, and says whether anything changed", () => {
    const saved = [{ sales_line_id: "a", this_qty: 2000 }, { sales_line_id: "b", this_qty: 0 }];
    expect(editedLines({ a: "2", b: "" }, saved)).toEqual({ lines: [{ sales_line_id: "a", qty: 2000 }], changed: false });
    expect(editedLines({ a: "0", b: "1" }, saved)).toEqual({ lines: [{ sales_line_id: "b", qty: 1000 }], changed: true });
  });
  it("refuses edited lines over what this dispatch may hold, and an empty dispatch", () => {
    const part = [{ sales_line_id: "a", available_qty: 3000, unit: "Nos" }, { sales_line_id: "b", available_qty: 500, unit: null }];
    expect(editLineProblems(part, { a: "4", b: "" }).a).toBe("Only 3 Nos can go on this dispatch.");
    expect(editLineProblems(part, { a: "", b: "0" })[""]).toMatch(/at least one/);
    expect(editLineProblems(part, { a: "x" }).a).toMatch(/Enter a quantity/);
    expect(editLineProblems(part, { a: "3", b: "0.5" })).toEqual({});
  });
});

describe("labels", () => {
  it("says Tally invoice not made yet until a link exists", () => {
    expect(tallyChip(false)).toEqual({ label: "Tally invoice not made yet", tone: "warning" });
    expect(tallyChip(false, ["S-1"]).label).toBe("Tally invoice not made yet");
    expect(tallyChip(true, ["S-123"])).toEqual({ label: "Tally invoice S-123", tone: "success" });
    expect(tallyChip(true, ["S-1", "S-2", "S-3"]).label).toBe("Tally invoice S-1, S-2 +1");
    expect(tallyChip(true, []).label).toBe("Tally invoice made");
  });
  it("shows dispatch progress on confirmed orders, and on closed ones once goods went out", () => {
    expect(progressFor("partly_dispatched", "confirmed")).toEqual(["Partly dispatched", "info"]);
    expect(progressFor("not_dispatched", "confirmed")?.[0]).toBe("Not dispatched");
    expect(progressFor("not_dispatched", "closed")).toBeNull();
    expect(progressFor("dispatched", "closed")?.[0]).toBe("Dispatched");
    expect(progressFor("dispatched", "draft")).toBeNull();
    expect(progressFor(null, "confirmed")).toBeNull();
  });
  it("writes history as sentences", () => {
    expect(dsHistoryText("dispatch.created", { order: "SO/26-27/0004", lines: 2, planned_date: "2026-12-10" })).toBe("Planned: from SO/26-27/0004 · 2 lines · for 10-12-2026");
    expect(dsHistoryText("dispatch.dispatched", { dispatch_date: "2026-12-09", vehicle_no: "KA09", lr_no: "4471" })).toBe("Dispatched: 09-12-2026 · vehicle KA09 · LR 4471");
    expect(dsHistoryText("dispatch.delivered", { delivered_on: "2026-12-11", received_by: "Prakash" })).toBe("Delivered: 11-12-2026 · received by Prakash");
    expect(dsHistoryText("dispatch.changed", { changed: ["lr_no", "freight_paise"], lines_replaced: true })).toBe("Changed: lines, LR number, freight");
    expect(dsHistoryText("dispatch.cancelled", { reason: "Party asked to hold" })).toBe("Cancelled: Party asked to hold");
    expect(dsHistoryText("dispatch.packed", null)).toBe("Packed");
  });
});

describe("the order page", () => {
  const pd: PartDispatch = {
    lines: [{ line_id: "l1", planned_qty: 1000, dispatched_qty: 3000, delivered_qty: 2000, remaining_qty: 6000 }],
    dispatches: [
      { id: "d1", label: "DS/26-27/0001", status: "delivered", planned_date: null, dispatch_date: null, delivered_on: null, transporter: null, vehicle_no: null, lr_no: null, freight_paise: null, freight_paid_by: null },
      { id: "d2", label: "DS/26-27/0002", status: "dispatched", planned_date: null, dispatch_date: null, delivered_on: null, transporter: null, vehicle_no: null, lr_no: null, freight_paise: null, freight_paid_by: null },
      { id: "d3", label: "DS/26-27/0003", status: "planned", planned_date: null, dispatch_date: null, delivered_on: null, transporter: null, vehicle_no: null, lr_no: null, freight_paise: null, freight_paid_by: null },
    ],
    can_plan: true,
  };
  it("reads per-line dispatched and delivered quantities, zeros for a line with none", () => {
    expect(lineDispatch(pd, "l1")).toEqual({ planned: 1000, dispatched: 3000, delivered: 2000, remaining: 6000 });
    expect(lineDispatch(pd, "other")).toEqual({ planned: 0, dispatched: 0, delivered: 0, remaining: 0 });
    expect(lineDispatch(null, "l1").dispatched).toBe(0);
  });
  it("says why Cancel is not offered: delivered goods first, then live dispatches", () => {
    expect(cancelBlockedBy([{ dispatch: pd }])).toMatch(/delivered; close the order/);
    const live = { ...pd, dispatches: pd.dispatches.filter((x) => x.status !== "delivered") };
    expect(cancelBlockedBy([{ dispatch: live }])).toMatch(/Cancel or finish its dispatches/);
    const done = { ...pd, dispatches: [{ ...pd.dispatches[0]!, status: "cancelled" as const }] };
    expect(cancelBlockedBy([{ dispatch: done }, {}])).toBeNull();
  });
  it("lists only live linked Tally invoice numbers for the order page chip", () => {
    expect(liveInvoiceNumbers([
      { number: "S-401", deleted_in_tally: false, removed_in_tally: false },
      { number: "S-399", deleted_in_tally: false, removed_in_tally: true },
      { number: null, deleted_in_tally: false },
      { number: "S-300", deleted_in_tally: true },
    ])).toEqual(["S-401"]);
  });
  it("counts dispatches not yet delivered, for the close and cancel warnings", () => {
    expect(undeliveredCount([{ dispatch: pd }, { dispatch: null }, {}])).toBe(2);
  });
});

describe("where the section opens", () => {
  it("reads tab strings from other pages", () => {
    expect(startOf(null)).toEqual({ tab: "ready", view: { page: "tabs" } });
    expect(startOf("transporters").tab).toBe("transporters");
    expect(startOf("plan:pt9")).toEqual({ tab: "ready", view: { page: "tabs" }, part: "pt9" });
    expect(startOf("ds:abc").view).toEqual({ page: "dispatch", id: "abc" });
    expect(startOf("pick:a,b").view).toEqual({ page: "picklist", ids: ["a", "b"] });
    expect(startOf("nonsense").tab).toBe("ready");
  });
});
