-- Phase 3a: parties (made from Tally and in Vahikosha), contacts, groups, territories and
-- follow-ups (calls, visits, promises to pay, disputes, balance confirmations).
--
-- Rules carried from Phase 1: every row carries its workspace; nothing is physically deleted
-- (parties are archived, entries are cancelled with a reason); IDs may be made on the device,
-- so a phone that saved an entry offline can send it again without creating a second one.

CREATE TABLE party_group (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    name          TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 100),
    archived_at   INTEGER,
    created_at    INTEGER NOT NULL,
    UNIQUE (workspace_id, name)
);

CREATE TABLE territory (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    name          TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 100),
    archived_at   INTEGER,
    created_at    INTEGER NOT NULL,
    UNIQUE (workspace_id, name)
);

-- One profile per customer, dealer, supplier, transporter or service partner.
-- A party made from Tally keeps the Tally ledger's GUID; its name follows the ledger's name.
-- A party made in Vahikosha has no ledger until "Push to Tally" creates one (on a press only).
CREATE TABLE party (
    id                  TEXT PRIMARY KEY,
    workspace_id        TEXT NOT NULL REFERENCES workspace(id),
    name                TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 200),
    source              TEXT NOT NULL CHECK (source IN ('tally', 'vahikosha')),
    tally_ledger_guid   TEXT,
    -- Tally group for a new ledger, and the side it sits on.
    tally_parent        TEXT,
    gstin               TEXT,
    pan                 TEXT,
    state               TEXT,
    address             TEXT,
    pincode             TEXT,
    phone               TEXT,
    email               TEXT,
    credit_days         INTEGER CHECK (credit_days IS NULL OR credit_days BETWEEN 0 AND 3650),
    credit_limit_paise  INTEGER CHECK (credit_limit_paise IS NULL OR credit_limit_paise >= 0),
    group_id            TEXT REFERENCES party_group(id),
    territory_id        TEXT REFERENCES territory(id),
    branch_id           TEXT REFERENCES branch(id),
    salesperson_id      TEXT REFERENCES app_user(id),
    collector_id        TEXT REFERENCES app_user(id),
    notes               TEXT,
    archived_at         INTEGER,
    created_at          INTEGER NOT NULL,
    created_by          TEXT REFERENCES app_user(id),
    updated_at          INTEGER NOT NULL,
    updated_by          TEXT REFERENCES app_user(id),
    version             INTEGER NOT NULL DEFAULT 1
);
CREATE UNIQUE INDEX ux_party_ledger ON party(workspace_id, tally_ledger_guid) WHERE tally_ledger_guid IS NOT NULL;
CREATE INDEX ix_party_name ON party(workspace_id, name COLLATE NOCASE);
CREATE INDEX ix_party_collector ON party(workspace_id, collector_id);
CREATE INDEX ix_party_salesperson ON party(workspace_id, salesperson_id);

CREATE TABLE party_role (
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    party_id      TEXT NOT NULL REFERENCES party(id),
    role          TEXT NOT NULL CHECK (role IN ('customer', 'dealer', 'supplier', 'transporter', 'service_partner')),
    PRIMARY KEY (party_id, role)
);
CREATE INDEX ix_party_role ON party_role(workspace_id, role);

CREATE TABLE party_contact (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    party_id      TEXT NOT NULL REFERENCES party(id),
    name          TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 100),
    designation   TEXT,
    mobile        TEXT,
    phone         TEXT,
    email         TEXT,
    whatsapp      INTEGER NOT NULL DEFAULT 1 CHECK (whatsapp IN (0, 1)),
    is_primary    INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
    archived_at   INTEGER,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);
CREATE INDEX ix_party_contact ON party_contact(party_id);

-- Calls, visits and notes; promises to pay; disputes on a bill; balance confirmations.
CREATE TABLE follow_up (
    id                  TEXT PRIMARY KEY,
    workspace_id        TEXT NOT NULL REFERENCES workspace(id),
    party_id            TEXT NOT NULL REFERENCES party(id),
    kind                TEXT NOT NULL CHECK (kind IN ('call', 'visit', 'note', 'promise', 'dispute', 'balance_confirmation')),
    note                TEXT,
    next_date           TEXT,
    assigned_to         TEXT REFERENCES app_user(id),
    promise_paise       INTEGER CHECK (promise_paise IS NULL OR promise_paise > 0),
    promise_date        TEXT,
    bill_name           TEXT,
    bc_as_of            TEXT,
    bc_balance_paise    INTEGER,
    -- open | done (calls/visits/notes), open | kept | cancelled (promises; "broken" is worked out
    -- from the date), open | resolved (disputes), sent | confirmed | disputed (confirmations).
    status              TEXT NOT NULL DEFAULT 'open',
    closed_note         TEXT,
    closed_at           INTEGER,
    closed_by           TEXT REFERENCES app_user(id),
    offline             INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    created_at          INTEGER NOT NULL,
    created_by          TEXT NOT NULL REFERENCES app_user(id),
    updated_at          INTEGER NOT NULL,
    version             INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX ix_follow_up_party ON follow_up(workspace_id, party_id, created_at);
CREATE INDEX ix_follow_up_due ON follow_up(workspace_id, status, next_date);

-- Push to Tally stays with the Owner and Accountants by default (Tarun's rule, 28 Nov 2026).
-- The Owner can still give it to another role on the Roles screen.
DELETE FROM role_permission
 WHERE module = 'tally' AND action = 'approve'
   AND role_id IN (SELECT id FROM role WHERE code = 'administrator' AND is_system = 1);
