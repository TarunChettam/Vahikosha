-- Phase 5d: attachments (photos and bill copies), kept in Vahikosha only.
--
-- Tarun's answers (Phase 5 plan Q9 and Q10, re-explained 11 Dec 2026):
-- - Files can be attached to money entries, sales documents (orders, returns...), dispatches,
--   visits, parties and Tally vouchers. They stay in Vahikosha and are never written into Tally.
--   A Tally voucher's files are linked by the voucher's GUID, its stable identity.
-- - A removed file is never deleted: it is hidden from normal view and kept with who removed it,
--   when and why. People who may remove files can still see it in history.
-- - Phones with no signal take photos; they upload once the thing they belong to has reached the
--   server. The phone makes the file's ID, so a resend stores one file, and says the India date
--   it saved it (written_at).
-- - Photos never carry GPS: the server stores the cleaned bytes (EXIF and other metadata taken
--   out) and the SHA-256 of the cleaned bytes.
--
-- Permissions: a new "attachments" module (view, create, delete), added below to the built-in
-- roles of existing businesses. New businesses get it from the role templates. Removing files is
-- Owner, Administrator and Accountant by default (one permission, so the Owner can change it).
--
-- money_attachment (Phase 3) is copied here with the same IDs and left in place, unused; nothing
-- is dropped. Two copies of the same file on the same entry keep the first as active and mark the
-- later ones removed, so the "same file once per thing" rule holds.
--
-- Forward-only like every migration here. The way back is to restore the backup taken before the
-- upgrade (with the server stopped). By hand, after a backup:
--   DROP TABLE attachment;
--   DELETE FROM role_permission WHERE module = 'attachments';
--   DELETE FROM schema_version WHERE version = 20;
-- Files added after the upgrade would be lost that way, and money entry files added after the
-- upgrade would not be in money_attachment. An older server refuses a database at version 20.

CREATE TABLE attachment (
    id               TEXT PRIMARY KEY,
    organisation_id  TEXT NOT NULL REFERENCES organisation(id),
    workspace_id     TEXT NOT NULL REFERENCES workspace(id),
    target_kind      TEXT NOT NULL CHECK (target_kind IN ('money_entry', 'sales_doc', 'dispatch', 'visit', 'tally_voucher', 'party')),
    -- For tally_voucher: the voucher GUID. For sales_doc: the document ID (workspace_id is the
    -- business of the part the person attached through).
    target_id        TEXT NOT NULL CHECK (length(target_id) BETWEEN 1 AND 128),
    file_name        TEXT NOT NULL CHECK (length(file_name) BETWEEN 1 AND 120),
    mime             TEXT NOT NULL CHECK (mime IN ('image/jpeg', 'image/png', 'image/webp', 'application/pdf')),
    size_bytes       INTEGER NOT NULL CHECK (size_bytes > 0 AND size_bytes <= 10485760),
    sha256           TEXT NOT NULL CHECK (length(sha256) = 64),
    bytes            BLOB NOT NULL,
    width            INTEGER CHECK (width IS NULL OR width > 0),
    height           INTEGER CHECK (height IS NULL OR height > 0),
    caption          TEXT CHECK (caption IS NULL OR length(caption) <= 200),
    status           TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'removed')),
    removed_at       INTEGER,
    removed_by       TEXT REFERENCES app_user(id),
    remove_reason    TEXT,
    offline          INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
    written_at       TEXT,
    created_at       INTEGER NOT NULL,
    created_by       TEXT NOT NULL REFERENCES app_user(id),
    CHECK (status <> 'removed' OR (removed_at IS NOT NULL AND remove_reason IS NOT NULL))
);
CREATE INDEX ix_attachment_target ON attachment(workspace_id, target_kind, target_id, status);

INSERT INTO attachment (id, organisation_id, workspace_id, target_kind, target_id, file_name, mime, size_bytes, sha256, bytes,
                        status, offline, created_at, created_by)
SELECT m.id, w.organisation_id, m.workspace_id, 'money_entry', m.entry_id,
       CASE WHEN length(trim(m.file_name)) = 0 THEN 'file' ELSE substr(m.file_name, 1, 120) END,
       m.mime, m.size_bytes, m.sha256, m.bytes, 'active', 0, m.created_at, m.created_by
FROM money_attachment m JOIN workspace w ON w.id = m.workspace_id;

-- The same file twice on one entry: the first stays, the later copies are kept as removed.
UPDATE attachment
   SET status = 'removed', removed_at = created_at, remove_reason = 'Same file already attached (found during upgrade)'
 WHERE target_kind = 'money_entry'
   AND EXISTS (
       SELECT 1 FROM attachment f
        WHERE f.workspace_id = attachment.workspace_id AND f.target_kind = attachment.target_kind
          AND f.target_id = attachment.target_id AND f.sha256 = attachment.sha256
          AND (f.created_at < attachment.created_at OR (f.created_at = attachment.created_at AND f.id < attachment.id))
   );

-- The same file once per thing (while active): sending it again returns the one already there.
CREATE UNIQUE INDEX ux_attachment_file ON attachment(workspace_id, target_kind, target_id, sha256) WHERE status = 'active';

-- The attachments module for the built-in roles of existing businesses (same as the templates).
INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'attachments', a.action, 'workspace'
FROM role r JOIN (SELECT 'view' AS action UNION ALL SELECT 'create' UNION ALL SELECT 'delete') a
WHERE r.is_system = 1 AND r.code IN ('owner', 'administrator', 'accountant');

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'attachments', a.action, 'own'
FROM role r JOIN (SELECT 'view' AS action UNION ALL SELECT 'create') a
WHERE r.is_system = 1 AND r.code IN ('salesperson', 'collection_executive', 'service_technician');

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'attachments', a.action, 'branch'
FROM role r JOIN (SELECT 'view' AS action UNION ALL SELECT 'create') a
WHERE r.is_system = 1 AND r.code = 'warehouse_staff';

INSERT OR IGNORE INTO role_permission (role_id, module, action, scope)
SELECT r.id, 'attachments', 'view', 'workspace'
FROM role r WHERE r.is_system = 1 AND r.code IN ('viewer', 'outside_ca');
