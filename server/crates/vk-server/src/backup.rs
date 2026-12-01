//! Local backup and restore (v1).
//!
//! A backup is a folder `backups/<UTC time>-<id>/` holding:
//! * `office.vkdb`            the whole database, a consistent snapshot, still encrypted;
//! * `db.key.recovery.json`   the database key wrapped with the Owner's recovery code;
//! * `tls/`                   the server certificate (its private key is sealed with the database key),
//!   so paired phones and PCs keep working after a restore;
//! * `manifest.json`          written last: sizes and SHA-256 of every file, and what the checks found.
//!
//! Rules: a backup is built in a `.partial-*` folder and renamed into place only after the copy
//! has been opened and fully checked (key, integrity, foreign keys, audit chain). A folder without
//! a manifest is never treated as a backup. Old backups are removed only after a new one is good,
//! and the newest good one is never removed.
//!
//! Restore runs on a PC where the server is stopped: the files are checked against the manifest,
//! the recovery code unwraps the key, the database is checked again, and only then is it put in
//! place. An existing database is never overwritten; it is moved aside first.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vk_store::{DbKey, Store};

use crate::keys::{KeyError, KeyStore};

pub const MANIFEST: &str = "manifest.json";
pub const DB_FILE: &str = "office.vkdb";
pub const RECOVERY_FILE: &str = "db.key.recovery.json";
pub const FORMAT: u32 = 1;
/// How many good backups to keep on this PC.
pub const KEEP: usize = 14;

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{0}")]
    Store(#[from] vk_store::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Key(#[from] KeyError),
    #[error("the recovery code has not been made yet; finish setup first")]
    NoRecovery,
    #[error("this is not a Vahikosha backup folder (no manifest)")]
    NotABackup,
    #[error("backup format {0} is newer than this Vahikosha understands")]
    FormatTooNew(u32),
    #[error("the backup file {0} is damaged or was changed (checksum does not match)")]
    Checksum(String),
    #[error("the recovery code is wrong for this backup")]
    WrongRecoveryCode,
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub id: String,
    pub created_at: i64,
    pub kind: String,
    pub server_id: Option<String>,
    pub app_version: String,
    pub schema_version: i64,
    pub audit_entries: u64,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupInfo {
    pub id: String,
    pub folder: String,
    pub created_at: i64,
    pub kind: String,
    pub size: u64,
    pub schema_version: i64,
    pub status: &'static str,
}

pub fn backups_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backups")
}

fn sha256_file(path: &Path) -> std::io::Result<(u64, String)> {
    use std::io::Read;
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        h.update(&buf[..n]);
    }
    Ok((size, hex::encode(h.finalize())))
}

fn entry(root: &Path, rel: &str) -> std::io::Result<FileEntry> {
    let (size, sha256) = sha256_file(&root.join(rel))?;
    Ok(FileEntry {
        path: rel.to_string(),
        size,
        sha256,
    })
}

fn sync_dir(path: &Path) {
    // Best effort: make the rename durable where the OS allows opening a folder.
    if let Ok(f) = fs::File::open(path) {
        let _ = f.sync_all();
    }
}

