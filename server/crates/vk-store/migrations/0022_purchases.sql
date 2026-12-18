-- Purchase bill by scan, P1: scan, read and check supplier bills. Nothing is written to Tally.
--
-- Tarun's approval (18 Dec 2026, purchase scan plan, all 10 recommendations):
-- - A person photographs (or uploads) a supplier's bill. The server reads the GST e-invoice QR code
--   when there is one, and, when the Owner has turned reading on and saved an API key, has Claude
--   read the pages. A person checks the result and marks the bill ready. Pushing a ready bill into
--   Tally is P2 (a later change); nothing here writes to Tally.
-- - A bill lives at organisation level, like a sales document: the company (business) it belongs
--   to is found from the buyer GSTIN printed on it, so workspace_id is empty until then. The pages
--   are attachments (target kind 'purchase_bill') filed in the business the bill was scanned
--   through (entry_workspace_id).
-- - Money is paise, quantities thousandths, rates basis points, dates YYYY-MM-DD.
-- - Bills are never deleted: a discarded bill keeps who, when and why.
-- - What a person corrects is remembered per supplier (by GSTIN): the Tally stock item for a line
--   description (per company) and the field a printed column heading means.
--
-- The API key for reading is kept in purchase_settings, inside the encrypted database. The API
-- never returns it (only whether one is set and its last four characters).
--
-- Permissions: a new "purchases" module (view, create, edit, delete, approve, export), added below
-- to the built-in roles of existing businesses as in the role templates: Owner all; Administrator
-- all but approve (approve will mean "push to Tally" in P2); Accountant all; Warehouse Staff view
-- (own bills only: the ones they scanned) and create. Other roles get nothing.
--
-- The attachment table is rebuilt (same columns, rows, IDs and indexes) only to allow the new
-- target kind in its CHECK; SQLite cannot change a CHECK in place. This step runs with foreign
-- keys off (SQLite's documented way to rebuild a table others point at; see migrate.rs), so
-- attachment_blob keeps pointing at the table by name, and every foreign key is checked before the
-- upgrade commits.
--
-- Forward-only like every migration here. The way back is to restore the backup taken before the
-- upgrade (with the server stopped). By hand, after a backup:
--   DROP TABLE purchase_bill_column; DROP TABLE purchase_bill_line; DROP TABLE purchase_bill;
--   DROP TABLE supplier_item_map; DROP TABLE supplier_column_map;
--   DROP TABLE purchase_godown_default; DROP TABLE purchase_settings;
--   DELETE FROM role_permission WHERE module = 'purchases';
--   UPDATE attachment SET status = 'removed', removed_at = <now>, remove_reason = 'purchases removed'
--     WHERE target_kind = 'purchase_bill';   (the wider CHECK can stay)
--   DELETE FROM schema_version WHERE version = 22;
-- That loses every bill and every remembered supplier mapping. An older server refuses a
-- database at version 22.

CREATE TABLE attachment_new (
    id               TEXT PRIMARY KEY,
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    workspace_id     TEXT NOT NULL REFERENCES workspace(id),
    target_kind      TEXT NOT NULL CHECK (target_kind IN ('money_entry', 'sales_doc', 'dispatch', 'visit', 'tally_voucher', 'party', 'purchase_bill')),
    target_id        TEXT NOT NULL CHECK (length(target_id) BETWEEN 1 AND 128),
    file_name        TEXT NOT NULL CHECK (length(file_name) BETWEEN 1 AND 120),
    mime             TEXT NOT NULL CHECK (mime IN ('image/jpeg', 'image/png', 'image/webp', 'application/pdf')),
    size_bytes       INTEGER NOT NULL CHECK (size_bytes > 0 AND size_bytes <= 10485760),
    sha256           TEXT NOT NULL CHECK (length(sha256) = 64),
    width            INTEGER CHECK (width IS NULL OR width > 0),
    height           INTEGER CHECK (height IS NULL OR height > 0),
    caption          TEXT CHECK (caption IS NULL OR length(caption) <= 200),
    status           TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'removed')),
    removed_at       INTEGER,
    removed_by       TEXT REFERENCES app_user(id),
    remove_reason    TEXT,
    offline          INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    written_at       TEXT,
    clean_state      INTEGER NOT NULL DEFAULT 0 CHECK (clean_state IN (0, 1, 2, 3)),
    created_at       INTEGER NOT NULL,
    created_by       TEXT NOT NULL REFERENCES app_user(id),
    CHECK (status <> 'removed' OR (removed_at IS NOT NULL AND remove_reason IS NOT NULL))
);

