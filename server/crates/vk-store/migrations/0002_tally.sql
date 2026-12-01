-- Phase 2: a read-only copy of each business's Tally company, sent up by the Tally connector.
--
-- Vahikosha never writes to Tally from these tables. Rows are keyed by Tally's own GUID
-- inside the business (workspace) they belong to. A record Tally no longer has is marked
-- deleted_in_tally, never removed, so history and links stay intact.

-- The Tally connector: a small program on the PC where Tally runs. It reads Tally and sends the
-- data to this server, calling out over HTTPS only. One connector feeds one business. The
-- connector's secret is stored only as a SHA-256 hash.
CREATE TABLE tally_connector (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspace(id),
    secret_sha256    TEXT NOT NULL UNIQUE,
    pc_name          TEXT NOT NULL,
    os               TEXT,
    version          TEXT,
    status           TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'unlinked')),
    linked_by        TEXT NOT NULL REFERENCES app_user(id),
    linked_at        INTEGER NOT NULL,
    unlinked_by      TEXT REFERENCES app_user(id),
    unlinked_at      INTEGER,
    last_seen_at     INTEGER,
    last_ip          TEXT,
    -- What the connector last reported about Tally on its PC (JSON of wire::TallyState).
    tally_state      TEXT NOT NULL DEFAULT '{}'
);
-- At most one active connector per business.
CREATE UNIQUE INDEX ux_tally_connector_active ON tally_connector(workspace_id) WHERE status = 'active';

-- One-time codes the Owner makes in the web app and types into the connector. Only a hash is kept.
CREATE TABLE tally_link_code (
    code_sha256   TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    created_by    TEXT NOT NULL REFERENCES app_user(id),
    created_at    INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,
    used_at       INTEGER,
    connector_id  TEXT REFERENCES tally_connector(id)
);

-- Which Tally company feeds a business, and how far the copy has got.
CREATE TABLE tally_link (
    workspace_id       TEXT PRIMARY KEY REFERENCES workspace(id),
    company_name       TEXT,
    company_guid       TEXT,
    product            TEXT,
    books_from         TEXT,
    enabled            INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    interval_s         INTEGER NOT NULL DEFAULT 300 CHECK (interval_s BETWEEN 60 AND 86400),
    stale_after_s      INTEGER NOT NULL DEFAULT 86400 CHECK (stale_after_s BETWEEN 600 AND 2592000),
    full_check_hour    INTEGER NOT NULL DEFAULT 2 CHECK (full_check_hour BETWEEN 0 AND 23),
    master_alter_id    INTEGER NOT NULL DEFAULT 0,
    voucher_alter_id   INTEGER NOT NULL DEFAULT 0,
    last_attempt_at    INTEGER,
    last_success_at    INTEGER,
    last_full_at       INTEGER,
    last_error         TEXT,
    last_error_code    TEXT,
    -- "Sync now" pressed (quick, or full when sync_full_requested = 1); cleared when a run starts.
    sync_requested_at  INTEGER,
    sync_full_requested INTEGER NOT NULL DEFAULT 0 CHECK (sync_full_requested IN (0, 1)),
    sync_requested_by  TEXT REFERENCES app_user(id),
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    version            INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE tally_sync_run (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    connector_id  TEXT REFERENCES tally_connector(id),
    kind          TEXT NOT NULL CHECK (kind IN ('first', 'quick', 'full')),
    trigger       TEXT NOT NULL CHECK (trigger IN ('schedule', 'manual')),
    started_by    TEXT REFERENCES app_user(id),
    started_at    INTEGER NOT NULL,
    finished_at   INTEGER,
    last_upload_at INTEGER,
    status        TEXT NOT NULL CHECK (status IN ('running', 'ok', 'failed')),
    counts        TEXT NOT NULL DEFAULT '{}',
    error_code    TEXT,
    error         TEXT
);
CREATE INDEX ix_tally_run_ws ON tally_sync_run(workspace_id, started_at DESC);

-- Masters. Shared columns: guid, name, parent, master_id, alter_id, synced_at, deleted_in_tally.
CREATE TABLE tally_group (
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    guid              TEXT NOT NULL,
    name              TEXT NOT NULL,
    parent            TEXT,
    master_id         INTEGER NOT NULL,
    alter_id          INTEGER NOT NULL,
    reserved_name     TEXT,
    is_revenue        INTEGER NOT NULL DEFAULT 0,
    is_deemed_positive INTEGER NOT NULL DEFAULT 0,
    synced_at         INTEGER NOT NULL,
    deleted_in_tally  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, guid)
);
CREATE INDEX ix_tally_group_name ON tally_group(workspace_id, name);

CREATE TABLE tally_ledger (
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    guid              TEXT NOT NULL,
    name              TEXT NOT NULL,
    parent            TEXT,
    master_id         INTEGER NOT NULL,
    alter_id          INTEGER NOT NULL,
    gstin             TEXT,
    state             TEXT,
    address           TEXT,
    pincode           TEXT,
    phone             TEXT,
    mobile            TEXT,
    email             TEXT,
    opening_paise     INTEGER NOT NULL DEFAULT 0,
    closing_paise     INTEGER NOT NULL DEFAULT 0,
    is_billwise       INTEGER NOT NULL DEFAULT 0,
    credit_period     TEXT,
    synced_at         INTEGER NOT NULL,
    deleted_in_tally  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, guid)
);
CREATE INDEX ix_tally_ledger_name ON tally_ledger(workspace_id, name);
CREATE INDEX ix_tally_ledger_parent ON tally_ledger(workspace_id, parent);

