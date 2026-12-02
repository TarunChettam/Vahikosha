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
        // Migrations may change table definitions in place; open the writer again so it reads
        // the schema fresh.
        if !migrate::run(&mut writer)?.is_empty() {
            drop(writer);
            writer = open_conn(&path, key, &opts, false)?;
        }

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

    /// Copy the whole database, consistently, into a new encrypted file at `dest` (same key).
    /// Readers and the writer keep working; the copy is a single snapshot.
    /// `dest` must not exist yet, so a backup can never overwrite anything.
    pub fn backup_to(&self, dest: &Path, key: &DbKey) -> Result<()> {
        if dest.exists() {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} already exists", dest.display()),
            )));
        }
        let opts = StoreOptions::default();
        let mut dst = open_conn(dest, key, &opts, false)?;
        self.read(|src| -> Result<()> {
            let b = rusqlite::backup::Backup::new(src, &mut dst)?;
            // -1 = all pages in one step, so the copy is one consistent snapshot.
            b.step(-1)?;
            Ok(())
        })?;
        // A standalone file: no WAL side files to lose when it is copied around.
        let _: String = dst.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
        dst.close().map_err(|(_, e)| Error::from(e))?;
        Ok(())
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

/// What a check of a database file found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReport {
    pub schema_version: i64,
    pub audit_entries: u64,
}

/// Open a database file read-only with `key` and check it fully: the key opens it, SQLite's
/// integrity and foreign-key checks pass, and the audit chain is unbroken. Used on every backup
/// before it is marked good, and again before a restore.
pub fn verify_file(path: &Path, key: &DbKey) -> Result<FileReport> {
    let conn = open_conn(path, key, &StoreOptions::default(), true)?;
    let res: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if res != "ok" {
        return Err(Error::Integrity(res));
    }
    if conn
        .prepare("PRAGMA foreign_key_check")?
        .query([])?
        .next()?
        .is_some()
    {
        return Err(Error::Integrity("foreign key violations found".into()));
    }
    let schema_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |r| r.get(0),
    )?;
    if schema_version > crate::migrate::latest_version() {
        return Err(Error::SchemaTooNew {
            found: schema_version,
            known: crate::migrate::latest_version(),
        });
    }
    let audit_entries = crate::audit::verify(&conn)?;
    Ok(FileReport {
        schema_version,
        audit_entries,
    })
}
