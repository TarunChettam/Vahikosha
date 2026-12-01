-- "Push to Tally": entries stored in Vahikosha go to Tally only when the Owner or an Accountant
-- presses "Push to Tally". Each press queues one row here; the Tally connector picks it up,
-- writes the voucher into Tally and reports back. Rows are never deleted.
--
-- remote_id is the voucher's REMOTEID in Tally. It is unique per entry, so if the connection
-- drops after Tally saved the voucher, the connector finds it in Tally instead of saving it twice.
CREATE TABLE tally_push (
    id              TEXT PRIMARY KEY,
    workspace_id    TEXT NOT NULL REFERENCES workspace(id),
    entry_type      TEXT NOT NULL,
    entry_id        TEXT NOT NULL,
    remote_id       TEXT NOT NULL UNIQUE,
    xml             TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('queued', 'sent', 'created', 'refused', 'cancelled')),
    requested_by    TEXT NOT NULL REFERENCES app_user(id),
    requested_at    INTEGER NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    sent_at         INTEGER,
    result_at       INTEGER,
    voucher_number  TEXT,
    tally_master_id INTEGER,
    error           TEXT
);
CREATE INDEX ix_tally_push_ws ON tally_push(workspace_id, status, requested_at);
-- One live push per entry: a refused entry can be fixed and pushed again, never doubled.
CREATE UNIQUE INDEX ux_tally_push_live ON tally_push(workspace_id, entry_type, entry_id)
    WHERE status IN ('queued', 'sent', 'created');

-- Pushing is off for every business until switched on (Phase 2 only tests it on a test company).
ALTER TABLE tally_link ADD COLUMN push_enabled INTEGER NOT NULL DEFAULT 0 CHECK (push_enabled IN (0, 1));