CREATE TABLE tally_unit (
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    guid              TEXT NOT NULL,
    name              TEXT NOT NULL,
    parent            TEXT,
    master_id         INTEGER NOT NULL,
    alter_id          INTEGER NOT NULL,
    is_simple         INTEGER NOT NULL DEFAULT 1,
    decimal_places    INTEGER NOT NULL DEFAULT 0,
    synced_at         INTEGER NOT NULL,
    deleted_in_tally  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, guid)
);

-- Stock groups, godowns and voucher types: named masters with a parent.
CREATE TABLE tally_master (
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    kind              TEXT NOT NULL CHECK (kind IN ('stock_group', 'godown', 'voucher_type')),
    guid              TEXT NOT NULL,
    name              TEXT NOT NULL,
    parent            TEXT,
    master_id         INTEGER NOT NULL,
    alter_id          INTEGER NOT NULL,
    synced_at         INTEGER NOT NULL,
    deleted_in_tally  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, guid)
);
CREATE INDEX ix_tally_master_name ON tally_master(workspace_id, kind, name);

CREATE TABLE tally_stock_item (
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    guid              TEXT NOT NULL,
    name              TEXT NOT NULL,
    parent            TEXT,
    master_id         INTEGER NOT NULL,
    alter_id          INTEGER NOT NULL,
    unit              TEXT,
    hsn               TEXT,
    gst_rate_bp       INTEGER,
    opening_qty       INTEGER NOT NULL DEFAULT 0,
    opening_paise     INTEGER NOT NULL DEFAULT 0,
    closing_qty       INTEGER NOT NULL DEFAULT 0,
    closing_paise     INTEGER NOT NULL DEFAULT 0,
    synced_at         INTEGER NOT NULL,
    deleted_in_tally  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, guid)
);
CREATE INDEX ix_tally_item_name ON tally_stock_item(workspace_id, name);

-- Vouchers. Identity is the Tally GUID within the business; never the voucher number.
CREATE TABLE tally_voucher (
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    guid              TEXT NOT NULL,
    master_id         INTEGER NOT NULL,
    alter_id          INTEGER NOT NULL,
    vdate             TEXT NOT NULL,
    voucher_type      TEXT NOT NULL,
    number            TEXT,
    party             TEXT,
    narration         TEXT,
    reference         TEXT,
    is_cancelled      INTEGER NOT NULL DEFAULT 0,
    is_optional       INTEGER NOT NULL DEFAULT 0,
    -- Sum of the debit side, always positive: what screens show as the voucher amount.
    amount_paise      INTEGER NOT NULL DEFAULT 0,
    synced_at         INTEGER NOT NULL,
    deleted_in_tally  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, guid)
);
CREATE INDEX ix_tally_voucher_date ON tally_voucher(workspace_id, vdate);
CREATE INDEX ix_tally_voucher_party ON tally_voucher(workspace_id, party, vdate);

CREATE TABLE tally_voucher_ledger (
    workspace_id   TEXT NOT NULL,
    voucher_guid   TEXT NOT NULL,
    line_no        INTEGER NOT NULL,
    ledger         TEXT NOT NULL,
    amount_paise   INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, voucher_guid, line_no),
    FOREIGN KEY (workspace_id, voucher_guid) REFERENCES tally_voucher(workspace_id, guid)
);
CREATE INDEX ix_tally_vl_ledger ON tally_voucher_ledger(workspace_id, ledger);

CREATE TABLE tally_voucher_item (
    workspace_id   TEXT NOT NULL,
    voucher_guid   TEXT NOT NULL,
    line_no        INTEGER NOT NULL,
    item           TEXT NOT NULL,
    qty            INTEGER NOT NULL,
    unit           TEXT,
    rate_paise     INTEGER,
    amount_paise   INTEGER NOT NULL,
    discount_bp    INTEGER,
    godown         TEXT,
    PRIMARY KEY (workspace_id, voucher_guid, line_no),
    FOREIGN KEY (workspace_id, voucher_guid) REFERENCES tally_voucher(workspace_id, guid)
);
CREATE INDEX ix_tally_vi_item ON tally_voucher_item(workspace_id, item);

-- Bill references, from vouchers and from ledger opening balances. Outstanding bills are
-- worked out from these, so they follow every voucher Tally has.
CREATE TABLE tally_bill (
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    source         TEXT NOT NULL CHECK (source IN ('voucher', 'opening')),
    source_guid    TEXT NOT NULL,
    line_no        INTEGER NOT NULL,
    ledger         TEXT NOT NULL,
    bill_name      TEXT NOT NULL,
    bill_type      TEXT NOT NULL,
    amount_paise   INTEGER NOT NULL,
    bill_date      TEXT,
    credit_period  TEXT,
    PRIMARY KEY (workspace_id, source, source_guid, line_no)
);
CREATE INDEX ix_tally_bill_ledger ON tally_bill(workspace_id, ledger, bill_name);
