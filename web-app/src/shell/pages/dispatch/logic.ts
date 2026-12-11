// Dispatch rules that are not about how things look: names and tones of statuses, the Tally
// invoice chip, what is left to dispatch, checking dates and quantities as typed, and turning
// the forms into the requests the server takes. Kept free of React so it can be tested.
// Nothing here writes to Tally; dispatch never does.

import { parseQty, qtyText } from "../sales/logic";
import type { DispatchProgress, DispatchStatus, PartDispatch, ReadyLine, ReadyPart } from "./types";

type Tone = "neutral" | "success" | "warning" | "danger" | "info";

// ---------- names ----------

export const DS_STATUS: Record<DispatchStatus, [string, Tone]> = {
  planned: ["Planned", "info"],
  packed: ["Packed", "info"],
  dispatched: ["Dispatched", "warning"],
  delivered: ["Delivered", "success"],
  cancelled: ["Cancelled", "neutral"],
  returned_undelivered: ["Returned undelivered", "danger"],
};

/** The statuses for the list's filter, in the order goods move. */
export const DS_STATUSES: DispatchStatus[] = ["planned", "packed", "dispatched", "delivered", "cancelled", "returned_undelivered"];

export const DS_PROGRESS: Record<DispatchProgress, [string, Tone]> = {
  not_dispatched: ["Not dispatched", "neutral"],
  partly_dispatched: ["Partly dispatched", "info"],
  dispatched: ["Dispatched", "success"],
};

/** Planned, packed or on the way: still holds quantity and may still change. */
export function isActive(s: DispatchStatus): boolean {
  return s === "planned" || s === "packed" || s === "dispatched";
}

/** The order list shows dispatch progress only once an order is confirmed (or closed after some went out). */
export function progressFor(p: DispatchProgress | null | undefined, status: string): [string, Tone] | null {
  if (!p) return null;
  if (status === "confirmed") return DS_PROGRESS[p];
  if (status === "closed" && p !== "not_dispatched") return DS_PROGRESS[p];
  return null;
}

/** "Tally invoice not made yet" (warning) until a confirmed link exists, then its numbers. */
export function tallyChip(made: boolean, numbers: string[] = []): { label: string; tone: Tone } {
  if (!made) return { label: "Tally invoice not made yet", tone: "warning" };
  const n = numbers.filter(Boolean);
  if (!n.length) return { label: "Tally invoice made", tone: "success" };
  return { label: `Tally invoice ${n.slice(0, 2).join(", ")}${n.length > 2 ? ` +${n.length - 2}` : ""}`, tone: "success" };
}

const HISTORY: Record<string, string> = {
  "dispatch.created": "Planned",
  "dispatch.changed": "Changed",
  "dispatch.packed": "Packed",
  "dispatch.dispatched": "Dispatched",
  "dispatch.delivered": "Delivered",
  "dispatch.cancelled": "Cancelled",
  "dispatch.returned": "Returned undelivered",
};

const FIELD: Record<string, string> = {
  planned_date: "planned date", dispatch_date: "dispatch date", transporter_id: "transporter", vehicle_no: "vehicle", lr_no: "LR number",
  lr_date: "LR date", freight_paise: "freight", freight_paid_by: "freight paid by", packages: "packages", weight_note: "weight", ship_to: "ship to", notes: "notes",
};

