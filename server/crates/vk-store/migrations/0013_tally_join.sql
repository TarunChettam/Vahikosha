-- One PC syncs several Tally companies: the Owner ticks them on the Tally page, and the PC's
-- connector is asked to link itself to each new business too (no code to type).
CREATE TABLE tally_join (
    id                   TEXT PRIMARY KEY,
    -- The connector (PC) that should join: it learns about the join on its next hello.
    source_connector_id  TEXT NOT NULL REFERENCES tally_connector(id),
    workspace_id         TEXT NOT NULL REFERENCES workspace(id),
    created_by           TEXT NOT NULL REFERENCES app_user(id),
    created_at           INTEGER NOT NULL,
    done_at              INTEGER,
    connector_id         TEXT REFERENCES tally_connector(id)
);
CREATE INDEX ix_tally_join_source ON tally_join (source_connector_id) WHERE done_at IS NULL;

-- Every alias a Tally ledger has (JSON list), so setting the party code keeps the others.
ALTER TABLE tally_ledger ADD COLUMN aliases TEXT NOT NULL DEFAULT '[]';