INSERT INTO attachment_new (id, organisation_id, workspace_id, target_kind, target_id, file_name, mime, size_bytes, sha256,
                            width, height, caption, status, removed_at, removed_by, remove_reason, offline, written_at,
                            clean_state, created_at, created_by)
SELECT id, organisation_id, workspace_id, target_kind, target_id, file_name, mime, size_bytes, sha256,
       width, height, caption, status, removed_at, removed_by, remove_reason, offline, written_at,
       clean_state, created_at, created_by
FROM attachment;

DROP TABLE attachment;
ALTER TABLE attachment_new RENAME TO attachment;

CREATE INDEX ix_attachment_target ON attachment(workspace_id, target_kind, target_id, status);
CREATE INDEX ix_attachment_clean ON attachment(workspace_id, created_at, id) WHERE clean_state = 1;
CREATE INDEX ix_attachment_cleaned ON attachment(workspace_id) WHERE clean_state IN (2, 3);
CREATE UNIQUE INDEX ux_attachment_file ON attachment(workspace_id, target_kind, target_id, sha256) WHERE status = 'active';
-- A bill's pages, whichever business they were filed through.
CREATE INDEX ix_attachment_org_target ON attachment(organisation_id, target_kind, target_id) WHERE target_kind = 'purchase_bill';

-- Per organisation: reading bills with Claude.
CREATE TABLE purchase_settings (
    organisation_id  TEXT PRIMARY KEY REFERENCES organisation(id),
    reading_enabled  INTEGER NOT NULL DEFAULT 0 CHECK (reading_enabled IN (0, 1)),
    -- Secret. Never returned by the API, never logged, never in the audit log.
    api_key          TEXT CHECK (api_key IS NULL OR length(api_key) BETWEEN 20 AND 300),
    model            TEXT NOT NULL DEFAULT 'claude-opus-5-5' CHECK (length(model) BETWEEN 1 AND 100),
    updated_at       INTEGER NOT NULL,
    updated_by       TEXT REFERENCES app_user(id),
    CHECK (reading_enabled = 0 OR api_key IS NOT NULL)
);

-- Per business: the Tally godown bills go into unless a person picks another.
CREATE TABLE purchase_godown_default (
    workspace_id  TEXT PRIMARY KEY REFERENCES workspace(id),
    godown        TEXT NOT NULL CHECK (length(godown) BETWEEN 1 AND 200),
    updated_at    INTEGER NOT NULL,
    updated_by    TEXT REFERENCES app_user(id)
);

