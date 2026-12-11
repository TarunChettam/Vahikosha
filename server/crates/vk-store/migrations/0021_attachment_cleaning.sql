-- Phase 5d follow-up (owner's decision, 11 Dec 2026): photos copied from money_attachment in
-- migration 20 were stored before the server took metadata out, so they may carry EXIF and GPS.
-- This marks them; the server cleans them once at start-up (taking EXIF/GPS out, working out the
-- SHA-256 and size again) and records it in the audit log, one entry per business with a count.
--
-- clean_state: 0 = nothing to do, 1 = waiting to be cleaned, 2 = could not be read (left as it
-- was; listed in the audit entry). The start-up pass only touches rows at 1 and sets each to 0 or
-- 2 in the same transaction as its audit entry, so it runs once.
--
-- Forward-only: it adds one column with a default, so nothing existing is rewritten here. The
-- way back is the backup taken before the upgrade. An older server refuses a database at
-- version 21.

ALTER TABLE attachment ADD COLUMN clean_state INTEGER NOT NULL DEFAULT 0 CHECK (clean_state IN (0, 1, 2));

UPDATE attachment SET clean_state = 1
 WHERE target_kind = 'money_entry' AND mime IN ('image/jpeg', 'image/png', 'image/webp')
   AND id IN (SELECT id FROM money_attachment);
