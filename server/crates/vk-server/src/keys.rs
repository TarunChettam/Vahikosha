//! The database key and the Owner's recovery code.
//!
//! * The 256-bit database key is made once, at first start, from the OS random generator.
//! * On Windows it is stored protected by DPAPI under the service account, so the file is
//!   useless if copied to another PC or read by another account.
//! * At setup the key is also wrapped with the Owner's recovery code (Argon2id + AES-256-GCM).
//!   That wrapped copy travels with backups and is the only way to open the data on a new PC.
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
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(DB_KEY_FILE);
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

    pub fn open_recovery(path: &Path, code: &str) -> Result<DbKey, KeyError> {
        let wrapped: WrappedKey = serde_json::from_slice(&fs::read(path)?)
            .map_err(|e| KeyError::Format(e.to_string()))?;
        unwrap_with_code(&wrapped, code)
    }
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

#[cfg(windows)]
mod platform {
    use super::KeyError;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    const ENTROPY: &[u8] = b"vahikosha-db-key-v1";

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    /// DPAPI, current-user scope: only the account the server runs as can unprotect it.
    pub fn protect(data: &[u8], _allow_insecure: bool) -> Result<Vec<u8>, KeyError> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: all pointers are valid for the call; DPAPI allocates `out` with LocalAlloc.
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(KeyError::Protect(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        // SAFETY: DPAPI returned a buffer of cbData bytes, which we copy and then free.
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        unsafe { LocalFree(out.pbData as _) };
        Ok(v)
    }

    pub fn unprotect(data: &[u8], _allow_insecure: bool) -> Result<Vec<u8>, KeyError> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: as above.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(KeyError::Unprotect);
        }
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        unsafe { LocalFree(out.pbData as _) };
        Ok(v)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::KeyError;
    const MAGIC: &[u8] = b"VK-DEV-UNPROTECTED-KEY\n";

    pub fn protect(data: &[u8], allow_insecure: bool) -> Result<Vec<u8>, KeyError> {
        if !allow_insecure {
            return Err(KeyError::InsecureNotAllowed);
        }
        let mut v = MAGIC.to_vec();
        v.extend_from_slice(data);
        Ok(v)
    }

    pub fn unprotect(data: &[u8], allow_insecure: bool) -> Result<Vec<u8>, KeyError> {
        if !allow_insecure {
            return Err(KeyError::InsecureNotAllowed);
        }
        data.strip_prefix(MAGIC)
            .map(|d| d.to_vec())
            .ok_or(KeyError::Unprotect)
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
