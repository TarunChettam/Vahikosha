-- Phase 3b: money entries (receipts, payments made, daily expenses) saved in Vahikosha, cash
-- handed over by collectors, and Push to Tally for those entries (and for new party ledgers).
-- Nothing reaches Tally until the Owner or an Accountant presses "Push to Tally".

-- Per business: how entries become Tally vouchers.
CREATE TABLE money_settings (
    workspace_id          TEXT PRIMARY KEY REFERENCES workspace(id),
    receipt_voucher_type  TEXT NOT NULL DEFAULT 'Receipt',
    payment_voucher_type  TEXT NOT NULL DEFAULT 'Payment',
    expense_voucher_type  TEXT NOT NULL DEFAULT 'Payment',
    default_cash_ledger   TEXT,
    -- A second person checks an entry before the Push button appears.
    require_check         INTEGER NOT NULL DEFAULT 0 CHECK (require_check IN (0, 1)),
    updated_at            INTEGER NOT NULL,
    updated_by            TEXT REFERENCES app_user(id)
);

-- Receipts (payment received), payments made, and daily expenses, saved in Vahikosha.
-- draft -> submitted -> (checked) -> pushed; cancelled with a reason, never deleted.
CREATE TABLE money_entry (
    id                TEXT PRIMARY KEY,
    workspace_id      TEXT NOT NULL REFERENCES workspace(id),
    kind              TEXT NOT NULL CHECK (kind IN ('receipt', 'payment', 'expense')),
    number            INTEGER NOT NULL,
    entry_date        TEXT NOT NULL,
    party_id          TEXT REFERENCES party(id),
    amount_paise      INTEGER NOT NULL CHECK (amount_paise > 0),
    mode              TEXT NOT NULL CHECK (mode IN ('cash', 'cheque', 'upi', 'bank')),
    -- Cash or bank ledger in Tally; a collector may leave the bank for the office to choose.
    cash_bank_ledger  TEXT,
    expense_ledger    TEXT,
    reference         TEXT,
    cheque_date       TEXT,
    cheque_bank       TEXT,
    narration         TEXT,
    status            TEXT NOT NULL CHECK (status IN ('draft', 'submitted', 'checked', 'pushed', 'cancelled')),
    -- Saved on a phone with no signal and sent later.
    offline           INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    -- Something to look at before pushing (for example, a bill paid meanwhile).
    review_note       TEXT,
    collected_by      TEXT REFERENCES app_user(id),
    handover_id       TEXT,
    checked_by        TEXT REFERENCES app_user(id),
    checked_at        INTEGER,
    cancel_reason     TEXT,
    cancelled_by      TEXT REFERENCES app_user(id),
    cancelled_at      INTEGER,
    tally_voucher_number TEXT,
    tally_master_id   INTEGER,
    pushed_at         INTEGER,
    created_at        INTEGER NOT NULL,
    created_by        TEXT NOT NULL REFERENCES app_user(id),
    submitted_at      INTEGER,
    updated_at        INTEGER NOT NULL,
    updated_by        TEXT REFERENCES app_user(id),
    version           INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, kind, number),
    CHECK (kind = 'expense' OR party_id IS NOT NULL),
    CHECK (kind <> 'expense' OR expense_ledger IS NOT NULL)
);
CREATE INDEX ix_money_entry_ws ON money_entry(workspace_id, status, entry_date);
CREATE INDEX ix_money_entry_party ON money_entry(workspace_id, party_id, entry_date);
CREATE INDEX ix_money_entry_collector ON money_entry(workspace_id, collected_by, mode, handover_id);

-- Which bills a receipt or payment settles. Whatever is not allocated goes "on account".
CREATE TABLE money_allocation (
    entry_id      TEXT NOT NULL REFERENCES money_entry(id),
    line_no       INTEGER NOT NULL,
    bill_name     TEXT NOT NULL,
    amount_paise  INTEGER NOT NULL CHECK (amount_paise > 0),
    PRIMARY KEY (entry_id, line_no)
);

-- Photos of a cheque, deposit slip or bill. Kept inside the encrypted database (and so in
-- every backup); never physically deleted.
CREATE TABLE money_attachment (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    entry_id      TEXT NOT NULL REFERENCES money_entry(id),
    file_name     TEXT NOT NULL,
    mime          TEXT NOT NULL CHECK (mime IN ('image/jpeg', 'image/png', 'image/webp', 'application/pdf')),
    size_bytes    INTEGER NOT NULL,
    sha256        TEXT NOT NULL,
    bytes         BLOB NOT NULL,
    created_at    INTEGER NOT NULL,
    created_by    TEXT NOT NULL REFERENCES app_user(id)
);
CREATE INDEX ix_money_attachment ON money_attachment(entry_id);

-- Cash a collector handed over at the office. The person receiving it records it.
CREATE TABLE cash_handover (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    from_user     TEXT NOT NULL REFERENCES app_user(id),
    to_user       TEXT NOT NULL REFERENCES app_user(id),
    amount_paise  INTEGER NOT NULL CHECK (amount_paise > 0),
    entries       INTEGER NOT NULL,
    note          TEXT,
    created_at    INTEGER NOT NULL
);
CREATE INDEX ix_cash_handover ON cash_handover(workspace_id, created_at);

-- Push to Tally now carries entries and new ledgers. A voucher for a new party waits for its
-- ledger's push to be created first.
ALTER TABLE tally_push ADD COLUMN kind TEXT NOT NULL DEFAULT 'voucher' CHECK (kind IN ('voucher', 'ledger'));
ALTER TABLE tally_push ADD COLUMN lookup_name TEXT;
ALTER TABLE tally_push ADD COLUMN depends_on TEXT REFERENCES tally_push(id);
ALTER TABLE tally_push ADD COLUMN cancelled_by TEXT REFERENCES app_user(id);
