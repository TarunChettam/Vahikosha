//! The database key and the Owner's recovery code.
//!
//! * The 256-bit database key is made once, at first start, from the OS random generator.
//! * On Windows it is stored protected by DPAPI under the service account, so the file is
//!   useless if copied to another PC or read by another account.
//! * At setup the key is also wrapped with the Owner's recovery code (Argon2id + AES-256-GCM).
//!   That wrapped copy travels with backups and is the only way to open the data on a new PC.
//! * On the online server (Linux) the key comes from a systemd credential (`vk-db-key`, which
//!   systemd can keep encrypted on disk with the machine's TPM or host key), or from a file named
//!   by VK_DB_KEY_FILE that only the service account may read. It is never written next to the data.
//! * On other systems (developer machines, CI) the key is kept unprotected and the server
//!   refuses to start unless explicitly told it is a development install.

use std::fs;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vk_store::DbKey;

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("key file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("key file is damaged or belongs to another PC or account")]
    Unprotect,
    #[error("could not protect the key: {0}")]
    Protect(String),
    #[error("this is not a Windows PC; start with --dev to use an unprotected development key")]
    InsecureNotAllowed,
    #[error("the recovery code is wrong")]
    WrongRecoveryCode,
    #[error("{0}")]
    Format(String),
}

const DB_KEY_FILE: &str = "db.key";
const RECOVERY_FILE: &str = "db.key.recovery.json";
/// A key handed over by the Windows setup program when it moves an existing server into the
/// Windows service. Machine-protected; taken over (and deleted) at the service's first start.
pub const HANDOVER_FILE: &str = "db.key.handover";
const HANDOVER_PURPOSE: &str = "vahikosha-db-key-handover-v1";

pub struct KeyStore {
    dir: PathBuf,
    allow_insecure: bool,
}

impl KeyStore {
    pub fn new(data_dir: &Path, allow_insecure: bool) -> Self {
        Self {
            dir: data_dir.join("keys"),
            allow_insecure,
        }
    }

    pub fn recovery_file(&self) -> PathBuf {
        self.dir.join(RECOVERY_FILE)
    }

    pub fn has_recovery(&self) -> bool {
        self.recovery_file().exists()
    }

    /// Load the database key, creating it on first start.
    pub fn load_or_create(&self) -> Result<DbKey, KeyError> {
        if let Some(k) = external_key()? {
            return Ok(k);
        }
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(DB_KEY_FILE);
        let handover = self.dir.join(HANDOVER_FILE);
        if handover.exists() {
            let blob = fs::read(&handover)?;
            let raw =
                vk_protect::unprotect_for_machine(&blob, HANDOVER_PURPOSE, self.allow_insecure)
                    .map_err(|_| KeyError::Unprotect)?;
            let bytes: [u8; 32] = raw.try_into().map_err(|_| KeyError::Unprotect)?;
            let key = DbKey::from_bytes(bytes);
            // Re-protect under this account first; only then remove the handover copy.
            let blob = platform::protect(key.as_bytes(), self.allow_insecure)?;
            let tmp = self.dir.join("db.key.new");
            fs::write(&tmp, &blob)?;
            fs::rename(&tmp, &path)?;
            fs::remove_file(&handover)?;
            tracing::info!("database key taken over from the setup program");
            return Ok(key);
        }
        if path.exists() {
            let blob = fs::read(&path)?;
            let raw = platform::unprotect(&blob, self.allow_insecure)?;
            let bytes: [u8; 32] = raw.try_into().map_err(|_| KeyError::Unprotect)?;
            return Ok(DbKey::from_bytes(bytes));
        }
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let blob = platform::protect(&bytes, self.allow_insecure)?;
        write_new_file(&path, &blob)?;
        Ok(DbKey::from_bytes(bytes))
    }

