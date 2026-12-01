-- The web app: a browser can be an approved device too. Its key pair is made in the browser
-- (WebCrypto, P-256, private key not exportable) and kept in the browser's own storage.
--
-- Only the CHECK list of the device table changes, which does not touch stored rows, so the
-- table definition is updated in place (the documented way to loosen a CHECK in SQLite).
PRAGMA writable_schema = ON;
UPDATE sqlite_schema
   SET sql = replace(sql, 'CHECK (platform IN (''windows'',''android''))', 'CHECK (platform IN (''windows'',''android'',''browser''))')
 WHERE type = 'table' AND name = 'device';
PRAGMA writable_schema = OFF;
