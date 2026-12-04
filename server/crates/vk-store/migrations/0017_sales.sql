-- Phase 5a: sales. Enquiries, quotations, orders and return requests, kept in Vahikosha only.
--
-- Tarun's answers (4 Dec 2026):
-- - Orders are NOT pushed to Tally. One order form covers all of the owner's companies: each
--   line belongs to one company (one business here). The accountant makes each company's
--   invoice in Tally as usual; Vahikosha finds those invoices and links them to the order, and
--   an Owner or Accountant confirms each link.
-- - A salesperson may change a price; the change stays on that order only (the price list and
--   later orders are untouched). The original price, the new price, who and why are kept.
-- - Schemes depend on the party: set per party (or per party group), never one company-wide rule.
-- - An order is taken in full even when stock is short; the short lines stay pending.
-- - An order waits for approval when the party is over its credit limit or has a bill overdue
--   by more than the set number of days (30 at first).
--
-- A document lives at organisation level because one order can reach several businesses. Each
-- business it reaches has one "part" holding the party as that business knows it. Permissions
-- are checked per part, in that part's business. Documents, parts of sent documents and invoice
-- links are never deleted. While a document is still a draft (or an open enquiry), saving it
-- replaces its lines wholesale; the old lines are kept as a snapshot in the audit log first.

-- Per organisation: the overdue limit for the credit check.
CREATE TABLE sales_settings (
    organisation_id  TEXT PRIMARY KEY REFERENCES organisation(id),
    overdue_days     INTEGER NOT NULL DEFAULT 30 CHECK (overdue_days BETWEEN 1 AND 3650),
    updated_at       INTEGER NOT NULL,
    updated_by       TEXT REFERENCES app_user(id)
);

CREATE TABLE sales_doc (
    id               TEXT PRIMARY KEY,
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    kind             TEXT NOT NULL CHECK (kind IN ('enquiry', 'quotation', 'order', 'return')),
    -- Given by the server when the document first arrives (a phone with no signal has none yet).
    -- One series per kind and financial year across the organisation, e.g. SO/26-27/0001.
    fy               TEXT NOT NULL,
    number           INTEGER NOT NULL,
    doc_date         TEXT NOT NULL,
    valid_until      TEXT,
    follow_up_on     TEXT,
    -- enquiry: open, quoted, lost, cancelled
    -- quotation: draft, sent, accepted, cancelled (expiry is read from valid_until)
    -- order: draft, waiting_approval, confirmed, closed, cancelled
    -- return: draft, submitted, received, closed, cancelled
    status           TEXT NOT NULL CHECK (status IN ('draft', 'open', 'quoted', 'lost', 'sent', 'accepted',
                         'submitted', 'waiting_approval', 'confirmed', 'received', 'closed', 'cancelled')),
    -- The document this one came from (enquiry -> quotation -> order; an order for a return).
    source_id        TEXT REFERENCES sales_doc(id),
    -- A revised quotation keeps the same number with a higher revision; older ones are kept.
    revision         INTEGER NOT NULL DEFAULT 0,
    replaced_by      TEXT REFERENCES sales_doc(id),
    salesperson_id   TEXT REFERENCES app_user(id),
    notes            TEXT,
    return_reason    TEXT,
    -- Why the order waits for approval (JSON list of {part_id, workspace_id, kind, figures}), and
    -- who approved it.
    approval_reasons TEXT,
    approved_by      TEXT REFERENCES app_user(id),
    approved_at      INTEGER,
    approval_note    TEXT,
    received_by      TEXT REFERENCES app_user(id),
    received_at      INTEGER,
    cancel_reason    TEXT,
    cancelled_by     TEXT REFERENCES app_user(id),
    cancelled_at     INTEGER,
    offline          INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    created_at       INTEGER NOT NULL,
    created_by       TEXT NOT NULL REFERENCES app_user(id),
    submitted_at     INTEGER,
    updated_at       INTEGER NOT NULL,
    updated_by       TEXT REFERENCES app_user(id),
    version          INTEGER NOT NULL DEFAULT 1,
    UNIQUE (organisation_id, kind, fy, number, revision)
);
CREATE INDEX ix_sales_doc_org ON sales_doc(organisation_id, kind, status, doc_date);
CREATE INDEX ix_sales_doc_source ON sales_doc(source_id);
CREATE INDEX ix_sales_doc_creator ON sales_doc(organisation_id, created_by);

-- One part per business the document reaches, with the party as that business knows it.
CREATE TABLE sales_doc_part (
    id            TEXT PRIMARY KEY,
    doc_id        TEXT NOT NULL REFERENCES sales_doc(id),
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    party_id      TEXT NOT NULL REFERENCES party(id),
    -- A return names the Tally sales invoice the goods came back from.
    invoice_guid  TEXT,
    UNIQUE (doc_id, workspace_id),
    -- Lets a line's (part_id, doc_id) point here, so a line can never sit under another doc's part.
    UNIQUE (id, doc_id)
);
CREATE INDEX ix_sales_part_ws ON sales_doc_part(workspace_id, party_id);