/// Make a backup now. Returns its manifest once it is complete and checked.
pub fn create(
    store: &Store,
    key: &DbKey,
    data_dir: &Path,
    server_id: Option<String>,
    kind: &str,
) -> Result<Manifest, BackupError> {
    let recovery_src = data_dir.join("keys").join(RECOVERY_FILE);
    if !recovery_src.exists() {
        return Err(BackupError::NoRecovery);
    }
    let root = backups_dir(data_dir);
    fs::create_dir_all(&root)?;
    let id = vk_store::ids::new_id();
    let created_at = vk_store::clock::now_ms();
    let stamp = time::OffsetDateTime::from_unix_timestamp_nanos(created_at as i128 * 1_000_000)
        .map_err(|e| BackupError::Other(e.to_string()))?;
    let name = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{}",
        stamp.year(),
        u8::from(stamp.month()),
        stamp.day(),
        stamp.hour(),
        stamp.minute(),
        stamp.second(),
        &id[id.len() - 6..]
    );
    let partial = root.join(format!(".partial-{name}"));
    fs::create_dir(&partial)?;

    let result = (|| -> Result<Manifest, BackupError> {
        store.backup_to(&partial.join(DB_FILE), key)?;
        let report = vk_store::verify_file(&partial.join(DB_FILE), key)?;
        fs::copy(&recovery_src, partial.join(RECOVERY_FILE))?;
        let mut files = vec![entry(&partial, DB_FILE)?, entry(&partial, RECOVERY_FILE)?];
        let tls_src = data_dir.join("tls");
        if tls_src.is_dir() {
            fs::create_dir(partial.join("tls"))?;
            for f in fs::read_dir(&tls_src)? {
                let f = f?;
                if f.file_type()?.is_file() {
                    let rel = format!("tls/{}", f.file_name().to_string_lossy());
                    fs::copy(f.path(), partial.join(&rel))?;
                    files.push(entry(&partial, &rel)?);
                }
            }
        }
        // Photos and files from phones (already encrypted), finished ones only.
        let files_src = data_dir.join("files");
        if files_src.is_dir() {
            for ws in fs::read_dir(&files_src)? {
                let ws = ws?;
                if !ws.file_type()?.is_dir() {
                    continue;
                }
                let ws_name = ws.file_name().to_string_lossy().to_string();
                for f in fs::read_dir(ws.path())? {
                    let f = f?;
                    let name = f.file_name().to_string_lossy().to_string();
                    if !f.file_type()?.is_file() || name.contains('.') {
                        continue;
                    }
                    let rel = format!("files/{ws_name}/{name}");
                    fs::create_dir_all(partial.join("files").join(&ws_name))?;
                    fs::copy(f.path(), partial.join(&rel))?;
                    files.push(entry(&partial, &rel)?);
                }
            }
        }
        let manifest = Manifest {
            format: FORMAT,
            id: id.clone(),
            created_at,
            kind: kind.to_string(),
            server_id,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version: report.schema_version,
            audit_entries: report.audit_entries,
            files,
        };
        let bytes =
            serde_json::to_vec_pretty(&manifest).map_err(|e| BackupError::Other(e.to_string()))?;
        {
            use std::io::Write;
            let mut f = fs::File::create(partial.join(MANIFEST))?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        Ok(manifest)
    })();

    match result {
        Ok(m) => {
            fs::rename(&partial, root.join(&name))?;
            sync_dir(&root);
            prune(&root, KEEP)?;
            Ok(m)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&partial);
            Err(e)
        }
    }
}

fn read_manifest(folder: &Path) -> Result<Manifest, BackupError> {
    let bytes = fs::read(folder.join(MANIFEST)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BackupError::NotABackup
        } else {
            BackupError::Io(e)
        }
    })?;
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|_| BackupError::NotABackup)?;
    if m.format > FORMAT {
        return Err(BackupError::FormatTooNew(m.format));
    }
    Ok(m)
}

/// Good backups on this PC, newest first. Folders without a manifest are ignored.
pub fn list(data_dir: &Path) -> Result<Vec<BackupInfo>, BackupError> {
    let root = backups_dir(data_dir);
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&root) else {
        return Ok(out);
    };
    for e in rd {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || !e.file_type()?.is_dir() {
            continue;
        }
        if let Ok(m) = read_manifest(&e.path()) {
            out.push(BackupInfo {
                id: m.id,
                folder: name,
                created_at: m.created_at,
                kind: m.kind,
                size: m.files.iter().map(|f| f.size).sum(),
                schema_version: m.schema_version,
                status: "good",
            });
        }
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.created_at));
    Ok(out)
}

fn prune(root: &Path, keep: usize) -> Result<(), BackupError> {
    let data_dir = root.parent().unwrap_or(root);
    let all = list(data_dir)?;
    for old in all.iter().skip(keep.max(1)) {
        fs::remove_dir_all(root.join(&old.folder))?;
    }
    // Leftovers from a backup interrupted by a power cut.
    if let Ok(rd) = fs::read_dir(root) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with(".partial-") {
                let age = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok());
                if age.is_some_and(|a| a.as_secs() > 3600) {
                    let _ = fs::remove_dir_all(e.path());
                }
            }
        }
    }
    Ok(())
}

