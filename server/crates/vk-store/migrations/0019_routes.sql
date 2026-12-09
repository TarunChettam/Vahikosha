-- Phase 5c: routes (beats), daily visit plans and field visits, kept in Vahikosha only.
--
-- Tarun's answers (4 Dec 2026):
-- - Location is taken only at visit check-in: one reading, at that moment, with its accuracy.
--   Never tracked continuously, never in the background, never at check-out or delivery.
-- - Phones with no signal record visits; the phone makes the visit's ID so a resend stores one
--   visit, and says the day it saved it (written_at), like offline sales documents.
-- - No new roles: the existing routes permissions are used.
-- - Nothing here writes to Tally.
--
-- A route belongs to one business. A visit plan belongs to one person for one day across the
-- organisation (a field person may visit parties of several companies in a day); each planned
-- stop names its business and party. Visits are never deleted: a wrong one is cancelled with a
-- reason. A plan stop that has a visit cannot be removed from its plan.
--
-- Forward-only like every migration here: it adds tables, indexes and four nullable party
-- columns, so nothing existing is rewritten. To back it out by hand (after a backup, with the
-- server stopped):
--   DROP TABLE visit_link; DROP TABLE visit; DROP TABLE visit_plan_stop; DROP TABLE visit_plan;
--   DROP TABLE route_stop; DROP TABLE route;
--   ALTER TABLE party DROP COLUMN location_set_by; ALTER TABLE party DROP COLUMN location_set_at;
--   ALTER TABLE party DROP COLUMN lng; ALTER TABLE party DROP COLUMN lat;
--   DELETE FROM schema_version WHERE version = 19;
-- An older server refuses a database at version 19, so restoring the pre-upgrade backup is the
-- normal way back.

CREATE TABLE route (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    name          TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 120),
    -- Days of the week it runs, in week order, e.g. "mon,thu"; NULL for any day.
    days          TEXT,
    assigned_to   TEXT REFERENCES app_user(id),
    notes         TEXT,
    archived_at   INTEGER,
    archived_by   TEXT REFERENCES app_user(id),
    created_at    INTEGER NOT NULL,
    created_by    TEXT NOT NULL REFERENCES app_user(id),
    updated_at    INTEGER NOT NULL,
    updated_by    TEXT REFERENCES app_user(id),
    version       INTEGER NOT NULL DEFAULT 1
);
-- One live route of a name per business; archived ones may share it.
CREATE UNIQUE INDEX ux_route_name ON route(workspace_id, name COLLATE NOCASE) WHERE archived_at IS NULL;
CREATE INDEX ix_route_assigned ON route(workspace_id, assigned_to);

-- The parties of a route, in order. The server checks each party is of the route's business.
CREATE TABLE route_stop (
    route_id  TEXT NOT NULL REFERENCES route(id),
    party_id  TEXT NOT NULL REFERENCES party(id),
    position  INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (route_id, party_id)
);
CREATE INDEX ix_route_stop_party ON route_stop(party_id);

CREATE TABLE visit_plan (
    id               TEXT PRIMARY KEY,
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    person_id        TEXT NOT NULL REFERENCES app_user(id),
    plan_date        TEXT NOT NULL,
    notes            TEXT,
    created_at       INTEGER NOT NULL,
    created_by       TEXT NOT NULL REFERENCES app_user(id),
    updated_at       INTEGER NOT NULL,
    updated_by       TEXT REFERENCES app_user(id),
    version          INTEGER NOT NULL DEFAULT 1,
    UNIQUE (organisation_id, person_id, plan_date)
);

-- Status 'visited' is never stored: a stop is visited when it has a visit that is not cancelled.
CREATE TABLE visit_plan_stop (
    id            TEXT PRIMARY KEY,
    plan_id       TEXT NOT NULL REFERENCES visit_plan(id),
    workspace_id  TEXT NOT NULL REFERENCES workspace(id),
    party_id      TEXT NOT NULL REFERENCES party(id),
    position      INTEGER NOT NULL CHECK (position >= 0),
    route_id      TEXT REFERENCES route(id),
    status        TEXT NOT NULL DEFAULT 'planned' CHECK (status IN ('planned', 'skipped')),
    skip_reason   TEXT,
    skipped_at    INTEGER,
    skipped_by    TEXT REFERENCES app_user(id),
    UNIQUE (plan_id, workspace_id, party_id),
    CHECK (status <> 'skipped' OR skip_reason IS NOT NULL)
);
CREATE INDEX ix_visit_plan_stop_party ON visit_plan_stop(workspace_id, party_id);

