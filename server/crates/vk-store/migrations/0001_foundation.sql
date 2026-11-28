-- Vahikosha office database, migration 0001: foundation.
-- Conventions for every business table:
--   id          TEXT  UUIDv7, created on the device that made the record (works offline)
--   created_at  INTEGER  Unix time in milliseconds, UTC
--   updated_at  INTEGER  Unix time in milliseconds, UTC
--   version     INTEGER  bumped on every change; used for conflict checks during sync
--   deleted_at  INTEGER  soft delete only; rows are never physically removed

-- The single office server this database belongs to.
CREATE TABLE server_identity (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    singleton   INTEGER NOT NULL DEFAULT 1 UNIQUE CHECK (singleton = 1)
);

CREATE TABLE organisation (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL CHECK (length(trim(name)) > 0),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    version     INTEGER NOT NULL DEFAULT 1
);

-- A workspace is one business. Every business record carries workspace_id.
CREATE TABLE workspace (
    id                          TEXT PRIMARY KEY,
    organisation_id             TEXT NOT NULL REFERENCES organisation(id),
    name                        TEXT NOT NULL CHECK (length(trim(name)) > 0),
    business_type               TEXT,
    gstin                       TEXT CHECK (gstin IS NULL OR length(gstin) = 15),
    pan                         TEXT CHECK (pan IS NULL OR length(pan) = 10),
    state_code                  TEXT,
    financial_year_start_month  INTEGER NOT NULL DEFAULT 4 CHECK (financial_year_start_month BETWEEN 1 AND 12),
    currency                    TEXT NOT NULL DEFAULT 'INR',
    created_at                  INTEGER NOT NULL,
    updated_at                  INTEGER NOT NULL,
    version                     INTEGER NOT NULL DEFAULT 1,
    deleted_at                  INTEGER
);
CREATE INDEX ix_workspace_org ON workspace(organisation_id);

CREATE TABLE branch (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    code          TEXT NOT NULL,
    name          TEXT NOT NULL CHECK (length(trim(name)) > 0),
    address       TEXT,
    state_code    TEXT,
    pin           TEXT,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    version       INTEGER NOT NULL DEFAULT 1,
    deleted_at    INTEGER,
    UNIQUE (workspace_id, code)
);

-- People. One login works across every workspace the person is a member of.
CREATE TABLE app_user (
    id                    TEXT PRIMARY KEY,
    login_id              TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (length(login_id) BETWEEN 3 AND 64),
    display_name          TEXT NOT NULL,
    email                 TEXT,
    mobile                TEXT,
    designation           TEXT,
    department            TEXT,
    language              TEXT NOT NULL DEFAULT 'en-IN',
    timezone              TEXT NOT NULL DEFAULT 'Asia/Kolkata',
    password_hash         TEXT NOT NULL,           -- Argon2id PHC string
    totp_secret_enc       BLOB,                    -- encrypted with the server data key
    totp_enabled          INTEGER NOT NULL DEFAULT 0 CHECK (totp_enabled IN (0, 1)),
    totp_last_step        INTEGER,                 -- last accepted 30-second step; blocks code reuse
    must_change_password  INTEGER NOT NULL DEFAULT 0 CHECK (must_change_password IN (0, 1)),
    failed_logins         INTEGER NOT NULL DEFAULT 0,
    locked_until          INTEGER,
    status                TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL,
    version               INTEGER NOT NULL DEFAULT 1
);

-- Roles are per workspace, seeded from the built-in templates when a workspace is created,
-- so each business can adjust its own roles.
CREATE TABLE role (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    code          TEXT NOT NULL,
    name          TEXT NOT NULL,
    description   TEXT,
    is_system     INTEGER NOT NULL DEFAULT 0 CHECK (is_system IN (0, 1)),
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    version       INTEGER NOT NULL DEFAULT 1,
    deleted_at    INTEGER,
    UNIQUE (workspace_id, code)
);

-- What a role may do: an action on a module, within a scope.
CREATE TABLE role_permission (
    role_id  TEXT NOT NULL REFERENCES role(id),
    module   TEXT NOT NULL,
    action   TEXT NOT NULL CHECK (action IN ('view','create','edit','delete','approve','export','print','assign','manage')),
    scope    TEXT NOT NULL CHECK (scope IN ('workspace','branch','own')),
    PRIMARY KEY (role_id, module, action)
);

CREATE TABLE workspace_member (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    user_id       TEXT NOT NULL REFERENCES app_user(id),
    role_id       TEXT NOT NULL REFERENCES role(id),
    status        TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','removed')),
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    version       INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, user_id)
);
CREATE INDEX ix_member_user ON workspace_member(user_id);

-- Branches a member is limited to. No rows = all branches of the workspace.
CREATE TABLE member_branch (
    member_id  TEXT NOT NULL REFERENCES workspace_member(id),
    branch_id  TEXT NOT NULL REFERENCES branch(id),
    PRIMARY KEY (member_id, branch_id)
);

-- Per-user, per-workspace defaults (Tally company, branch, financial year, warehouse...).
CREATE TABLE user_default (
    user_id       TEXT NOT NULL REFERENCES app_user(id),
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    key           TEXT NOT NULL,
    value         TEXT NOT NULL,
    updated_at    INTEGER NOT NULL,
    PRIMARY KEY (user_id, workspace_id, key)
);

