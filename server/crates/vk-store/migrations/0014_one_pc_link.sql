-- One Tally PC link serves every business of the group (like the Chittam app's one sync loop).
-- Each business's Tally setting names the link that feeds it; the link's own business is its home.
ALTER TABLE tally_link ADD COLUMN connector_id TEXT REFERENCES tally_connector(id);
-- New financial year: the company the business moved from by itself, and when.
ALTER TABLE tally_link ADD COLUMN year_switched_from TEXT;
ALTER TABLE tally_link ADD COLUMN year_switched_at INTEGER;
-- A link merged into another one: its secret keeps working and acts for the surviving link.
ALTER TABLE tally_connector ADD COLUMN merged_into TEXT REFERENCES tally_connector(id);

CREATE INDEX ix_tally_link_connector ON tally_link (connector_id);
