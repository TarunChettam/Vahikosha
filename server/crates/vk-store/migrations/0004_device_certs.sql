-- Device certificates for reaching the office from outside (through the relay).
-- The office has its own small certificate authority (key sealed in the data folder). Each
-- approved device gets a certificate for its own device key. A phone coming through the relay
-- must show one that is not revoked, for a device that is still approved somewhere.

CREATE TABLE device_cert (
    serial        TEXT PRIMARY KEY,           -- hex, random
    device_id     TEXT NOT NULL REFERENCES device(id),
    cert_sha256   TEXT NOT NULL UNIQUE,       -- hex SHA-256 of the DER certificate
    cert_der      BLOB NOT NULL,
    issued_at     INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,
    revoked_at    INTEGER,
    revoke_reason TEXT
);
CREATE INDEX device_cert_by_device ON device_cert(device_id, revoked_at);
