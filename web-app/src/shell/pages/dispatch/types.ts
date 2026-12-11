// Shapes of the Dispatch API (server/crates/vk-server/src/api/dispatch.rs).
// Quantities are thousandths of the unit, freight is paise. Nothing here writes to Tally.

import type { FreeStock, Ref } from "../sales/types";

export type DispatchStatus = "planned" | "packed" | "dispatched" | "delivered" | "cancelled" | "returned_undelivered";
export type DispatchProgress = "not_dispatched" | "partly_dispatched" | "dispatched";
export type Person = { id: string; name: string | null } | null;
export type ProductRef = { id: string; name: string; tally_item: string | null };

export type Transporter = {
  id: string; workspace_id: string; name: string; phone: string | null; gstin: string | null; vehicles_note: string | null;
  archived: boolean; archived_at: number | null; created_at: number;
};
export type TransporterList = { transporters: Transporter[]; can_edit: boolean };

export type ReadyLine = {
  sales_line_id: string; line_no: number; product: ProductRef; unit: string | null;
  ordered_qty: number; qty: number; free_qty: number; planned_qty: number; dispatched_qty: number; remaining_qty: number;
  free_stock: FreeStock | null;
};
export type ReadyPart = {
  part_id: string; order: { id: string; label: string; doc_date: string }; company: Ref; party: { id: string; name: string };
  salesperson: Person; ship_to: string | null; tally_invoice_made: boolean; tally_invoice_numbers: string[]; can_create: boolean;
  lines: ReadyLine[];
};
export type ReadyList = { parts: ReadyPart[]; can_create: boolean; /** More than 500 parts: the oldest 500 are sent. */ truncated?: boolean };

export type DispatchRow = {
  id: string; label: string; status: DispatchStatus; planned_date: string | null; dispatch_date: string | null; delivered_on: string | null;
  company: Ref; party: { id: string; name: string }; order: { id: string; label: string; status: string; doc_date?: string }; part_id: string;
  transporter: Ref | null; vehicle_no: string | null; lr_no: string | null; lines_count: number;
  tally_invoice_made: boolean; tally_invoice_numbers: string[]; version: number;
};
export type DispatchList = { dispatches: DispatchRow[]; can_create: boolean };

export type DispatchLine = {
  id?: string; sales_line_id: string; line_no: number; product: ProductRef; unit: string | null;
  ordered_qty: number; qty: number; free_qty: number; elsewhere_qty: number; this_qty: number; available_qty: number;
  free_stock: FreeStock | null;
};
export type DispatchCan = { edit: boolean; edit_lines: boolean; pack: boolean; dispatch: boolean; deliver: boolean; return: boolean; cancel: boolean };
export type DispatchHistory = { action: string; at: number; by: string | null; detail: Record<string, unknown> | null };

export type Dispatch = DispatchRow & {
  fy: string; number: number; lr_date: string | null; freight_paise: number | null; freight_paid_by: "us" | "party" | null;
  packages: number | null; weight_note: string | null; ship_to: string | null; notes: string | null;
  received_by: string | null; delivery_note: string | null; cancel_reason: string | null; cancelled_by: Person; cancelled_at: number | null;
  created_by: Person; created_at: number; updated_by: Person; updated_at: number; salesperson: Person;
  tally_invoice: { made: boolean; numbers: string[] };
  lines: DispatchLine[]; part_lines: DispatchLine[]; history: DispatchHistory[]; can: DispatchCan;
  /** Phase 5d: active files (delivery copies, damage photos); null without attachments.view. */
  attachments_count?: number | null;
};

export type PickLine = { sales_line_id: string; product: ProductRef; unit: string | null; qty: number; free_stock: FreeStock | null };
export type PickDispatch = {
  id: string; label: string; status: DispatchStatus; planned_date: string | null; company: Ref; party: { id: string; name: string };
  order: { id: string; label: string }; ship_to: string | null; transporter: Ref | null; vehicle_no: string | null; notes: string | null;
  tally_invoice_made: boolean; lines: PickLine[];
};
export type PickTotal = { company: Ref; product: ProductRef; unit: string | null; free_stock: FreeStock | null; qty: number };
export type PickList = { date: string | null; generated_at: number; dispatches: PickDispatch[]; totals: PickTotal[] };

/** What the order page gets per part (sales.rs `dispatch`); null on documents that are not orders. */
export type PartDispatch = {
  lines: { line_id: string; planned_qty: number; dispatched_qty: number; delivered_qty: number; remaining_qty: number }[];
  dispatches: {
    id: string; label: string; status: DispatchStatus; planned_date: string | null; dispatch_date: string | null; delivered_on: string | null;
    transporter: Ref | null; vehicle_no: string | null; lr_no: string | null; freight_paise: number | null; freight_paid_by: "us" | "party" | null;
  }[];
  can_plan: boolean;
};
