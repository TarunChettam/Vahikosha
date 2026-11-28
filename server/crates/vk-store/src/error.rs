use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("the database key is wrong, or the file is not a Vahikosha database")]
    WrongKeyOrNotADatabase,

    #[error(
        "the database was made by a newer Vahikosha (schema {found}, this version knows up to {known})"
    )]
    SchemaTooNew { found: i64, known: i64 },

    #[error("migration {version} ({name}) was changed after it was applied; refusing to continue")]
    MigrationChanged { version: i64, name: String },

    #[error("database integrity check failed: {0}")]
    Integrity(String),

    #[error("audit log chain is broken at entry {seq}")]
    AuditChainBroken { seq: i64 },

    #[error("{0}")]
    Json(#[from] serde_json::Error),

    #[error("{0}")]
    Io(#[from] std::io::Error),
}