    /// Put a key recovered with the recovery code back into OS protection (restore on a new PC).
    pub fn install(&self, key: &DbKey) -> Result<(), KeyError> {
        if external_key_path().is_some() {
            return Err(KeyError::Format(
                "this server takes its key from a systemd credential or VK_DB_KEY_FILE; restore with --out FILE and put that key there instead".into(),
            ));
        }
        fs::create_dir_all(&self.dir)?;
        let blob = platform::protect(key.as_bytes(), self.allow_insecure)?;
        fs::write(self.dir.join(DB_KEY_FILE), blob)?;
        Ok(())
    }

    /// Make a new recovery code, wrap the key with it and save the wrapped copy.
    /// The code is returned once, to be printed for the Owner; it is never stored.
    pub fn create_recovery(&self, key: &DbKey) -> Result<String, KeyError> {
        let code = new_recovery_code();
        let wrapped = wrap_with_code(key, &code)?;
        fs::create_dir_all(&self.dir)?;
        fs::write(
            self.recovery_file(),
            serde_json::to_vec_pretty(&wrapped).map_err(|e| KeyError::Format(e.to_string()))?,
        )?;
        Ok(code)
    }

    /// Read the key that already exists (never makes a new one): from `key_file` (64 hex
    /// characters, as written by make-key) when given, otherwise from this folder's protected
    /// db.key under the current account.
    pub fn load_existing(&self, key_file: Option<&Path>) -> Result<DbKey, KeyError> {
        if let Some(f) = key_file {
            let text = fs::read_to_string(f)?;
            let raw = hex::decode(text.trim()).map_err(|_| KeyError::Unprotect)?;
            let bytes: [u8; 32] = raw.try_into().map_err(|_| KeyError::Unprotect)?;
            return Ok(DbKey::from_bytes(bytes));
        }
        let path = self.dir.join(DB_KEY_FILE);
        if !path.exists() {
            return Err(KeyError::Format(format!(
                "no database key at {}; pass --key-file",
                path.display()
            )));
        }
        let raw = platform::unprotect(&fs::read(&path)?, self.allow_insecure)?;
        let bytes: [u8; 32] = raw.try_into().map_err(|_| KeyError::Unprotect)?;
        Ok(DbKey::from_bytes(bytes))
    }

    /// Write the handover copy of `key` into the data folder `to_data_dir`, for the Windows
    /// service to take over at its first start.
    pub fn write_handover(
        to_data_dir: &Path,
        key: &DbKey,
        allow_insecure: bool,
    ) -> Result<(), KeyError> {
        let to_dir = to_data_dir.join("keys");
        let to_dir = to_dir.as_path();
        fs::create_dir_all(to_dir)?;
        let blob =
            vk_protect::protect_for_machine(key.as_bytes(), HANDOVER_PURPOSE, allow_insecure)
                .map_err(|e| KeyError::Protect(e.to_string()))?;
        fs::write(to_dir.join(HANDOVER_FILE), blob)?;
        Ok(())
    }

    pub fn open_recovery(path: &Path, code: &str) -> Result<DbKey, KeyError> {
        let wrapped: WrappedKey = serde_json::from_slice(&fs::read(path)?)
            .map_err(|e| KeyError::Format(e.to_string()))?;
        unwrap_with_code(&wrapped, code)
    }
}

/// Where the online server's key comes from, if it is supplied from outside the data folder.
pub fn external_key_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
        let p = PathBuf::from(dir).join("vk-db-key");
        if p.exists() {
            return Some(p);
        }
    }
    std::env::var_os("VK_DB_KEY_FILE").map(PathBuf::from)
}

/// Read a key supplied from outside: 64 hex characters. A plain key file must not be readable
/// by other accounts.
fn external_key() -> Result<Option<DbKey>, KeyError> {
    let Some(path) = external_key_path() else {
        return Ok(None);
    };
    #[cfg(unix)]
    if std::env::var_os("CREDENTIALS_DIRECTORY").is_none() {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(KeyError::Format(format!(
                "{} can be read by other accounts; run: chmod 600 {}",
                path.display(),
                path.display()
            )));
        }
    }
    let text = fs::read_to_string(&path)?;
    let raw = hex::decode(text.trim()).map_err(|_| KeyError::Unprotect)?;
    let bytes: [u8; 32] = raw.try_into().map_err(|_| KeyError::Unprotect)?;
    Ok(Some(DbKey::from_bytes(bytes)))
}

