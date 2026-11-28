//! This PC's device identity: a P-256 key pair made here and never sent anywhere.
//! The server keeps only the public key; every sign-in is proved with a fresh signature.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use sha2::{Digest, Sha256};

use crate::ClientError;

const KEY_FILE: &str = "device.key";
const PURPOSE: &str = "vahikosha-device-key-v1";

pub struct DeviceIdentity {
    key: SigningKey,
    path: PathBuf,
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("public_key", &self.public_key_b64())
            .finish_non_exhaustive()
    }
}

impl DeviceIdentity {
    /// Load the key from `dir`, or make one the first time. `allow_insecure` permits an
    /// unprotected key on systems without DPAPI (developer machines and tests only).
    pub fn load_or_create(dir: &Path, allow_insecure: bool) -> Result<Self, ClientError> {
        fs::create_dir_all(dir)?;
        let path = dir.join(KEY_FILE);
        if path.exists() {
            let blob = fs::read(&path)?;
            let raw = vk_protect::unprotect(&blob, PURPOSE, allow_insecure)?;
            let key = SigningKey::from_slice(&raw)
                .map_err(|_| ClientError::Identity("the device key file is damaged".into()))?;
            return Ok(Self { key, path });
        }
        let key = SigningKey::random(&mut rand::rngs::OsRng);
        let blob = vk_protect::protect(&key.to_bytes(), PURPOSE, allow_insecure)?;
        // create_new: never overwrite a key that appeared meanwhile.
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        f.write_all(&blob)?;
        f.sync_all()?;
        Ok(Self { key, path })
    }

    /// Base64 of the uncompressed SEC1 public key, as the server expects.
    pub fn public_key_b64(&self) -> String {
        B64.encode(self.key.verifying_key().to_encoded_point(false).as_bytes())
    }

    /// Short code people can read aloud to tell devices apart in the approval list.
    pub fn short_id(&self) -> String {
        let h = Sha256::digest(self.key.verifying_key().to_encoded_point(false).as_bytes());
        let s = hex::encode_upper(&h[..4]);
        format!("{}-{}", &s[..4], &s[4..])
    }

    /// Base64 DER ECDSA-SHA256 signature.
    pub fn sign(&self, message: &str) -> String {
        let sig: Signature = self.key.sign(message.as_bytes());
        B64.encode(sig.to_der().as_bytes())
    }

    pub fn key_path(&self) -> &Path {
        &self.path
    }
}