/** One history row as a sentence, e.g. "Dispatched: 12-12-2026 · LR 4471". */
export function dsHistoryText(action: string, detail: Record<string, unknown> | null): string {
  const d = detail ?? {};
  const head = HISTORY[action] ?? action.replace(/^dispatch\./, "").replace(/_/g, " ");
  const bits: string[] = [];
  const date = (k: string) => (typeof d[k] === "string" ? dmyIso(d[k] as string) : null);
  if (action === "dispatch.created") {
    if (typeof d.order === "string") bits.push(`from ${d.order}`);
    if (typeof d.lines === "number") bits.push(`${d.lines} line${d.lines === 1 ? "" : "s"}`);
    if (date("planned_date")) bits.push(`for ${date("planned_date")}`);
  }
  if (action === "dispatch.changed") {
    const changed = Array.isArray(d.changed) ? (d.changed as unknown[]).filter((x): x is string => typeof x === "string").map((k) => FIELD[k] ?? k) : [];
    if (d.lines_replaced === true) changed.unshift("lines");
    if (changed.length) bits.push(changed.join(", "));
  }
  if (action === "dispatch.dispatched") {
    if (date("dispatch_date")) bits.push(date("dispatch_date")!);
    if (typeof d.vehicle_no === "string" && d.vehicle_no) bits.push(`vehicle ${d.vehicle_no}`);
    if (typeof d.lr_no === "string" && d.lr_no) bits.push(`LR ${d.lr_no}`);
  }
  if (action === "dispatch.delivered") {
    if (date("delivered_on")) bits.push(date("delivered_on")!);
    if (typeof d.received_by === "string" && d.received_by) bits.push(`received by ${d.received_by}`);
  }
  if (typeof d.reason === "string" && d.reason) bits.push(d.reason);
  if (typeof d.note === "string" && d.note) bits.push(d.note);
  return bits.length ? `${head}: ${bits.join(" · ")}` : head;
}

function dmyIso(iso: string): string {
  return iso.length >= 10 ? `${iso.slice(8, 10)}-${iso.slice(5, 7)}-${iso.slice(0, 4)}` : iso;
}

// ---------- dates ----------

const ISO = /^\d{4}-\d{2}-\d{2}$/;

function dayNumber(iso: string): number | null {
  if (!ISO.test(iso)) return null;
  const t = Date.UTC(Number(iso.slice(0, 4)), Number(iso.slice(5, 7)) - 1, Number(iso.slice(8, 10)));
  const back = new Date(t).toISOString().slice(0, 10);
  return back === iso ? Math.round(t / 86_400_000) : null;
}

/** Whole days from a to b (b later is positive), or null when either is not a real date. */
export function daysBetween(a: string, b: string): number | null {
  const x = dayNumber(a);
  const y = dayNumber(b);
  return x == null || y == null ? null : y - x;
}

export const MAX_PLAN_DAYS = 365;

/** The planned date: a real date within a year either way of today (the server's rule). */
export function plannedDateProblem(date: string, today: string): string | null {
  if (!date) return "Choose the planned date.";
  const gap = daysBetween(today, date);
  if (gap == null) return "Enter the date as DD-MM-YYYY.";
  if (Math.abs(gap) > MAX_PLAN_DAYS) return `The planned date must be within ${MAX_PLAN_DAYS} days of today.`;
  return null;
}

/** The dispatch date: required, not in the future. */
export function dispatchDateProblem(date: string, today: string): string | null {
  if (!date) return "Give the dispatch date.";
  const gap = daysBetween(today, date);
  if (gap == null) return "Enter the date as DD-MM-YYYY.";
  if (gap > 0) return "The dispatch date cannot be in the future.";
  return null;
}

/** The delivery date: required, not in the future, not before the goods left. */
export function deliveryDateProblem(date: string, dispatchDate: string | null, today: string): string | null {
  if (!date) return "Give the delivery date.";
  const gap = daysBetween(today, date);
  if (gap == null) return "Enter the date as DD-MM-YYYY.";
  if (gap > 0) return "The delivery date cannot be in the future.";
  if (dispatchDate && (daysBetween(dispatchDate, date) ?? 0) < 0) return "The delivery date cannot be before the dispatch date.";
  return null;
}

// ---------- quantities: what is left and what is chosen ----------

/** Ordered (with free) less what live dispatches hold: never below zero. */
export function remaining(ordered: number, planned: number, dispatched: number): number {
  return Math.max(0, ordered - planned - dispatched);
}

/** Typed quantity per sales line; a line not in the map is not chosen. */
export type Selection = Record<string, string>;