/// Write a key file that only this account can read (created that way, never loosened later).
/// Refuses to replace a file that is already there.
pub fn write_key_file(path: &Path, key_hex: &str) -> std::io::Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    std::io::Write::write_all(&mut f, key_hex.as_bytes())?;
    f.sync_all()
}

/// A new database key as 64 hex characters, for `vahikosha-server make-key`.
pub fn new_key_hex() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// A sub-key for a specific purpose (for example encrypting TOTP secrets), derived from the database key.
pub fn derive_subkey(key: &DbKey, purpose: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"vahikosha-subkey-v1\0");
    h.update(purpose.as_bytes());
    h.update([0]);
    h.update(key.as_bytes());
    h.finalize().into()
}

pub fn seal(subkey: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let cipher = Aes256Gcm::new_from_slice(subkey).expect("32-byte key");
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut out = nonce.to_vec();
    out.extend(cipher.encrypt(&Nonce::from(nonce), plain).expect("encrypt"));
    out
}

pub fn open(subkey: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 12 {
        return None;
    }
    let cipher = Aes256Gcm::new_from_slice(subkey).ok()?;
    let nonce: [u8; 12] = sealed[..12].try_into().ok()?;
    cipher.decrypt(&Nonce::from(nonce), &sealed[12..]).ok()
}

fn write_new_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

// ---------- recovery code ----------

