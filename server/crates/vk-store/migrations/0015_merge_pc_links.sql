-- Links of the same PC in the same group become one PC link (run once at upgrade; safe to run
-- again). Every business fed by its own link points to it, then to the surviving link.
-- Every business fed by its own link today points to it.
UPDATE tally_link SET connector_id = (
    SELECT t.id FROM tally_connector t WHERE t.workspace_id = tally_link.workspace_id AND t.status = 'active')
WHERE connector_id IS NULL
  AND EXISTS (SELECT 1 FROM tally_connector t WHERE t.workspace_id = tally_link.workspace_id AND t.status = 'active');

-- Links of the same PC in the same group become one: the first one linked survives.
UPDATE tally_connector SET merged_into = (
    SELECT s.id FROM tally_connector s
    JOIN workspace sw ON sw.id = s.workspace_id
    JOIN workspace w ON w.id = tally_connector.workspace_id
    WHERE s.status = 'active' AND s.pc_name = tally_connector.pc_name AND sw.organisation_id = w.organisation_id
    ORDER BY s.linked_at, s.id LIMIT 1)
WHERE status = 'active';
UPDATE tally_link SET connector_id = (
    SELECT COALESCE(t.merged_into, t.id) FROM tally_connector t WHERE t.id = tally_link.connector_id)
WHERE connector_id IS NOT NULL;
UPDATE tally_connector SET status = 'unlinked', unlinked_at = CAST(strftime('%s', 'now') AS INTEGER) * 1000
WHERE status = 'active' AND merged_into IS NOT NULL AND merged_into <> id;
UPDATE tally_connector SET merged_into = NULL WHERE merged_into = id;

