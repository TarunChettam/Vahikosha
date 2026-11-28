-- Phase 2: phone sync.
--
-- Phones keep their own copy and work offline. Each change made on a phone travels as an
-- operation with an ID chosen on the phone; the server applies each operation exactly once
-- (sync_op) and remembers its answer, so a retry after a dropped connection gets the same
-- answer instead of a second copy. Phones pull what changed since their cursor from
-- sync_change, which keeps only the latest state of each record (plus deletions).

CREATE TABLE sync_change (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    entity         TEXT NOT NULL CHECK (entity IN ('party', 'stock_item', 'visit_note')),
    entity_id      TEXT NOT NULL,
    op             TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
    owner_user_id  TEXT,
    body           TEXT,
    at             INTEGER NOT NULL
);
CREATE UNIQUE INDEX ux_sync_change_entity ON sync_change(workspace_id, entity, entity_id);
CREATE INDEX ix_sync_change_feed ON sync_change(workspace_id, seq);

CREATE TABLE sync_op (
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    op_id          TEXT NOT NULL,
    device_id      TEXT NOT NULL,
    user_id        TEXT NOT NULL,
    entity         TEXT NOT NULL,
    entity_id      TEXT NOT NULL,
    kind           TEXT NOT NULL,
    status         TEXT NOT NULL CHECK (status IN ('applied', 'merged', 'rejected')),
    result         TEXT NOT NULL,
    made_at        INTEGER,
    applied_at     INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, op_id)
);
CREATE INDEX ix_sync_op_device ON sync_op(workspace_id, device_id, applied_at);

CREATE TABLE visit_note (
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    id             TEXT NOT NULL,
    party_guid     TEXT,
    party_name     TEXT NOT NULL,
    note           TEXT NOT NULL,
    outcome        TEXT,
    visited_at     INTEGER NOT NULL,
    lat            REAL CHECK (lat IS NULL OR lat BETWEEN -90 AND 90),
    lng            REAL CHECK (lng IS NULL OR lng BETWEEN -180 AND 180),
    photo_ids      TEXT NOT NULL DEFAULT '[]',
    created_by     TEXT NOT NULL REFERENCES app_user(id),
    device_id      TEXT,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    updated_by     TEXT,
    version        INTEGER NOT NULL DEFAULT 1,
    deleted        INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    PRIMARY KEY (workspace_id, id)
);
CREATE INDEX ix_visit_note_party ON visit_note(workspace_id, party_guid, visited_at);
CREATE INDEX ix_visit_note_user ON visit_note(workspace_id, created_by, visited_at);

-- A field two people changed differently. The server keeps its value until someone chooses.
CREATE TABLE sync_conflict (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    entity         TEXT NOT NULL,
    entity_id      TEXT NOT NULL,
    field          TEXT NOT NULL,
    base_value     TEXT,
    server_value   TEXT,
    device_value   TEXT,
    op_id          TEXT NOT NULL,
    device_id      TEXT NOT NULL,
    user_id        TEXT NOT NULL,
    owner_user_id  TEXT,
    created_at     INTEGER NOT NULL,
    resolved_at    INTEGER,
    resolved_by    TEXT,
    resolution     TEXT CHECK (resolution IS NULL OR resolution IN ('kept_server', 'used_device'))
);
CREATE INDEX ix_sync_conflict_open ON sync_conflict(workspace_id, resolved_at, created_at);

-- Photos and other files sent from phones in pieces, so a weak signal can resume.
CREATE TABLE sync_file (
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    id             TEXT NOT NULL,
    sha256         TEXT NOT NULL,
    size           INTEGER NOT NULL CHECK (size BETWEEN 1 AND 26214400),
    mime           TEXT NOT NULL,
    received       INTEGER NOT NULL DEFAULT 0,
    status         TEXT NOT NULL DEFAULT 'partial' CHECK (status IN ('partial', 'complete')),
    created_by     TEXT NOT NULL,
    device_id      TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    completed_at   INTEGER,
    PRIMARY KEY (workspace_id, id)
);

-- Where each phone has got to, for the Devices screen and support.
CREATE TABLE sync_device_state (
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    device_id      TEXT NOT NULL,
    user_id        TEXT NOT NULL,
    last_pull_at   INTEGER,
    last_cursor    INTEGER NOT NULL DEFAULT 0,
    last_push_at   INTEGER,
    ops_applied    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, device_id)
);