CREATE TABLE visit (
    id               TEXT PRIMARY KEY,
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    workspace_id     TEXT NOT NULL REFERENCES workspace(id),
    party_id         TEXT NOT NULL REFERENCES party(id),
    person_id        TEXT NOT NULL REFERENCES app_user(id),
    plan_stop_id     TEXT REFERENCES visit_plan_stop(id),
    -- The phone's clock at check-in (ms), and the India date the phone saved it on.
    checked_in_at    INTEGER NOT NULL,
    written_at       TEXT,
    -- The one reading taken at check-in, or why there is none.
    lat              REAL CHECK (lat IS NULL OR lat BETWEEN -90 AND 90),
    lng              REAL CHECK (lng IS NULL OR lng BETWEEN -180 AND 180),
    accuracy_m       REAL CHECK (accuracy_m IS NULL OR accuracy_m >= 0),
    location_status  TEXT NOT NULL CHECK (location_status IN ('ok', 'denied', 'unavailable', 'timeout')),
    -- From the party's saved location, worked out by the server at check-in.
    distance_m       REAL CHECK (distance_m IS NULL OR distance_m >= 0),
    outcome          TEXT CHECK (outcome IS NULL OR outcome IN ('order_taken', 'payment_collected', 'follow_up', 'no_order', 'shop_closed', 'not_met', 'other')),
    note             TEXT,
    next_visit_on    TEXT,
    -- Time only: no location is taken at check-out.
    checked_out_at   INTEGER,
    status           TEXT NOT NULL DEFAULT 'ok' CHECK (status IN ('ok', 'cancelled')),
    cancel_reason    TEXT,
    cancelled_at     INTEGER,
    cancelled_by     TEXT REFERENCES app_user(id),
    offline          INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    created_at       INTEGER NOT NULL,
    created_by       TEXT NOT NULL REFERENCES app_user(id),
    updated_at       INTEGER NOT NULL,
    updated_by       TEXT REFERENCES app_user(id),
    version          INTEGER NOT NULL DEFAULT 1,
    CHECK (location_status <> 'ok' OR (lat IS NOT NULL AND lng IS NOT NULL AND accuracy_m IS NOT NULL)),
    CHECK (location_status = 'ok' OR (lat IS NULL AND lng IS NULL AND accuracy_m IS NULL AND distance_m IS NULL)),
    CHECK (status <> 'cancelled' OR cancel_reason IS NOT NULL),
    CHECK (checked_out_at IS NULL OR checked_out_at >= checked_in_at)
);
CREATE INDEX ix_visit_party ON visit(workspace_id, party_id, checked_in_at);
CREATE INDEX ix_visit_person ON visit(person_id, checked_in_at);
CREATE INDEX ix_visit_stop ON visit(plan_stop_id);
CREATE INDEX ix_visit_org ON visit(organisation_id, checked_in_at);

-- What came of a visit: orders (sales_doc), receipts (money_entry) and follow-ups (follow_up).
-- The server checks each one is of the visit's business and party.
CREATE TABLE visit_link (
    visit_id   TEXT NOT NULL REFERENCES visit(id),
    kind       TEXT NOT NULL CHECK (kind IN ('order', 'money', 'followup')),
    target_id  TEXT NOT NULL,
    PRIMARY KEY (visit_id, kind, target_id)
);
CREATE INDEX ix_visit_link_target ON visit_link(kind, target_id);

-- The shop's location, copied from a visit with a good reading by someone who may edit parties.
ALTER TABLE party ADD COLUMN lat REAL CHECK (lat IS NULL OR lat BETWEEN -90 AND 90);
ALTER TABLE party ADD COLUMN lng REAL CHECK (lng IS NULL OR lng BETWEEN -180 AND 180);
ALTER TABLE party ADD COLUMN location_set_at INTEGER;
ALTER TABLE party ADD COLUMN location_set_by TEXT REFERENCES app_user(id);