/** Every line of the part chosen with all that is left. */
export function selectAll(lines: Pick<ReadyLine, "sales_line_id" | "remaining_qty">[]): Selection {
  return Object.fromEntries(lines.map((l) => [l.sales_line_id, qtyText(l.remaining_qty)]));
}

/** Problems with the chosen lines, by sales line id ("" for the whole selection). */
export function selectionProblems(lines: Pick<ReadyLine, "sales_line_id" | "remaining_qty" | "unit" | "product">[], sel: Selection): Record<string, string> {
  const out: Record<string, string> = {};
  const chosen = lines.filter((l) => l.sales_line_id in sel);
  if (!chosen.length) out[""] = "Choose at least one line to dispatch.";
  for (const l of chosen) {
    const q = parseQty(sel[l.sales_line_id] ?? "");
    if (q == null) out[l.sales_line_id] = "Enter a quantity above zero.";
    else if (q > l.remaining_qty) out[l.sales_line_id] = `Only ${qtyText(l.remaining_qty)}${l.unit ? ` ${l.unit}` : ""} is left to dispatch.`;
  }
  return out;
}

export type PlanForm = { planned_date: string; transporter_id: string; vehicle_no: string; ship_to: string; notes: string };

/** The POST /dispatch body. `id` is made on this device so a request sent twice makes one dispatch. */
export function planInput(part: Pick<ReadyPart, "part_id" | "lines">, sel: Selection, f: PlanForm, id: string) {
  const lines = part.lines
    .filter((l) => l.sales_line_id in sel)
    .map((l) => ({ sales_line_id: l.sales_line_id, qty: parseQty(sel[l.sales_line_id] ?? "") ?? 0 }));
  return {
    id,
    part_id: part.part_id,
    planned_date: f.planned_date || null,
    lines,
    transporter_id: f.transporter_id || null,
    vehicle_no: f.vehicle_no.trim() || null,
    ship_to: f.ship_to.trim() || null,
    notes: f.notes.trim() || null,
  };
}

// ---------- the action forms ----------

export type ShipForm = {
  dispatch_date: string; transporter_id: string; vehicle_no: string; lr_no: string; lr_date: string;
  freight: string; freight_paid_by: "" | "us" | "party"; packages: string; weight_note: string; note: string;
};

/** Problems with the "Dispatched" form, by field. */
export function shipProblems(f: ShipForm, today: string, toPaise: (s: string) => number | null): Record<string, string> {
  const out: Record<string, string> = {};
  const d = dispatchDateProblem(f.dispatch_date, today);
  if (d) out.dispatch_date = d;
  if (f.lr_date && daysBetween(today, f.lr_date) == null) out.lr_date = "Enter the date as DD-MM-YYYY.";
  if (f.freight.trim() && toPaise(f.freight) == null) out.freight = "Enter rupees, like 1500 or 1500.50.";
  if (f.packages.trim() && !/^\d{1,7}$/.test(f.packages.trim())) out.packages = "Enter a whole number.";
  else if (f.packages.trim() && Number(f.packages) < 1) out.packages = "One or more.";
  return out;
}

/** The POST /dispatch/{id}/dispatch body. Empty boxes are left out so the dispatch keeps what it had. */
export function shipInput(f: ShipForm, version: number, toPaise: (s: string) => number | null) {
  const body: Record<string, unknown> = { version, dispatch_date: f.dispatch_date };
  if (f.transporter_id) body.transporter_id = f.transporter_id;
  if (f.vehicle_no.trim()) body.vehicle_no = f.vehicle_no.trim();
  if (f.lr_no.trim()) body.lr_no = f.lr_no.trim();
  if (f.lr_date) body.lr_date = f.lr_date;
  if (f.freight.trim()) body.freight_paise = toPaise(f.freight);
  if (f.freight_paid_by) body.freight_paid_by = f.freight_paid_by;
  if (f.packages.trim()) body.packages = Number(f.packages.trim());
  if (f.weight_note.trim()) body.weight_note = f.weight_note.trim();
  if (f.note.trim()) body.note = f.note.trim();
  return body;
}

