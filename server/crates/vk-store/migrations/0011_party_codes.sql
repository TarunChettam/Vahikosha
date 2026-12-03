-- Party codes (Tarun, 3 Dec 2026): each party can carry a code made of its route code, city and a
-- running number (for example R1-MYSURU-001). The code goes to Tally as the ledger's alias (its
-- second name), only when the Owner or an Accountant pushes it, so the party can be found by its
-- code in Tally too. The same party in several companies carries the same code; two different
-- parties never share one.

ALTER TABLE party ADD COLUMN code TEXT;
ALTER TABLE party ADD COLUMN route_code TEXT;
ALTER TABLE party ADD COLUMN city TEXT;
-- "Create ledger in Tally" was ticked by someone who cannot push: waits for the Owner or an
-- Accountant to press Push to Tally.
ALTER TABLE party ADD COLUMN ledger_wanted_at INTEGER;
ALTER TABLE party ADD COLUMN ledger_wanted_by TEXT REFERENCES app_user(id);
CREATE UNIQUE INDEX ux_party_code ON party(workspace_id, code) WHERE code IS NOT NULL;

-- The ledger's alias as Tally has it (read at each sync).
ALTER TABLE tally_ledger ADD COLUMN alias TEXT;
