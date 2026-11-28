//! Protect small secrets (keys) with the operating system before writing them to disk.
//!
//! * Windows: DPAPI, current-user scope. Only the same Windows account on the same PC can read it back,
//!   so a copied file is useless elsewhere.
//! * Other systems (developer machines, CI): no OS protection is available here, so the secret is stored
//!   with a clear marker, and only when the caller explicitly allows an insecure development setup.

#[derive(Debug, thiserror::Error)]
pub enum ProtectError {
    #[error("could not protect the secret: {0}")]
    Protect(String),
    #[error("the protected file is damaged or belongs to another PC or account")]
    Unprotect,
    #[error(
        "no OS key protection on this system; use a development setup to allow an unprotected key"
    )]
    InsecureNotAllowed,
}

/// `purpose` is mixed in as extra entropy, so a blob made for one purpose cannot be used for another.
pub fn protect(data: &[u8], purpose: &str, allow_insecure: bool) -> Result<Vec<u8>, ProtectError> {
    platform::protect(data, purpose.as_bytes(), allow_insecure)
}

pub fn unprotect(
    blob: &[u8],
    purpose: &str,
    allow_insecure: bool,
) -> Result<Vec<u8>, ProtectError> {
    platform::unprotect(blob, purpose.as_bytes(), allow_insecure)
}

#[cfg(windows)]
mod platform {
    use super::ProtectError;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: DPAPI returned a LocalAlloc'd buffer of cbData bytes; copy it, then free it.
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            v
        }
    }

    pub fn protect(
        data: &[u8],
        entropy: &[u8],
        _allow_insecure: bool,
    ) -> Result<Vec<u8>, ProtectError> {
        let (input, ent) = (blob(data), blob(entropy));
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: every pointer is valid for the duration of the call.
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &ent,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(ProtectError::Protect(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        Ok(take(out))
    }

    pub fn unprotect(
        data: &[u8],
        entropy: &[u8],
        _allow_insecure: bool,
    ) -> Result<Vec<u8>, ProtectError> {
        let (input, ent) = (blob(data), blob(entropy));
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: as above.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &ent,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(ProtectError::Unprotect);
        }
        Ok(take(out))
    }
}

#[cfg(not(windows))]
mod platform {
    use super::ProtectError;
    const MAGIC: &[u8] = b"VK-DEV-UNPROTECTED\n";

    pub fn protect(
        data: &[u8],
        entropy: &[u8],
        allow_insecure: bool,
    ) -> Result<Vec<u8>, ProtectError> {
        if !allow_insecure {
            return Err(ProtectError::InsecureNotAllowed);
        }
        let mut v = MAGIC.to_vec();
        v.extend_from_slice(&(entropy.len() as u32).to_be_bytes());
        v.extend_from_slice(entropy);
        v.extend_from_slice(data);
        Ok(v)
    }

    pub fn unprotect(
        blob: &[u8],
        entropy: &[u8],
        allow_insecure: bool,
    ) -> Result<Vec<u8>, ProtectError> {
        if !allow_insecure {
            return Err(ProtectError::InsecureNotAllowed);
        }
        let rest = blob.strip_prefix(MAGIC).ok_or(ProtectError::Unprotect)?;
        let (len, rest) = rest.split_at_checked(4).ok_or(ProtectError::Unprotect)?;
        let n = u32::from_be_bytes(len.try_into().map_err(|_| ProtectError::Unprotect)?) as usize;
        let (ent, data) = rest.split_at_checked(n).ok_or(ProtectError::Unprotect)?;
        if ent != entropy {
            return Err(ProtectError::Unprotect);
        }
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_purpose_binding() {
        let b = protect(b"key bytes", "db-key", true).unwrap();
        assert_eq!(unprotect(&b, "db-key", true).unwrap(), b"key bytes");
        assert!(unprotect(&b, "device-key", true).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn refuses_without_dev_flag() {
        assert!(matches!(
            protect(b"x", "p", false),
            Err(ProtectError::InsecureNotAllowed)
        ));
    }
}
