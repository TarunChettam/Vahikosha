//! Vahikosha Server: runs online, owns the database, serves the API and the web app.

pub mod api;
pub mod auth;
pub mod backup;
pub mod bill_read;
pub mod error;
pub mod keys;
pub mod net;
pub mod pdf;
pub mod perms;
pub mod state;
pub mod tally;
pub mod tls;
pub mod web;
pub mod ws;

use std::path::{Path, PathBuf};

use vk_store::{Store, StoreOptions};

use crate::keys::KeyStore;
use crate::state::AppState;

pub struct Config {
    pub data_dir: PathBuf,
    /// Allow an unprotected key file (developer machines and CI only; never on Windows installs).
    pub dev: bool,
}

pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        base.join("Vahikosha").join("Server")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("./vk-data")
    }
}

/// Open everything the server needs: key, database (migrated), TLS certificate.
pub fn open_state(cfg: &Config) -> anyhow_like::Result<(AppState, tls::ServerCert)> {
    std::fs::create_dir_all(&cfg.data_dir)?;
    let keys = KeyStore::new(&cfg.data_dir, cfg.dev);
    let db_key = keys.load_or_create()?;
    let db = db_path(&cfg.data_dir);
    std::fs::create_dir_all(db.parent().expect("db folder"))?;
    let store = Store::open(db, &db_key, StoreOptions::default())?;
    // Phase 5d: photos from before the server took metadata out are cleaned once.
    // Failures are logged and retried at the next start; they never stop the server starting.
    let cleaned = api::attachments::clean_legacy_images(&store);
    if cleaned > 0 {
        tracing::info!(cleaned, "took photo details out of older money entry photos");
    }
    let interrupted = api::purchases::recover_interrupted_reads(&store);
    if interrupted > 0 {
        tracing::info!(interrupted, "marked bill readings cut off by the restart as failed");
    }
    let cert = tls::load_or_create(&cfg.data_dir, &db_key, &local_hostnames())?;
    let state = AppState::new(
        store,
        keys,
        db_key,
        cfg.data_dir.clone(),
        Some(cert.fingerprint.clone()),
    );
    Ok((state, cert))
}

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("db").join("office.vkdb")
}

fn local_hostnames() -> Vec<String> {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .map(|h| vec![h.to_lowercase()])
        .unwrap_or_default()
}

/// A tiny boxed-error result so start-up can use `?` across error types.
pub mod anyhow_like {
    pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
}
