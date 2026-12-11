// Shapes of the Sales & Orders API (server/crates/vk-server/src/api/sales.rs).
// Quantities are thousandths of the unit, money is paise, rates are basis points.
// Money fields are null when the person may not see prices in that company.

import type { Freshness } from "../Tally";
import type { GstMode } from "../products/prices";
import type { DispatchProgress, PartDispatch } from "../dispatch/types";

export type Kind = "enquiry" | "quotation" | "order" | "return";
export type DocStatus =
  | "draft" | "open" | "quoted" | "lost" | "sent" | "accepted" | "submitted" | "waiting_approval"
  | "confirmed" | "received" | "closed" | "cancelled";
export type Progress = "not_invoiced" | "partly_invoiced" | "invoiced";
export type Ref = { id: string; name: string | null };
export type Totals = { before_gst: number; gst: number; with_gst: number };
/** Why an order waits for approval. Older servers sent plain text. `figures` is null when the
 *  person may not see the amounts behind the reason. */
export type ApprovalReason = string | {
  kind: "credit_limit" | "overdue" | "phone_price" | "mrp" | "quotation_expired" | "backdated" | "other" | string;
  part_id: string | null; workspace_id: string | null; text: string; figures: Record<string, unknown> | null;
};

export type DocSummary = {
  id: string; kind: Kind; label: string; number: number; revision: number; status: DocStatus; progress: Progress | null;
  doc_date: string; valid_until: string | null; expired: boolean; follow_up_on: string | null;
  companies: (string | null)[]; parties: string[]; totals: Totals | null;
  salesperson: Ref | null; created_by: Ref; created_at: number; offline: boolean; approval_reasons: ApprovalReason[]; version: number;
  /** The ID of the newer revision or document that replaced this one. */
  replaced_by?: string | null;
  /** Phase 5b: orders only (null otherwise); absent from older servers. */
  dispatch_progress?: DispatchProgress | null;
};

export type FreeStock = { tally_qty: number | null; on_orders_qty: number; free_qty: number | null; freshness: Freshness };

export type DocLine = {
  id: string; line_no: number; product: { id: string; name: string; tally_item: string | null }; unit: string | null;
  qty: number; free_qty: number; gst_mode: GstMode; gst_rate_bp: number | null;
  list_rate_paise: number | null; rate_paise: number | null; discount_bp: number | null;
  scheme_id: string | null; scheme_text: string | null;
  price_changed: boolean; phone_price?: boolean; price_changed_by: Ref | null; price_changed_at: number | null; price_reason: string | null;
  amount_paise: number | null; gst_paise: number | null; note: string | null;
  invoiced_qty: number; remaining_qty: number; free_stock: FreeStock | null;
};

export type InvoiceLink = {
  voucher_guid: string; number: string | null; date: string | null; voucher_type: string | null; amount_paise: number | null;
  deleted_in_tally: boolean; cancelled_in_tally?: boolean; removed_in_tally?: boolean; confirmed_by: string | null; confirmed_at: number;
};

export type DocPart = {
  id: string; company: Ref; party: { id: string; name: string }; invoice_guid: string | null; sees_prices: boolean;
  lines: DocLine[]; totals: Totals | null; tally_invoice_made: boolean; links: InvoiceLink[];
  /** Returns: the Tally invoice the goods came on. `missing` when it is no longer in the Tally data. */
  invoice?: { guid: string; number: string | null; date: string | null; amount_paise: number | null; missing?: boolean } | null;
  /** Phase 5b: what has been dispatched of this part (orders only; null on other kinds). */
  dispatch?: PartDispatch | null;
  /** Phase 5d: active files kept for this document in this part's company; null without attachments.view there. */
  attachments_count?: number | null;
};

/** A linked document; `visible` false (label null) when this person may not open it. */
export type DocRef = { id: string; kind: Kind | null; label: string | null; status: DocStatus | null; visible?: boolean } | null;

export type Can = {
  edit: boolean; submit: boolean; approve: boolean; cancel: boolean; convert_to_quotation: boolean; convert_to_order: boolean;
  revise: boolean; lose: boolean; receive: boolean; close: boolean; link_invoices: boolean;
};

export type HistoryRow = { action: string; at: number; by: string | null; detail: Record<string, unknown> | null };

export type Doc = Omit<DocSummary, "replaced_by"> & {
  /** Phase 5d: active files over the companies whose parts this person sees; null when none are shown. */
  attachments_count?: number | null;
  parts: DocPart[]; hidden_parts: number; fy: string; notes: string | null; return_reason: string | null;
  source: DocRef; replaced_by: DocRef; submitted_at: number | null; updated_at: number;
  approved_by: Ref | null; approved_at: number | null; approval_note: string | null;
  received_by: Ref | null; received_at: number | null;
  cancel_reason: string | null; cancelled_by: Ref | null; cancelled_at: number | null;
  history: HistoryRow[]; can: Can;
};

export type DocList = { docs: DocSummary[]; can_create: boolean };

export type PendingLine = {
  doc_id: string; label: string; doc_date: string; company: Ref; party: { id: string; name: string }; line_id: string;
  product: { id: string; name: string }; unit: string | null; qty: number; free_qty: number; invoiced_qty: number; remaining_qty: number;
  free_stock: FreeStock;
};

export type SchemeKind = "slab" | "discount" | "free";
export type Scheme = {
  id: string; party_id: string | null; group_id: string | null; product_id: string | null; kind: SchemeKind; min_qty: number;
  rate_paise: number | null; gst_mode: GstMode | null; discount_bp: number | null; buy_qty: number | null; free_qty: number | null;
  valid_from: string | null; valid_to: string | null; note: string | null; archived: boolean; text: string;
  party?: { id: string; name: string } | null; group?: { id: string; name: string } | null; product?: { id: string; name: string } | null;
  best?: boolean; effective_before_gst_paise?: number | null; free_for_qty?: number;
};

export type QuotePrice = {
  price_paise: number | null; gst_mode: GstMode; before_gst_paise: number | null; with_gst_paise: number | null;
  from: "party" | "party_list" | "group_list" | "default_list"; list: { id: string; name: string } | null; starts_on: string | null;
};

export type Quote = {
  company: { id: string; name: string };
  product: { id: string; name: string; unit: string | null; gst_rate_bp: number | null; mrp_paise: number | null; hidden: boolean };
  qty: number; sees_prices: boolean; free_stock: FreeStock; free_qty: number;
  /** Without prices only { applies, free_qty, text } is sent. */
  scheme: (Partial<Scheme> & { text: string; applies?: boolean }) | null;
  // Only when the person sees prices:
  price?: QuotePrice | null; schemes?: Scheme[]; gst_mode?: GstMode; list_rate_paise?: number | null; rate_paise?: number | null;
  discount_bp?: number; amount_paise?: number | null; previous?: import("../products/prices").Previous;
};

export type InvoiceSuggestion = {
  voucher_guid: string; number: string | null; date: string; voucher_type: string; amount_paise: number; matching_products: number;
  items: { item: string; qty: number; unit: string | null; rate_paise: number | null; amount_paise: number }[];
};
export type Invoices = {
  doc_id: string; label: string; kind: Kind; status: DocStatus; freshness_note: string;
  parts: { part_id: string; company: Ref; party: { id: string; name: string }; ledger: string | null; links: InvoiceLink[]; suggestions: InvoiceSuggestion[]; can_decide: boolean;
    /** Vouchers someone marked "Not this one"; they can still be linked after all. */
    rejected?: { voucher_guid: string; number: string | null; date: string | null; amount_paise: number | null; decided_by_name: string | null; decided_at: number }[] }[];
};