-- Schemes given to a party (or to a party group), in one business. Tarun: "depends on party".
-- kind: slab (from min_qty the rate is rate_paise), free (every buy_qty, free_qty more),
-- discount (discount_bp off from min_qty). product_id NULL = every product.
CREATE TABLE party_scheme (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    party_id      TEXT REFERENCES party(id),
    group_id      TEXT REFERENCES party_group(id),
    product_id    TEXT REFERENCES product(id),
    kind          TEXT NOT NULL CHECK (kind IN ('slab', 'free', 'discount')),
    min_qty       INTEGER NOT NULL DEFAULT 0 CHECK (min_qty >= 0),
    rate_paise    INTEGER CHECK (rate_paise IS NULL OR rate_paise >= 0),
    gst_mode      TEXT CHECK (gst_mode IS NULL OR gst_mode IN ('before', 'with')),
    discount_bp   INTEGER CHECK (discount_bp IS NULL OR discount_bp BETWEEN 1 AND 10000),
    buy_qty       INTEGER CHECK (buy_qty IS NULL OR buy_qty > 0),
    free_qty      INTEGER CHECK (free_qty IS NULL OR free_qty > 0),
    valid_from    TEXT,
    valid_to      TEXT,
    note          TEXT,
    archived_at   INTEGER,
    archived_by   TEXT REFERENCES app_user(id),
    created_at    INTEGER NOT NULL,
    created_by    TEXT NOT NULL REFERENCES app_user(id),
    CHECK ((party_id IS NULL) <> (group_id IS NULL)),
    CHECK (kind <> 'slab' OR (rate_paise IS NOT NULL AND gst_mode IS NOT NULL)),
    CHECK (kind <> 'discount' OR discount_bp IS NOT NULL),
    CHECK (kind <> 'free' OR (buy_qty IS NOT NULL AND free_qty IS NOT NULL)),
    CHECK (valid_from IS NULL OR valid_to IS NULL OR valid_to >= valid_from)
);
CREATE INDEX ix_party_scheme_party ON party_scheme(workspace_id, party_id);
CREATE INDEX ix_party_scheme_group ON party_scheme(workspace_id, group_id);

CREATE TABLE sales_line (
    id               TEXT PRIMARY KEY,
    doc_id           TEXT NOT NULL REFERENCES sales_doc(id),
    part_id          TEXT NOT NULL,
    line_no          INTEGER NOT NULL,
    product_id       TEXT NOT NULL REFERENCES product(id),
    -- Thousandths of the unit, as everywhere in Vahikosha.
    qty              INTEGER NOT NULL CHECK (qty > 0),
    free_qty         INTEGER NOT NULL DEFAULT 0 CHECK (free_qty >= 0),
    unit             TEXT,
    -- Rates in paise per unit. gst_mode says whether a rate includes GST.
    gst_mode         TEXT NOT NULL CHECK (gst_mode IN ('before', 'with')),
    gst_rate_bp      INTEGER,
    -- The price the price list (or a party price) gave when the line was made.
    list_rate_paise  INTEGER,
    -- The rate on this order. Differs from list_rate only when someone changed it.
    rate_paise       INTEGER NOT NULL CHECK (rate_paise >= 0),
    discount_bp      INTEGER NOT NULL DEFAULT 0 CHECK (discount_bp BETWEEN 0 AND 10000),
    scheme_id        TEXT REFERENCES party_scheme(id),
    scheme_text      TEXT,
    price_changed_by TEXT REFERENCES app_user(id),
    price_changed_at INTEGER,
    price_reason     TEXT,
    -- 1 when an offline line kept the phone's rate although the server would give another one.
    phone_price      INTEGER NOT NULL DEFAULT 0 CHECK (phone_price IN (0, 1)),
    -- Before GST, after discount, paise: kept so totals never drift with later price changes.
    amount_paise     INTEGER NOT NULL CHECK (amount_paise >= 0),
    note             TEXT,
    UNIQUE (doc_id, line_no),
    FOREIGN KEY (part_id, doc_id) REFERENCES sales_doc_part(id, doc_id)
);
CREATE INDEX ix_sales_line_part ON sales_line(part_id);
CREATE INDEX ix_sales_line_product ON sales_line(product_id);

-- Tally invoices (and, for returns, credit notes) linked to a part of an order or return.
-- Vahikosha suggests; an Owner or Accountant confirms or rejects. A voucher is linked to at most
-- one confirmed part. Rows are never deleted: an unlink is a 'rejected' decision.
CREATE TABLE sales_voucher_link (
    part_id       TEXT NOT NULL REFERENCES sales_doc_part(id),
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    voucher_guid  TEXT NOT NULL,
    status        TEXT NOT NULL CHECK (status IN ('confirmed', 'rejected')),
    decided_by    TEXT NOT NULL REFERENCES app_user(id),
    decided_at    INTEGER NOT NULL,
    PRIMARY KEY (part_id, voucher_guid)
);
CREATE UNIQUE INDEX ux_sales_voucher_once ON sales_voucher_link(workspace_id, voucher_guid) WHERE status = 'confirmed';