-- Time-limited access for Vahikosha Support, granted by the Owner.
CREATE TABLE support_access_grant (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspace(id),
    granted_by     TEXT NOT NULL REFERENCES app_user(id),
    support_user   TEXT NOT NULL REFERENCES app_user(id),
    reason         TEXT NOT NULL,
    starts_at      INTEGER NOT NULL,
    expires_at     INTEGER NOT NULL CHECK (expires_at > starts_at),
    revoked_at     INTEGER,
    created_at     INTEGER NOT NULL
);

-- Devices. Identity is a random ID plus a key pair made on the device (P-256),
-- never a MAC address, IMEI or serial number.
CREATE TABLE device (
    id                TEXT PRIMARY KEY,
    name              TEXT NOT NULL,
    platform          TEXT NOT NULL CHECK (platform IN ('windows','android')),
    os_version        TEXT,
    app_version       TEXT,
    public_key        BLOB NOT NULL,
    key_fingerprint   TEXT NOT NULL UNIQUE,
    security_status   TEXT NOT NULL DEFAULT 'ok' CHECK (security_status IN ('ok','warning','compromised')),
    registered_at     INTEGER NOT NULL,
    last_seen_at      INTEGER,
    last_sync_at      INTEGER
);

-- A device attached to a workspace for a user. Rows are never deleted, so the history stays.
CREATE TABLE device_attachment (
    id                         TEXT PRIMARY KEY,
    device_id                  TEXT NOT NULL REFERENCES device(id),
    workspace_id               TEXT NOT NULL REFERENCES workspace(id),
    user_id                    TEXT NOT NULL REFERENCES app_user(id),
    status                     TEXT NOT NULL CHECK (status IN ('pending','active','rejected','detached','revoked','replaced')),
    requested_at               INTEGER NOT NULL,
    decided_at                 INTEGER,
    decided_by                 TEXT REFERENCES app_user(id),
    decision_note              TEXT,
    activated_at               INTEGER,
    ended_at                   INTEGER,
    replaced_by_attachment_id  TEXT REFERENCES device_attachment(id),
    version                    INTEGER NOT NULL DEFAULT 1
);
-- At most one live (pending or active) attachment per device per workspace.
CREATE UNIQUE INDEX ux_attachment_live ON device_attachment(device_id, workspace_id)
    WHERE status IN ('pending','active');
CREATE INDEX ix_attachment_workspace ON device_attachment(workspace_id, status);

CREATE TABLE device_session (
    id            TEXT PRIMARY KEY,
    device_id     TEXT NOT NULL REFERENCES device(id),
    user_id       TEXT NOT NULL REFERENCES app_user(id),
    token_hash    TEXT NOT NULL UNIQUE,     -- SHA-256 of the bearer token; the token itself is never stored
    created_at    INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,
    last_used_at  INTEGER NOT NULL,
    revoked_at    INTEGER,
    -- 1 while an Owner or Administrator has not yet set up their app code (TOTP):
    -- such a session may only reach the app-code setup endpoints.
    restricted    INTEGER NOT NULL DEFAULT 0 CHECK (restricted IN (0, 1))
);
CREATE INDEX ix_session_device ON device_session(device_id);
CREATE INDEX ix_session_user ON device_session(user_id);

-- One-time codes that let a new device ask to join a workspace for a given person.
-- Only the hash is stored. A used or expired code cannot be used again.
CREATE TABLE pairing_code (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    user_id       TEXT NOT NULL REFERENCES app_user(id),
    code_hash     TEXT NOT NULL UNIQUE,
    created_by    TEXT NOT NULL REFERENCES app_user(id),
    created_at    INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,
    used_at       INTEGER,
    used_by_device TEXT REFERENCES device(id)
);

CREATE TABLE device_event (
    id            TEXT PRIMARY KEY,
    device_id     TEXT NOT NULL REFERENCES device(id),
    workspace_id  TEXT REFERENCES workspace(id),
    kind          TEXT NOT NULL,
    actor_user_id TEXT REFERENCES app_user(id),
    at            INTEGER NOT NULL,
    detail        TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(detail))
);
CREATE INDEX ix_device_event_device ON device_event(device_id, at);

-- Append-only, hash-chained audit log. Each row's hash covers the previous row's hash,
-- so a changed or removed row breaks the chain and is detected by verification.
CREATE TABLE audit_log (
    seq              INTEGER PRIMARY KEY AUTOINCREMENT,
    id               TEXT NOT NULL UNIQUE,
    at               INTEGER NOT NULL,
    workspace_id     TEXT,
    actor_user_id    TEXT,
    actor_device_id  TEXT,
    action           TEXT NOT NULL,
    entity_type      TEXT NOT NULL,
    entity_id        TEXT,
    detail           TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(detail)),
    prev_hash        TEXT NOT NULL,
    hash             TEXT NOT NULL
);
CREATE INDEX ix_audit_workspace ON audit_log(workspace_id, at);
CREATE INDEX ix_audit_entity ON audit_log(entity_type, entity_id);

CREATE TRIGGER audit_log_no_update BEFORE UPDATE ON audit_log
BEGIN
    SELECT RAISE(ABORT, 'audit_log is append-only');
END;

CREATE TRIGGER audit_log_no_delete BEFORE DELETE ON audit_log
BEGIN
    SELECT RAISE(ABORT, 'audit_log is append-only');
END;
