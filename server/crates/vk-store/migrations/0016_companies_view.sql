-- How the Owner's companies are shown (Tarun, 3 Dec 2026): 'together' opens parties, ledgers,
-- outstanding and the Dashboard with all chosen companies in one window; 'separate' keeps each
-- company on its own, with the combined screens hidden. Together by default.
ALTER TABLE organisation ADD COLUMN companies_view TEXT NOT NULL DEFAULT 'together'
    CHECK (companies_view IN ('together', 'separate'));
