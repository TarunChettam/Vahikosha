-- Phase 4a: one product catalogue per business, stock by godown and batch (with expiry) read
-- from Tally, and photos.
--
-- Products are made automatically from Tally stock items and stay linked to them: Tally owns
-- the name, stock group, unit, HSN and GST rate. Vahikosha adds what Tally does not hold.
-- A product made only in Vahikosha has no stock item, is marked "not in Tally", and cannot be
-- used in anything pushed to Tally until it is linked. Nothing here writes to Tally.

-- Stock of each item by godown and batch, as Tally works it out (Tally's own batch figures,
-- read per godown). This is a snapshot that each read replaces whole: a row is a figure, not a
-- record, so rows from an older read are removed once a newer read is complete.
-- batch = '' is Tally's "Primary Batch" (batches not kept for that item).
CREATE TABLE tally_godown_stock (
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    item           TEXT NOT NULL,
    godown         TEXT NOT NULL,
    batch          TEXT NOT NULL DEFAULT '',
    closing_qty    INTEGER NOT NULL,
    closing_paise  INTEGER NOT NULL,
    expiry         TEXT,
    made_on        TEXT,
    run_id         TEXT NOT NULL,
    synced_at      INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, item, godown, batch)
);
CREATE INDEX ix_godown_stock_expiry ON tally_godown_stock(workspace_id, expiry) WHERE expiry IS NOT NULL;

-- When godown stock was last read in full, and why the last attempt failed (if it did).
ALTER TABLE tally_link ADD COLUMN godown_read_at INTEGER;
ALTER TABLE tally_link ADD COLUMN godown_error TEXT;
ALTER TABLE tally_link ADD COLUMN godown_error_at INTEGER;

-- Vahikosha's own product categories (Tally's stock groups are shown as they are).
CREATE TABLE product_category (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    name          TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 100),
    archived_at   INTEGER,
    created_at    INTEGER NOT NULL,
    UNIQUE (workspace_id, name)
);

CREATE TABLE product (
    id                TEXT PRIMARY KEY,
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    name              TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 200),
    source            TEXT NOT NULL CHECK (source IN ('tally', 'vahikosha')),
    tally_item_guid   TEXT,
    -- Only for products not in Tally; for linked products these come from the stock item.
    unit              TEXT,
    hsn               TEXT,
    gst_rate_bp       INTEGER CHECK (gst_rate_bp IS NULL OR gst_rate_bp BETWEEN 0 AND 10000),
    -- What Vahikosha adds.
    description       TEXT,
    brand             TEXT,
    category_id       TEXT REFERENCES product_category(id),
    pack_size         TEXT,
    mrp_paise         INTEGER CHECK (mrp_paise IS NULL OR mrp_paise > 0),
    barcode           TEXT,
    -- Other names people search by (local or Kannada names), one per line.
    other_names       TEXT,
    -- Thousandths of the unit; below this the product is "low stock". NULL = no alert.
    min_stock_qty     INTEGER CHECK (min_stock_qty IS NULL OR min_stock_qty >= 0),
    hidden_at         INTEGER,
    hidden_by         TEXT REFERENCES app_user(id),
    created_at        INTEGER NOT NULL,
    created_by        TEXT REFERENCES app_user(id),
    updated_at        INTEGER NOT NULL,
    updated_by        TEXT REFERENCES app_user(id),
    version           INTEGER NOT NULL DEFAULT 1
);
CREATE UNIQUE INDEX ux_product_item ON product(workspace_id, tally_item_guid) WHERE tally_item_guid IS NOT NULL;
CREATE INDEX ix_product_name ON product(workspace_id, name COLLATE NOCASE);
CREATE INDEX ix_product_barcode ON product(workspace_id, barcode) WHERE barcode IS NOT NULL;

-- Product photos, kept inside the encrypted database (and so in every backup). The browser
-- sends a large copy (at most 1600 px) and a small one for lists and phones. A removed photo
-- is hidden, not deleted.
CREATE TABLE product_image (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    product_id    TEXT NOT NULL REFERENCES product(id),
    mime          TEXT NOT NULL CHECK (mime IN ('image/jpeg', 'image/png', 'image/webp')),
    size_bytes    INTEGER NOT NULL,
    sha256        TEXT NOT NULL,
    bytes         BLOB NOT NULL,
    thumb         BLOB NOT NULL,
    sort          INTEGER NOT NULL DEFAULT 0,
    removed_at    INTEGER,
    removed_by    TEXT REFERENCES app_user(id),
    created_at    INTEGER NOT NULL,
    created_by    TEXT NOT NULL REFERENCES app_user(id)
);
CREATE INDEX ix_product_image ON product_image(product_id, removed_at, sort);

-- Two new permission modules, added to the built-in roles of existing businesses (new
-- businesses get them from the role templates):
--   prices: see price lists (view), change prices (edit, Owner and Administrator; the Owner can
--           give it to others), export.
--   costs:  see purchase cost and stock value (Owner, Administrator and Accountant).
-- Tarun's answers, 2 Dec 2026.
INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'prices', a.action, 'workspace'
FROM role r JOIN (SELECT 'view' AS action UNION ALL SELECT 'edit' UNION ALL SELECT 'export') a
WHERE r.is_system = 1 AND r.code IN ('owner', 'administrator');

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'prices', a.action, 'workspace'
FROM role r JOIN (SELECT 'view' AS action UNION ALL SELECT 'export') a
WHERE r.is_system = 1 AND r.code IN ('accountant', 'outside_ca');

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'prices', 'view', 'workspace'
FROM role r WHERE r.is_system = 1 AND r.code IN ('salesperson', 'viewer');

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'costs', 'view', 'workspace'
FROM role r WHERE r.is_system = 1 AND r.code IN ('owner', 'administrator', 'accountant');

-- Businesses that already have a Tally copy get their products now, not at the next sync.
INSERT INTO product (id, workspace_id, name, source, tally_item_guid, created_at, updated_at)
SELECT lower(hex(randomblob(16))), i.workspace_id, substr(i.name, 1, 200), 'tally', i.guid,
       CAST(strftime('%s', 'now') AS INTEGER) * 1000, CAST(strftime('%s', 'now') AS INTEGER) * 1000
FROM tally_stock_item i
WHERE i.deleted_in_tally = 0 AND length(trim(i.name)) > 0;