/// Time of the newest good backup, if any.
pub fn latest_at(data_dir: &Path) -> Option<i64> {
    list(data_dir).ok()?.first().map(|b| b.created_at)
}

/// Check every file of a backup folder against its manifest.
pub fn check_files(folder: &Path) -> Result<Manifest, BackupError> {
    let m = read_manifest(folder)?;
    for f in &m.files {
        if f.path.contains("..") || f.path.starts_with('/') || f.path.contains('\\') {
            return Err(BackupError::Checksum(f.path.clone()));
        }
        let (size, sha) = sha256_file(&folder.join(&f.path))
            .map_err(|_| BackupError::Checksum(f.path.clone()))?;
        if size != f.size || sha != f.sha256 {
            return Err(BackupError::Checksum(f.path.clone()));
        }
    }
    if !m.files.iter().any(|f| f.path == DB_FILE)
        || !m.files.iter().any(|f| f.path == RECOVERY_FILE)
    {
        return Err(BackupError::NotABackup);
    }
    Ok(m)
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreReport {
    pub backup_id: String,
    pub created_at: i64,
    pub schema_version: i64,
    pub audit_entries: u64,
    /// Where the database that was there before was moved, if there was one.
    pub previous_moved_to: Option<String>,
}

/// Restore a backup folder into `data_dir` (the server must be stopped).
pub fn restore(
    folder: &Path,
    data_dir: &Path,
    recovery_code: &str,
    allow_insecure_key: bool,
    key_out: Option<&Path>,
) -> Result<RestoreReport, BackupError> {
    if let Some(out) = key_out.filter(|o| o.exists()) {
        return Err(BackupError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} already exists; not replacing it", out.display()),
        )));
    }
    let m = check_files(folder)?;
    let key =
        KeyStore::open_recovery(&folder.join(RECOVERY_FILE), recovery_code).map_err(
            |e| match e {
                KeyError::WrongRecoveryCode => BackupError::WrongRecoveryCode,
                other => BackupError::Key(other),
            },
        )?;
    let report = vk_store::verify_file(&folder.join(DB_FILE), &key)?;

    // Move anything already there aside, never delete it.
    fs::create_dir_all(data_dir)?;
    let db_dir = data_dir.join("db");
    let mut moved = None;
    let existing: Vec<&str> = ["db", "keys", "tls", "files"]
        .into_iter()
        .filter(|d| data_dir.join(d).exists())
        .collect();
    if !existing.is_empty() {
        let aside = data_dir.join(format!("replaced-{}", vk_store::clock::now_ms()));
        fs::create_dir(&aside)?;
        for d in existing {
            fs::rename(data_dir.join(d), aside.join(d))?;
        }
        moved = Some(aside.display().to_string());
    }

    fs::create_dir_all(&db_dir)?;
    let tmp = db_dir.join("office.vkdb.restoring");
    fs::copy(folder.join(DB_FILE), &tmp)?;
    {
        // Opened for writing: Windows refuses to flush a read-only handle.
        let f = fs::OpenOptions::new().write(true).open(&tmp)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, crate::db_path(data_dir))?;

    let keys = KeyStore::new(data_dir, allow_insecure_key);
    match key_out {
        // Online server: the key lives in a systemd credential, written by the operator.
        Some(out) => crate::keys::write_key_file(out, &hex::encode(key.as_bytes()))?,
        None => keys.install(&key)?,
    }
    fs::create_dir_all(keys.recovery_file().parent().unwrap_or(data_dir))?;
    fs::copy(folder.join(RECOVERY_FILE), keys.recovery_file())?;
    if folder.join("tls").is_dir() {
        let tls = data_dir.join("tls");
        fs::create_dir_all(&tls)?;
        for f in m.files.iter().filter(|f| f.path.starts_with("tls/")) {
            fs::copy(folder.join(&f.path), data_dir.join(&f.path))?;
        }
    }
    for f in m.files.iter().filter(|f| f.path.starts_with("files/")) {
        let to = data_dir.join(&f.path);
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::copy(folder.join(&f.path), to)?;
    }
    sync_dir(data_dir);
    Ok(RestoreReport {
        backup_id: m.id,
        created_at: m.created_at,
        schema_version: report.schema_version,
        audit_entries: report.audit_entries,
        previous_moved_to: moved,
    })
}