/** Rupees as they go back in the freight box ("1500.50"), or "". */
export function freightText(paise: number | null | undefined): string {
  if (paise == null) return "";
  return `${Math.trunc(paise / 100)}.${String(Math.abs(paise % 100)).padStart(2, "0")}`;
}

// ---------- the order page ----------

/** Per order line: what is planned, dispatched and delivered (zeros when nothing yet). */
export function lineDispatch(pd: PartDispatch | null | undefined, lineId: string) {
  const l = pd?.lines.find((x) => x.line_id === lineId);
  return { planned: l?.planned_qty ?? 0, dispatched: l?.dispatched_qty ?? 0, delivered: l?.delivered_qty ?? 0, remaining: l?.remaining_qty ?? 0 };
}

/** Planned, packed or dispatched (not yet delivered) on an order: closing it gets a warning. */
export function undeliveredCount(parts: { dispatch?: PartDispatch | null }[]): number {
  return parts.reduce((n, p) => n + (p.dispatch?.dispatches.filter((d) => isActive(d.status)).length ?? 0), 0);
}

// ---------- where the section opens ----------

export type DsTab = "ready" | "dispatches" | "transporters" | "picklists";
export type DsView =
  | { page: "tabs" }
  | { page: "dispatch"; id: string }
  | { page: "picklist"; date?: string; ids?: string[]; from?: string };

/** The Shell passes a tab string: a tab name, "plan:<part_id>" (Ready, that part open),
 *  "ds:<dispatch id>" or "pick:<id,id>". */
export function startOf(tab: string | null): { tab: DsTab; view: DsView; part?: string } {
  if (tab?.startsWith("plan:")) return { tab: "ready", view: { page: "tabs" }, part: tab.slice(5) };
  if (tab?.startsWith("ds:")) return { tab: "dispatches", view: { page: "dispatch", id: tab.slice(3) } };
  if (tab?.startsWith("pick:")) return { tab: "picklists", view: { page: "picklist", ids: tab.slice(5).split(",").filter(Boolean) } };
  const t = (["ready", "dispatches", "transporters", "picklists"].includes(tab ?? "") ? tab : "ready") as DsTab;
  return { tab: t, view: { page: "tabs" } };
}

// ---------- changing a planned or packed dispatch ----------

export type EditForm = {
  planned_date: string; transporter_id: string; vehicle_no: string; lr_no: string; lr_date: string; freight: string;
  freight_paid_by: "" | "us" | "party"; packages: string; weight_note: string; ship_to: string; notes: string;
};

/** Problems with the edit form, by field. The planned date is checked only when it changed (as the server does). */
export function editProblems(f: EditForm, oldPlanned: string | null, today: string, toPaise: (s: string) => number | null): Record<string, string> {
  const out: Record<string, string> = {};
  if (f.planned_date !== (oldPlanned ?? "")) {
    const p = f.planned_date ? plannedDateProblem(f.planned_date, today) : null;
    if (p) out.planned_date = p;
  }
  if (f.lr_date && daysBetween(today, f.lr_date) == null) out.lr_date = "Enter the date as DD-MM-YYYY.";
  if (f.freight.trim() && toPaise(f.freight) == null) out.freight = "Enter rupees, like 1500 or 1500.50.";
  if (f.packages.trim() && (!/^\d{1,7}$/.test(f.packages.trim()) || Number(f.packages) < 1)) out.packages = "Enter a whole number, one or more.";
  return out;
}

/** The PATCH body: only the fields that differ from what the dialog opened with (an empty box
 *  clears that field), so a save never writes back someone else's change to another field.
 *  Lines only when given. `version` is the one the dialog opened with, never a newer one. */