CREATE TABLE purchase_bill (
    id                  TEXT PRIMARY KEY,
    organisation_id     TEXT NOT NULL REFERENCES organisation(id),
    -- The business it was scanned through; its pages are filed there.
    entry_workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    -- The company (business) the bill is for: found from the buyer GSTIN, or chosen by a person.
    workspace_id        TEXT REFERENCES workspace(id),
    status              TEXT NOT NULL CHECK (status IN ('reading', 'to_check', 'ready', 'read_failed', 'discarded')),
    kind                TEXT NOT NULL DEFAULT 'goods' CHECK (kind IN ('goods', 'expense')),
    source              TEXT NOT NULL CHECK (source IN ('camera', 'upload')),
    supplier_gstin      TEXT CHECK (supplier_gstin IS NULL OR length(supplier_gstin) = 15),
    supplier_name       TEXT CHECK (supplier_name IS NULL OR length(supplier_name) <= 200),
    supplier_ledger     TEXT CHECK (supplier_ledger IS NULL OR length(supplier_ledger) <= 200),
    buyer_gstin         TEXT CHECK (buyer_gstin IS NULL OR length(buyer_gstin) = 15),
    bill_no             TEXT CHECK (bill_no IS NULL OR length(bill_no) <= 60),
    -- bill_no in capitals without spaces, for the duplicate check.
    bill_no_norm        TEXT,
    bill_date           TEXT,
    -- Financial year of bill_date, "26-27".
    bill_fy             TEXT,
    irn                 TEXT CHECK (irn IS NULL OR length(irn) <= 100),
    from_qr             INTEGER NOT NULL DEFAULT 0 CHECK (from_qr IN (0, 1)),
    -- The e-invoice QR's data as decoded (its signature is not verified in P1).
    qr_json             TEXT,
    -- Values the reader saw differently from the QR (the QR's were kept): JSON list.
    qr_conflicts        TEXT,
    taxable             INTEGER,
    cgst                INTEGER,
    sgst                INTEGER,
    igst                INTEGER,
    cess                INTEGER,
    other_charges       INTEGER,
    round_off           INTEGER,
    total               INTEGER,
    godown              TEXT CHECK (godown IS NULL OR length(godown) <= 200),
    notes               TEXT CHECK (notes IS NULL OR length(notes) <= 1000),
    -- "I checked": needed to mark a bill ready when checks warn. Cleared by later edits.
    checked_by          TEXT REFERENCES app_user(id),
    checked_at          INTEGER,
    ready_by            TEXT REFERENCES app_user(id),
    ready_at            INTEGER,
    discarded_by        TEXT REFERENCES app_user(id),
    discarded_at        INTEGER,
    discard_reason      TEXT,
    -- Reading: each start counts up read_seq; only the newest reading may save its result.
    read_seq            INTEGER NOT NULL DEFAULT 0,
    read_started_at     INTEGER,
    read_started_by     TEXT REFERENCES app_user(id),
    read_at             INTEGER,
    read_model          TEXT,
    read_error          TEXT,
    -- Header fields the reader was unsure of: JSON list of field names.
    unsure_fields       TEXT,
    offline             INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    written_at          TEXT,
    created_by          TEXT NOT NULL REFERENCES app_user(id),
    created_at          INTEGER NOT NULL,
    updated_by          TEXT REFERENCES app_user(id),
    updated_at          INTEGER NOT NULL,
    version             INTEGER NOT NULL DEFAULT 1,
    CHECK (status <> 'discarded' OR (discarded_at IS NOT NULL AND discard_reason IS NOT NULL)),
    CHECK (status <> 'ready' OR (ready_at IS NOT NULL AND workspace_id IS NOT NULL))
);
CREATE INDEX ix_purchase_bill_org ON purchase_bill(organisation_id, status, created_at);
CREATE INDEX ix_purchase_bill_dup ON purchase_bill(organisation_id, supplier_gstin, bill_no_norm, bill_fy) WHERE status <> 'discarded';
CREATE INDEX ix_purchase_bill_ws ON purchase_bill(workspace_id, status);

CREATE TABLE purchase_bill_line (
    bill_id            TEXT NOT NULL REFERENCES purchase_bill(id),
    line_no            INTEGER NOT NULL CHECK (line_no >= 1),
    description        TEXT CHECK (description IS NULL OR length(description) <= 500),
    hsn                TEXT CHECK (hsn IS NULL OR length(hsn) <= 20),
    qty                INTEGER,
    unit               TEXT CHECK (unit IS NULL OR length(unit) <= 30),
    rate               INTEGER,
    discount_bp        INTEGER CHECK (discount_bp IS NULL OR discount_bp BETWEEN 0 AND 10000),
    discount           INTEGER,
    gst_rate_bp        INTEGER CHECK (gst_rate_bp IS NULL OR gst_rate_bp BETWEEN 0 AND 10000),
    taxable            INTEGER,
    tax                INTEGER,
    amount             INTEGER,
    -- The Tally stock item (goods) or ledger (expense) chosen for the line, by name.
    stock_item         TEXT CHECK (stock_item IS NULL OR length(stock_item) <= 200),
    -- 'map' (remembered for this supplier), 'name' (same name in Tally) or 'person'.
    stock_item_source  TEXT CHECK (stock_item_source IS NULL OR stock_item_source IN ('map', 'name', 'person')),
    ledger             TEXT CHECK (ledger IS NULL OR length(ledger) <= 200),
    batch              TEXT CHECK (batch IS NULL OR length(batch) <= 60),
    expiry             TEXT CHECK (expiry IS NULL OR length(expiry) <= 30),
    mrp                INTEGER,
    free_qty           INTEGER,
    serial             TEXT CHECK (serial IS NULL OR length(serial) <= 200),
    -- JSON object: custom columns (heading as printed -> value) and model / colour / size.
    extra_json         TEXT,
    -- JSON list of this line's field names the reader was unsure of.
    unsure             TEXT,
    PRIMARY KEY (bill_id, line_no)
);

-- The bill's columns as printed, and the field each one means.
CREATE TABLE purchase_bill_column (
    bill_id   TEXT NOT NULL REFERENCES purchase_bill(id),
    position  INTEGER NOT NULL CHECK (position >= 0),
    heading   TEXT NOT NULL CHECK (length(heading) BETWEEN 1 AND 100),
    field     TEXT NOT NULL CHECK (field IN ('description', 'hsn', 'qty', 'unit', 'rate', 'discount', 'gst_rate', 'taxable', 'tax',
                  'amount', 'batch', 'expiry', 'mrp', 'free_qty', 'serial', 'model', 'colour', 'size', 'extra')),
    PRIMARY KEY (bill_id, position)
);

-- Remembered per supplier: this description on their bills is this Tally stock item (per company).
CREATE TABLE supplier_item_map (
    organisation_id     TEXT NOT NULL REFERENCES organisation(id),
    supplier_gstin      TEXT NOT NULL CHECK (length(supplier_gstin) = 15),
    supplier_text_norm  TEXT NOT NULL CHECK (length(supplier_text_norm) BETWEEN 1 AND 500),
    workspace_id        TEXT NOT NULL REFERENCES workspace(id),
    stock_item          TEXT NOT NULL CHECK (length(stock_item) BETWEEN 1 AND 200),
    updated_at          INTEGER NOT NULL,
    updated_by          TEXT REFERENCES app_user(id),
    PRIMARY KEY (organisation_id, supplier_gstin, supplier_text_norm, workspace_id)
);

-- Remembered per supplier: this printed column heading means this field.
CREATE TABLE supplier_column_map (
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    supplier_gstin   TEXT NOT NULL CHECK (length(supplier_gstin) = 15),
    heading_norm     TEXT NOT NULL CHECK (length(heading_norm) BETWEEN 1 AND 100),
    field            TEXT NOT NULL CHECK (field IN ('description', 'hsn', 'qty', 'unit', 'rate', 'discount', 'gst_rate', 'taxable', 'tax',
                         'amount', 'batch', 'expiry', 'mrp', 'free_qty', 'serial', 'model', 'colour', 'size', 'extra')),
    updated_at       INTEGER NOT NULL,
    updated_by       TEXT REFERENCES app_user(id),
    PRIMARY KEY (organisation_id, supplier_gstin, heading_norm)
);

-- The purchases module for the built-in roles of existing businesses (same as the templates).
INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'purchases', a.action, 'workspace'
FROM role r JOIN (SELECT 'view' AS action UNION ALL SELECT 'create' UNION ALL SELECT 'edit' UNION ALL SELECT 'delete'
                  UNION ALL SELECT 'approve' UNION ALL SELECT 'export') a
WHERE r.is_system = 1 AND r.code IN ('owner', 'accountant');

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'purchases', a.action, 'workspace'
FROM role r JOIN (SELECT 'view' AS action UNION ALL SELECT 'create' UNION ALL SELECT 'edit' UNION ALL SELECT 'delete'
                  UNION ALL SELECT 'export') a
WHERE r.is_system = 1 AND r.code = 'administrator';

-- Warehouse Staff: view their own bills only (the ones they scanned), create in the business.
INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'purchases', 'view', 'own'
FROM role r
WHERE r.is_system = 1 AND r.code = 'warehouse_staff';

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'purchases', 'create', 'workspace'
FROM role r
WHERE r.is_system = 1 AND r.code = 'warehouse_staff';
