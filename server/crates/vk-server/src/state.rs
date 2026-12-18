use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use vk_store::{DbKey, Store};

use crate::bill_read::{BillReader, ClaudeReader};
use crate::error::{ApiError, ApiResult};
use crate::keys::{KeyStore, derive_subkey};

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

pub struct Inner {
    pub store: Store,
    pub keys: KeyStore,
    pub db_key: DbKey,
    pub totp_key: [u8; 32],
    pub data_dir: PathBuf,
    /// Single-use sign-in challenges: nonce -> expiry (ms).
    pub challenges: Mutex<HashMap<String, i64>>,
    /// TLS certificate fingerprint (SHA-256 hex) that devices pin when pairing.
    pub cert_fingerprint: Option<String>,
    /// Per business: wakes its Tally connector's waiting call (Sync now, settings changed).
    pub tally_wake: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    /// Running as the online server (behind the web proxy): setup needs the one-time setup code.
    pub online: std::sync::atomic::AtomicBool,
    /// Reads supplier bills (Claude through the official SDK; a stand-in in tests).
    pub bill_reader: RwLock<Arc<dyn BillReader>>,
}

impl AppState {
    pub fn new(
        store: Store,
        keys: KeyStore,
        db_key: DbKey,
        data_dir: PathBuf,
        cert_fingerprint: Option<String>,
    ) -> Self {
        let totp_key = derive_subkey(&db_key, "totp-secret");
        Self(Arc::new(Inner {
            store,
            keys,
            db_key,
            totp_key,
            data_dir,
            challenges: Mutex::new(HashMap::new()),
            cert_fingerprint,
            tally_wake: Mutex::new(HashMap::new()),
            online: std::sync::atomic::AtomicBool::new(false),
            bill_reader: RwLock::new(Arc::new(ClaudeReader)),
        }))
    }

    /// The bill reader in use.
    pub fn bill_reader(&self) -> Arc<dyn BillReader> {
        self.0.bill_reader.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Replace the bill reader (tests use a stand-in that never calls the network).
    pub fn set_bill_reader(&self, reader: Arc<dyn BillReader>) {
        *self.0.bill_reader.write().unwrap_or_else(|p| p.into_inner()) = reader;
    }

    /// Run blocking database work off the async runtime.
    pub async fn db<T, F>(&self, f: F) -> ApiResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Inner) -> ApiResult<T> + Send + 'static,
    {
        let me = self.0.clone();
        tokio::task::spawn_blocking(move || f(&me))
            .await
            .map_err(|e| ApiError::Internal(format!("worker failed: {e}")))?
    }
}
