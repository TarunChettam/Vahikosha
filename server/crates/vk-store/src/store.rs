use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

use crate::{Error, Result, migrate};

/// 256-bit database key. Comes from the OS key store (Windows DPAPI) on the office PC;
/// it is never written to disk in the clear.
#[derive(Clone)]
pub struct DbKey([u8; 32]);

impl DbKey {
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
    fn pragma_value(&self) -> String {
        // Raw-key form: SQLCipher uses the bytes directly, skipping passphrase derivation.
        format!("\"x'{}'\"", hex::encode(self.0))
    }
}

impl std::fmt::Debug for DbKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DbKey(**redacted**)")
    }
}

#[derive(Debug, Clone)]
pub struct StoreOptions {
    pub readers: usize,
    pub busy_timeout: Duration,
}

impl Default for StoreOptions {
    fn default() -> Self {
        Self {
            readers: 4,
            busy_timeout: Duration::from_secs(5),
        }
    }
}

pub struct Store {
    path: PathBuf,
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
}

fn open_conn(path: &Path, key: &DbKey, opts: &StoreOptions, read_only: bool) -> Result<Connection> {
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };
    let conn = Connection::open_with_flags(path, flags)?;
    // The key must be the first statement on a SQLCipher connection.
    conn.execute_batch(&format!("PRAGMA key = {};", key.pragma_value()))?;
    // Reading the schema fails if the key is wrong or the file is not ours.
    if conn
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })
        .is_err()
    {
        return Err(Error::WrongKeyOrNotADatabase);
    }
    conn.busy_timeout(opts.busy_timeout)?;
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA synchronous = FULL;
         PRAGMA temp_store = MEMORY;
         PRAGMA trusted_schema = OFF;",
    )?;
    Ok(conn)
}

impl Store {
    /// Open (or create) the office database, apply migrations and start the reader pool.
    pub fn open(path: impl AsRef<Path>, key: &DbKey, opts: StoreOptions) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut writer = open_conn(&path, key, &opts, false)?;
        let mode: String = writer.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::Integrity(format!(
                "could not switch to WAL mode (got {mode})"
            )));
        }
        migrate::run(&mut writer)?;

        let mut readers = Vec::with_capacity(opts.readers.max(1));
        for _ in 0..opts.readers.max(1) {
            readers.push(Mutex::new(open_conn(&path, key, &opts, true)?));
        }
        Ok(Self {
            path,
            writer: Mutex::new(writer),
            readers,
            next_reader: AtomicUsize::new(0),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Run `f` inside one IMMEDIATE transaction on the single writer connection.
    /// Commits if `f` returns Ok, rolls back otherwise.
    pub fn write<T, E>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T, E>) -> Result<T, E>
    where
        E: From<Error>,
    {
        let mut conn = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| E::from(Error::from(e)))?;
        let out = f(&tx)?;
        tx.commit().map_err(|e| E::from(Error::from(e)))?;
        Ok(out)
    }

    /// Run `f` on a read-only connection. Readers never block the writer (WAL).
    pub fn read<T, E>(&self, f: impl FnOnce(&Connection) -> Result<T, E>) -> Result<T, E> {
        let n = self.readers.len();
        let start = self.next_reader.fetch_add(1, Ordering::Relaxed) % n;
        for i in 0..n {
            if let Ok(conn) = self.readers[(start + i) % n].try_lock() {
                return f(&conn);
            }
        }
        let conn = self.readers[start]
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        f(&conn)
    }

    /// Full integrity check plus foreign-key check. Used before marking a backup good.
    pub fn integrity_check(&self) -> Result<()> {
        self.read(|c| {
            let res: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            if res != "ok" {
                return Err(Error::Integrity(res));
            }
            let mut stmt = c.prepare("PRAGMA foreign_key_check")?;
            if stmt.query([])?.next()?.is_some() {
                return Err(Error::Integrity("foreign key violations found".into()));
            }
            Ok(())
        })
    }

    pub fn schema_version(&self) -> Result<i64> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_version",
                [],
                |r| r.get(0),
            )?)
        })
    }
}
