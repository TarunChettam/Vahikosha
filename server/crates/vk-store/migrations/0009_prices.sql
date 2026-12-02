-- Phase 4b: price lists kept by Vahikosha (Tarun's answer 1, 2 Dec 2026), party prices, Tally's
-- own prices read for a one-time bring-in, and catalogues shared as a link or a PDF.
--
-- Prices are never overwritten: every change adds a dated row, so the history of who set which
-- price, when and why is always there. Nothing here is written into Tally.

CREATE TABLE price_list (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    name          TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 60),
    -- Whether the prices on this list include GST ('with') or not ('before').
    gst_mode      TEXT NOT NULL CHECK (gst_mode IN ('with', 'before')),
    -- The list used for parties that have no list of their own or through their group.
    is_default    INTEGER NOT NULL DEFAULT 0,
    note          TEXT,
    archived_at   INTEGER,
    created_at    INTEGER NOT NULL,
    created_by    TEXT REFERENCES app_user(id),
    updated_at    INTEGER NOT NULL,
    updated_by    TEXT REFERENCES app_user(id),
    version       INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, name)
);
CREATE UNIQUE INDEX ux_price_list_default ON price_list(workspace_id) WHERE is_default = 1 AND archived_at IS NULL;

-- Every price ever set, on a list or for one party. A row is never changed or deleted: a new
-- price is a new row with the date it starts. A row with no price takes the product off the
-- list (or ends the party's own price) from that date.
CREATE TABLE price_entry (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    list_id       TEXT REFERENCES price_list(id),
    party_id      TEXT REFERENCES party(id),
    product_id    TEXT NOT NULL REFERENCES product(id),
    price_paise   INTEGER CHECK (price_paise IS NULL OR price_paise > 0),
    gst_mode      TEXT NOT NULL CHECK (gst_mode IN ('with', 'before')),
    starts_on     TEXT NOT NULL CHECK (length(starts_on) = 10),
    reason        TEXT,
    source        TEXT NOT NULL CHECK (source IN ('manual', 'excel', 'tally')),
    created_at    INTEGER NOT NULL,
    created_by    TEXT REFERENCES app_user(id),
    CHECK ((list_id IS NULL) <> (party_id IS NULL))
);
CREATE INDEX ix_price_entry_list ON price_entry(list_id, product_id, starts_on);
CREATE INDEX ix_price_entry_party ON price_entry(party_id, product_id, starts_on);
CREATE INDEX ix_price_entry_product ON price_entry(workspace_id, product_id);

-- Which list a party or a party group buys on. A party's own list wins over its group's.
ALTER TABLE party ADD COLUMN price_list_id TEXT REFERENCES price_list(id);
ALTER TABLE party_group ADD COLUMN price_list_id TEXT REFERENCES price_list(id);

-- Tally's own selling prices (standard selling price and price levels) as last read. Shown for
-- reference and used once to fill Vahikosha's lists; replaced item by item on each read.
CREATE TABLE tally_item_price (
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    item_guid     TEXT NOT NULL,
    -- '' is the standard selling price; otherwise the price level's name.
    level         TEXT NOT NULL,
    starts_on     TEXT NOT NULL,
    from_qty      INTEGER NOT NULL,
    rate_paise    INTEGER NOT NULL,
    unit          TEXT,
    discount_bp   INTEGER,
    synced_at     INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, item_guid, level, starts_on, from_qty)
);

-- When the business last brought Tally's prices into its lists.
ALTER TABLE workspace ADD COLUMN prices_from_tally_at INTEGER;
ALTER TABLE workspace ADD COLUMN prices_from_tally_by TEXT REFERENCES app_user(id);

-- A chosen set of products to share: as a link anyone with it can open (until switched off) and
-- as a PDF. Prices are shown from one list, for one party, or not at all.
CREATE TABLE catalogue_share (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    title         TEXT NOT NULL CHECK (length(trim(title)) BETWEEN 1 AND 100),
    note          TEXT,
    -- 32 random bytes, URL-safe. Whoever has it can open the catalogue while the link is on.
    token         TEXT NOT NULL UNIQUE,
    price_mode    TEXT NOT NULL CHECK (price_mode IN ('none', 'list', 'party')),
    list_id       TEXT REFERENCES price_list(id),
    party_id      TEXT REFERENCES party(id),
    show_stock    INTEGER NOT NULL DEFAULT 0,
    link_on       INTEGER NOT NULL DEFAULT 1,
    expires_on    TEXT,
    views         INTEGER NOT NULL DEFAULT 0,
    last_viewed_at INTEGER,
    created_at    INTEGER NOT NULL,
    created_by    TEXT NOT NULL REFERENCES app_user(id),
    updated_at    INTEGER NOT NULL,
    updated_by    TEXT REFERENCES app_user(id),
    CHECK ((price_mode = 'list') = (list_id IS NOT NULL)),
    CHECK ((price_mode = 'party') = (party_id IS NOT NULL))
);
CREATE INDEX ix_catalogue_share_ws ON catalogue_share(workspace_id, created_at);

CREATE TABLE catalogue_share_product (
    share_id    TEXT NOT NULL REFERENCES catalogue_share(id),
    product_id  TEXT NOT NULL REFERENCES product(id),
    sort        INTEGER NOT NULL,
    PRIMARY KEY (share_id, product_id)
);

-- Salespeople share the catalogue with their parties (link and PDF): inventory.export.
INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'inventory', 'export', 'workspace'
FROM role r WHERE r.is_system = 1 AND r.code = 'salesperson';
