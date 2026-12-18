// Shapes of the Purchases API (server/crates/vk-server/src/api/purchases.rs). Money in paise,
// quantities in thousandths, rates in basis points, dates YYYY-MM-DD.

export type Status = "reading" | "to_check" | "ready" | "read_failed" | "discarded";
export type BillKind = "goods" | "expense";
export type Who = { id: string; name: string | null };
export type Company = { id: string; name: string | null };

export type BillSummary = {
  id: string;
  status: Status;
  kind: BillKind;
  company: Company | null;
  supplier_name: string | null;
  supplier_gstin: string | null;
  supplier_ledger: string | null;
  bill_no: string | null;
  bill_date: string | null;
  total: number | null;
  page_count: number;
  checks_summary: { block: number; warn: number };
  created_by: Who;
  created_at: number;
  version: number;
  /** Not sent by the list today; shown when the server includes it (see listState). */
  read_error?: string | null;
  /** Not sent by the list today; shown when the server includes it (see listState). */
  discard_reason?: string | null;
};

export type BillList = { bills: BillSummary[]; can_create: boolean; reading_available: boolean };

/** What a printed column means. "extra": kept under its heading as printed. */
export type Field =
  | "description" | "hsn" | "qty" | "unit" | "rate" | "discount" | "gst_rate" | "taxable" | "tax" | "amount"
  | "batch" | "expiry" | "mrp" | "free_qty" | "serial" | "model" | "colour" | "size" | "extra";

export type Column = { position?: number; heading: string; field: Field };

export type Line = {
  line_no: number;
  description: string | null;
  hsn: string | null;
  qty: number | null;
  unit: string | null;
  rate: number | null;
  discount_bp: number | null;
  discount: number | null;
  gst_rate_bp: number | null;
  taxable: number | null;
  tax: number | null;
  amount: number | null;
  stock_item: string | null;
  /** How the stock item was found: remembered for this supplier, same name in Tally, or chosen. */
  stock_item_source: "map" | "name" | "person" | null;
  ledger: string | null;
  batch: string | null;
  expiry: string | null;
  mrp: number | null;
  free_qty: number | null;
  serial: string | null;
  /** Custom columns by heading; model, colour and size by those names. */
  extra: Record<string, string>;
  /** Fields (or headings, for custom columns) the reader was unsure of. */
  unsure: string[];
};

export type Check = {
  code: string;
  level: "block" | "warn";
  message: string;
  lines?: number[];
  fields?: string[];
  details?: unknown;
  other_bill_id?: string;
  other_status?: string;
};

export type FileRow = {
  id: string; workspace_id: string; mime: string; file_name: string; size_bytes: number;
  width: number | null; height: number | null; created_at: number; url: string;
};

export type At = { by: Who; at: number } | null;

export type Bill = BillSummary & {
  source: "camera" | "upload";
  entry_workspace: Company;
  buyer_gstin: string | null;
  irn: string | null;
  from_qr: boolean;
  qr: Record<string, unknown> | null;
  taxable: number | null;
  cgst: number | null;
  sgst: number | null;
  igst: number | null;
  cess: number | null;
  other_charges: number | null;
  round_off: number | null;
  godown: string | null;
  godowns: string[];
  notes: string | null;
  checked: At;
  ready: At;
  discarded: { by: Who; at: number; reason: string | null } | null;
  read: { started_at: number | null; started_by: Who | null; read_at: number | null; model: string | null; error: string | null };
  unsure_fields: string[];
  columns: Column[];
  lines: Line[];
  checks: Check[];
  files: FileRow[];
  offline: boolean;
  written_at: string | null;
  updated_at: number;
  can: { edit: boolean; read: boolean; add_pages: boolean; ready: boolean; reopen: boolean; discard: boolean };
};

export type Settings = {
  reading_enabled: boolean;
  reading_available: boolean;
  model: string;
  key_set: boolean;
  key_last4: string | null;
  can_change: boolean;
  default_godowns: { workspace_id: string; company: string | null; godown: string | null; godowns: string[] }[];
};