/// Crockford base32 without look-alike letters: 30 characters, about 150 bits, in 6 groups of 5.
const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn new_recovery_code() -> String {
    let mut raw = [0u8; 30];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let chars: Vec<char> = raw
        .iter()
        .map(|b| ALPHABET[(*b as usize) % 32] as char)
        .collect();
    chars
        .chunks(5)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

fn normalise_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

#[derive(Serialize, Deserialize)]
struct WrappedKey {
    format: String,
    kdf: String,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    salt: String,
    nonce: String,
    ciphertext: String,
}

fn kek_from_code(code: &str, salt: &[u8], m: u32, t: u32, p: u32) -> Result<[u8; 32], KeyError> {
    let params = Params::new(m, t, p, Some(32)).map_err(|e| KeyError::Format(e.to_string()))?;
    let mut out = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(normalise_code(code).as_bytes(), salt, &mut out)
        .map_err(|e| KeyError::Format(e.to_string()))?;
    Ok(out)
}

fn wrap_with_code(key: &DbKey, code: &str) -> Result<WrappedKey, KeyError> {
    let (m, t, p) = (64 * 1024, 3, 1);
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let kek = kek_from_code(code, &salt, m, t, p)?;
    let ct = Aes256Gcm::new_from_slice(&kek)
        .expect("32-byte key")
        .encrypt(&Nonce::from(nonce), key.as_bytes().as_slice())
        .map_err(|_| KeyError::Protect("encrypt failed".into()))?;
    Ok(WrappedKey {
        format: "vahikosha-recovery-v1".into(),
        kdf: "argon2id".into(),
        m_cost: m,
        t_cost: t,
        p_cost: p,
        salt: B64.encode(salt),
        nonce: B64.encode(nonce),
        ciphertext: B64.encode(ct),
    })
}

fn unwrap_with_code(w: &WrappedKey, code: &str) -> Result<DbKey, KeyError> {
    if w.format != "vahikosha-recovery-v1" || w.kdf != "argon2id" {
        return Err(KeyError::Format("unknown recovery file format".into()));
    }
    let dec = |s: &str| B64.decode(s).map_err(|e| KeyError::Format(e.to_string()));
    let kek = kek_from_code(code, &dec(&w.salt)?, w.m_cost, w.t_cost, w.p_cost)?;
    let plain = Aes256Gcm::new_from_slice(&kek)
        .expect("32-byte key")
        .decrypt(
            &Nonce::from(
                <[u8; 12]>::try_from(dec(&w.nonce)?.as_slice())
                    .map_err(|_| KeyError::Format("bad nonce".into()))?,
            ),
            dec(&w.ciphertext)?.as_slice(),
        )
        .map_err(|_| KeyError::WrongRecoveryCode)?;
    let bytes: [u8; 32] = plain.try_into().map_err(|_| KeyError::WrongRecoveryCode)?;
    Ok(DbKey::from_bytes(bytes))
}

// ---------- OS protection ----------

mod platform {
    use super::KeyError;
    use vk_protect::ProtectError;

    /// Same DPAPI entropy as before the shared crate existed, so keys already on disk still open.
    const PURPOSE: &str = "vahikosha-db-key-v1";

    fn map(e: ProtectError) -> KeyError {
        match e {
            ProtectError::Protect(m) => KeyError::Protect(m),
            ProtectError::Unprotect => KeyError::Unprotect,
            ProtectError::InsecureNotAllowed => KeyError::InsecureNotAllowed,
        }
    }

    pub fn protect(data: &[u8], allow_insecure: bool) -> Result<Vec<u8>, KeyError> {
        vk_protect::protect(data, PURPOSE, allow_insecure).map_err(map)
    }

    pub fn unprotect(data: &[u8], allow_insecure: bool) -> Result<Vec<u8>, KeyError> {
        vk_protect::unprotect(data, PURPOSE, allow_insecure).map_err(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_persists_and_recovery_code_unwraps_it() {
        let dir = tempfile::tempdir().unwrap();
        let ks = KeyStore::new(dir.path(), true);
        let k1 = ks.load_or_create().unwrap();
        let k2 = ks.load_or_create().unwrap();
        assert_eq!(k1.as_bytes(), k2.as_bytes());

        let code = ks.create_recovery(&k1).unwrap();
        assert_eq!(code.len(), 35); // 30 characters + 5 dashes
        let back =
            KeyStore::open_recovery(&ks.recovery_file(), &code.to_lowercase().replace('-', " "))
                .unwrap();
        assert_eq!(back.as_bytes(), k1.as_bytes());
        assert!(matches!(
            KeyStore::open_recovery(&ks.recovery_file(), "00000-00000-00000-00000-00000-00000"),
            Err(KeyError::WrongRecoveryCode)
        ));
    }

    #[test]
    fn handover_is_taken_over_once() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let k1 = KeyStore::new(old.path(), true).load_or_create().unwrap();
        let k = KeyStore::new(old.path(), true).load_existing(None).unwrap();
        assert_eq!(k.as_bytes(), k1.as_bytes());
        KeyStore::write_handover(new.path(), &k, true).unwrap();
        let ks = KeyStore::new(new.path(), true);
        assert_eq!(ks.load_or_create().unwrap().as_bytes(), k1.as_bytes());
        assert!(!new.path().join("keys").join(HANDOVER_FILE).exists());
        assert_eq!(ks.load_or_create().unwrap().as_bytes(), k1.as_bytes());
        let empty = tempfile::tempdir().unwrap();
        assert!(
            KeyStore::new(empty.path(), true)
                .load_existing(None)
                .is_err()
        );
    }

    #[test]
    fn sealed_values_round_trip_and_detect_tampering() {
        let sub = [9u8; 32];
        let mut s = seal(&sub, b"secret");
        assert_eq!(open(&sub, &s).unwrap(), b"secret");
        let last = s.len() - 1;
        s[last] ^= 1;
        assert!(open(&sub, &s).is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_refuses_without_dev_flag() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            KeyStore::new(dir.path(), false).load_or_create(),
            Err(KeyError::InsecureNotAllowed)
        ));
    }
}
