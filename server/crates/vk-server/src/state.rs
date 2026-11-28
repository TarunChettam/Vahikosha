use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use vk_store::{DbKey, Store};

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
    /// Businesses whose Tally sync is running now (one at a time each).
    pub tally_running: Mutex<HashSet<String>>,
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
            tally_running: Mutex::new(HashSet::new()),
        }))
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
