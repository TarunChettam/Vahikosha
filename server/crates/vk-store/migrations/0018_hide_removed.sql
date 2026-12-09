-- "Delete" a device or a person from the Administration lists (Tarun, 9 Dec 2026).
-- Nothing is physically removed: the row is only hidden from the list, so device history,
-- the audit log and everything the person did stay intact. A hidden person can be added again.
ALTER TABLE device_attachment ADD COLUMN hidden_at INTEGER;
ALTER TABLE workspace_member ADD COLUMN hidden_at INTEGER;
