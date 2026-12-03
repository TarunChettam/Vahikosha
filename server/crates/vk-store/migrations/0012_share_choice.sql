-- The last way a balance or statement was shared with a party (Tarun, 3 Dec 2026: ask every
-- time, with the last choice for that party ticked). Kept for each copy of the party.
CREATE TABLE share_choice (
    workspace_id TEXT NOT NULL REFERENCES workspace(id),
    party_id     TEXT NOT NULL,
    mode         TEXT NOT NULL CHECK (mode IN ('one', 'each')),
    content      TEXT NOT NULL CHECK (content IN ('balance', 'statement')),
    format       TEXT NOT NULL CHECK (format IN ('text', 'pdf')),
    updated_by   TEXT NOT NULL,
    updated_at   INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, party_id)
);
