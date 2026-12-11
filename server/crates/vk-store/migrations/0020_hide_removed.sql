-- Deleting a device or a person from Administration (Tarun, 9 Dec 2026). Rows are kept for the
-- audit log and history; hidden_at only takes them off the Devices and Users lists.
ALTER TABLE device_attachment ADD COLUMN hidden_at INTEGER;
ALTER TABLE workspace_member ADD COLUMN hidden_at INTEGER;
