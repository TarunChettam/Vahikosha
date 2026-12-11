-- Phase 5b: dispatch. Goods leaving the warehouse against confirmed orders, kept in Vahikosha only.
--
-- Tarun's answers (4 Dec 2026):
-- - Dispatch is allowed before the Tally invoice exists; the screens say "Tally invoice not made
--   yet" until an Owner or Accountant confirms an invoice link on the order part.
-- - Delivery is a status with a date, an optional received-by name and a note. No signature, no
--   location.
-- - No Driver role: Warehouse Staff, Owner/Administrator and Accountant (view, export) use the
--   existing dispatch permissions.
-- - Nothing in dispatch writes to Tally.
--
-- A dispatch belongs to one business and one part of a confirmed order (sales_doc_part). A part
-- may be sent in several dispatches. Dispatches and their lines are never deleted: they are
-- cancelled (or returned undelivered). Only a dispatch still 'planned' may have its lines
-- replaced, and the old lines are kept in the audit log first.
--
-- Forward-only like every migration here: it only adds tables and indexes, so nothing existing
-- is rewritten. To back it out by hand (after a backup, with the server stopped):
--   DROP TABLE dispatch_line; DROP TABLE dispatch; DROP TABLE transporter;
--   DELETE FROM schema_version WHERE version = 18;
-- An older server refuses a database at version 18, so restoring the pre-upgrade backup is the
-- normal way back.

-- Transporters a business sends goods with.
CREATE TABLE transporter (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    name           TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 120),
    phone          TEXT,
    gstin          TEXT,
    vehicles_note  TEXT,
    archived_at    INTEGER,
    archived_by    TEXT REFERENCES app_user(id),
    created_at     INTEGER NOT NULL,
    created_by     TEXT NOT NULL REFERENCES app_user(id)
);
-- One live transporter of a name per business; archived ones may share it.
CREATE UNIQUE INDEX ux_transporter_name ON transporter(workspace_id, name COLLATE NOCASE) WHERE archived_at IS NULL;

CREATE TABLE dispatch (
    id               TEXT PRIMARY KEY,
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    workspace_id     TEXT NOT NULL REFERENCES workspace(id),
    part_id          TEXT NOT NULL REFERENCES sales_doc_part(id),
    doc_id           TEXT NOT NULL REFERENCES sales_doc(id),
    -- One series per organisation and financial year, e.g. DS/26-27/0001.
    fy               TEXT NOT NULL,
    number           INTEGER NOT NULL,
    -- planned -> packed -> dispatched -> delivered; planned/packed -> cancelled;
    -- dispatched -> returned_undelivered. Cancelled and returned free the quantity again.
    status           TEXT NOT NULL CHECK (status IN ('planned', 'packed', 'dispatched', 'delivered', 'cancelled', 'returned_undelivered')),
    planned_date     TEXT,
    dispatch_date    TEXT,
    transporter_id   TEXT REFERENCES transporter(id),
    vehicle_no       TEXT,
    lr_no            TEXT,
    lr_date          TEXT,
    freight_paise    INTEGER CHECK (freight_paise IS NULL OR freight_paise >= 0),
    freight_paid_by  TEXT CHECK (freight_paid_by IS NULL OR freight_paid_by IN ('us', 'party')),
    packages         INTEGER CHECK (packages IS NULL OR packages > 0),
    weight_note      TEXT,
    ship_to          TEXT,
    notes            TEXT,
    delivered_on     TEXT,
    received_by      TEXT,
    delivery_note    TEXT,
    cancel_reason    TEXT,
    cancelled_by     TEXT REFERENCES app_user(id),
    cancelled_at     INTEGER,
    offline          INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    created_at       INTEGER NOT NULL,
    created_by       TEXT NOT NULL REFERENCES app_user(id),
    updated_at       INTEGER NOT NULL,
    updated_by       TEXT REFERENCES app_user(id),
    version          INTEGER NOT NULL DEFAULT 1,
    UNIQUE (organisation_id, fy, number),
    -- The part must be a part of that very order.
    FOREIGN KEY (part_id, doc_id) REFERENCES sales_doc_part(id, doc_id),
    CHECK (status <> 'delivered' OR delivered_on IS NOT NULL),
    CHECK (status NOT IN ('dispatched', 'delivered', 'returned_undelivered') OR dispatch_date IS NOT NULL),
    CHECK (status NOT IN ('cancelled', 'returned_undelivered') OR cancel_reason IS NOT NULL)
);
CREATE INDEX ix_dispatch_ws ON dispatch(workspace_id, status, planned_date);
CREATE INDEX ix_dispatch_part ON dispatch(part_id);
CREATE INDEX ix_dispatch_doc ON dispatch(doc_id);
CREATE INDEX ix_dispatch_org ON dispatch(organisation_id, status);

-- What a dispatch carries: lines of its part, in thousandths of the unit. The server checks the
-- sales line belongs to the dispatch's part and that the quantity is still to be dispatched.
CREATE TABLE dispatch_line (
    id             TEXT PRIMARY KEY,
    dispatch_id    TEXT NOT NULL REFERENCES dispatch(id),
    sales_line_id  TEXT NOT NULL REFERENCES sales_line(id),
    qty            INTEGER NOT NULL CHECK (qty > 0),
    UNIQUE (dispatch_id, sales_line_id)
);
CREATE INDEX ix_dispatch_line_sales ON dispatch_line(sales_line_id);