export function editInput(initial: EditForm, f: EditForm, version: number, toPaise: (s: string) => number | null, lines?: { sales_line_id: string; qty: number }[]) {
  const t = (v: string) => v.trim() || null;
  const value: Record<keyof EditForm, (x: EditForm) => unknown> = {
    planned_date: (x) => x.planned_date || null,
    transporter_id: (x) => x.transporter_id || null,
    vehicle_no: (x) => t(x.vehicle_no),
    lr_no: (x) => t(x.lr_no),
    lr_date: (x) => x.lr_date || null,
    freight: (x) => (x.freight.trim() ? toPaise(x.freight) : null),
    freight_paid_by: (x) => x.freight_paid_by || null,
    packages: (x) => (x.packages.trim() ? Number(x.packages.trim()) : null),
    weight_note: (x) => t(x.weight_note),
    ship_to: (x) => t(x.ship_to),
    notes: (x) => t(x.notes),
  };
  const body: Record<string, unknown> = { version };
  for (const k of Object.keys(value) as (keyof EditForm)[]) {
    const now = value[k](f);
    if (now !== value[k](initial)) body[k === "freight" ? "freight_paise" : k] = now;
  }
  if (lines) body.lines = lines;
  return body;
}

/** Whether a save failed because someone else changed the dispatch first (the server's 409 text). */
export function isClash(message: string | null | undefined): boolean {
  return !!message && /changed this dispatch/i.test(message);
}

/** Lines typed in the edit form -> request lines (only those above zero), and whether they differ from what is saved. */
export function editedLines(sel: Selection, saved: { sales_line_id: string; this_qty: number }[]): { lines: { sales_line_id: string; qty: number }[]; changed: boolean } {
  const lines = Object.entries(sel)
    .map(([sales_line_id, v]) => ({ sales_line_id, qty: typedQty(v) }))
    .filter((l) => l.qty !== 0);
  const before = new Map(saved.filter((l) => l.this_qty > 0).map((l) => [l.sales_line_id, l.this_qty]));
  const changed = lines.length !== before.size || lines.some((l) => before.get(l.sales_line_id) !== l.qty);
  return { lines, changed };
}

/** A typed quantity where blank or zero means "not on this dispatch" (0) and nonsense is -1. */
function typedQty(v: string): number {
  if (/^\s*0*(\.0*)?\s*$/.test(v)) return 0;
  return parseQty(v) ?? -1;
}

/** Problems with the edited lines, by sales line id ("" for the whole dispatch). */
export function editLineProblems(partLines: { sales_line_id: string; available_qty: number; unit: string | null }[], sel: Selection): Record<string, string> {
  const out: Record<string, string> = {};
  let any = false;
  for (const l of partLines) {
    const q = typedQty(sel[l.sales_line_id] ?? "");
    if (q === 0) continue;
    any = true;
    if (q < 0) out[l.sales_line_id] = "Enter a quantity, or leave it empty.";
    else if (q > l.available_qty) out[l.sales_line_id] = `Only ${qtyText(l.available_qty)}${l.unit ? ` ${l.unit}` : ""} can go on this dispatch.`;
  }
  if (!any) out[""] = "Keep at least one line, or cancel the dispatch instead.";
  return out;
}

/** Why an order's Cancel is not offered because of its dispatches (the server's rule, read from
 *  the parts the person can see): delivered goods, or dispatches planned, packed or on the way. */
export function cancelBlockedBy(parts: { dispatch?: PartDispatch | null }[]): string | null {
  const all = parts.flatMap((p) => p.dispatch?.dispatches ?? []);
  if (all.some((d) => d.status === "delivered")) return "Goods were delivered; close the order instead.";
  if (all.some((d) => isActive(d.status))) return "Cancel or finish its dispatches first.";
  return null;
}

/** Numbers of the live Tally invoices linked to an order part (removed ones are not counted). */
export function liveInvoiceNumbers(links: { number: string | null; removed_in_tally?: boolean; deleted_in_tally: boolean }[]): string[] {
  return links.filter((l) => !(l.removed_in_tally ?? l.deleted_in_tally)).map((l) => l.number).filter((n): n is string => !!n);
}
