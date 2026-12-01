-- Faster totals on big companies: counts read these small indexes instead of whole tables.
CREATE INDEX ix_tally_voucher_live ON tally_voucher(workspace_id, deleted_in_tally);
-- parent first, so it is never preferred over the name index for lookups by ledger name.
CREATE INDEX ix_tally_ledger_live ON tally_ledger(workspace_id, parent, deleted_in_tally, closing_paise);
CREATE INDEX ix_tally_item_live ON tally_stock_item(workspace_id, deleted_in_tally, closing_paise);

-- Pending bills, worked out once after each Tally sync that changed something (a big company
-- can have hundreds of thousands of bill references; the screens read this instead).
CREATE TABLE tally_outstanding (
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    ledger         TEXT NOT NULL,
    bill_name      TEXT NOT NULL,
    pending_paise  INTEGER NOT NULL,
    bill_date      TEXT,
    credit_period  TEXT,
    grp            TEXT,
    PRIMARY KEY (workspace_id, ledger, bill_name)
);
CREATE INDEX ix_tally_out_date ON tally_outstanding(workspace_id, bill_date, ledger);

INSERT INTO tally_outstanding (workspace_id, ledger, bill_name, pending_paise, bill_date, credit_period, grp)
SELECT b.workspace_id, b.ledger, b.bill_name, SUM(b.amount_paise) AS pending,
       MIN(CASE WHEN b.bill_type IN ('New Ref', 'Advance') OR b.source = 'opening' THEN b.bill_date END),
       MAX(b.credit_period), MAX(l.parent)
FROM tally_bill b
LEFT JOIN tally_voucher v ON b.source = 'voucher' AND v.workspace_id = b.workspace_id AND v.guid = b.source_guid
LEFT JOIN tally_ledger l ON l.workspace_id = b.workspace_id AND l.name = b.ledger AND l.deleted_in_tally = 0
WHERE b.source = 'opening' OR (v.deleted_in_tally = 0 AND v.is_cancelled = 0 AND v.is_optional = 0)
GROUP BY b.workspace_id, b.ledger, b.bill_name
HAVING pending <> 0;
