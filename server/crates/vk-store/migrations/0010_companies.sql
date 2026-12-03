-- All companies together: balances and stock across the businesses of one organisation, each
-- business being one Tally company (for example Cash, Chittam Enterprises, Vamana Enterprises).
--
-- Nothing is copied between businesses. The combined screens read each business's own data with
-- the person's own permissions in that business, and add the figures up. What to receive and what
-- to pay are always kept apart, never netted (Tarun's answer, 3 Dec 2026).

-- Whether a business counts in "All companies". The Owner chooses; every business counts at first.
ALTER TABLE workspace ADD COLUMN in_all_companies INTEGER NOT NULL DEFAULT 1 CHECK (in_all_companies IN (0, 1));

-- Decisions about whether two records in different businesses are the same party (or product).
-- Parties are linked by themselves when GSTIN or mobile number is the same, products when the
-- name, barcode or another name is the same. A "different" decision stops such a link; a "same"
-- decision links two records that no rule would link (for example a confirmed same-name match).
-- Pairs are kept with the smaller ID first.
CREATE TABLE cross_link (
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    kind             TEXT NOT NULL CHECK (kind IN ('party', 'product')),
    a_id             TEXT NOT NULL,
    b_id             TEXT NOT NULL,
    decision         TEXT NOT NULL CHECK (decision IN ('same', 'different')),
    decided_by       TEXT NOT NULL REFERENCES app_user(id),
    decided_at       INTEGER NOT NULL,
    PRIMARY KEY (kind, a_id, b_id),
    CHECK (a_id < b_id)
);
CREATE INDEX ix_cross_link_org ON cross_link(organisation_id, kind);
