//! Sign-in: user ID + password + an approved device, plus a TOTP app code for Owners and
//! Administrators. Devices prove who they are by signing a fresh server challenge with
//! their private key (P-256), which never leaves the device.

use argon2::password_hash::{
    PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng,
};
use argon2::{Algorithm, Argon2, Params, Version};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use vk_store::clock::now_ms;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub const SESSION_HOURS: i64 = 12;
pub const CHALLENGE_MS: i64 = 120_000;
pub const MAX_FAILED_LOGINS: i64 = 5;
pub const LOCK_MS: i64 = 15 * 60_000;
pub const MIN_PASSWORD_LEN: usize = 10;

fn argon() -> Argon2<'static> {
    // OWASP-recommended Argon2id settings: 64 MiB memory, 3 passes.
    Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(64 * 1024, 3, 1, None).expect("valid params"),
    )
}

pub fn hash_password(pw: &str) -> ApiResult<String> {
    check_password_policy(pw)?;
    let salt = SaltString::generate(&mut OsRng);
    argon()
        .hash_password(pw.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| ApiError::Internal(e.to_string()))
}

pub fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| argon().verify_password(pw.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

pub fn check_password_policy(pw: &str) -> ApiResult<()> {
    if pw.chars().count() < MIN_PASSWORD_LEN {
        return Err(ApiError::BadRequest(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn random_token(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut b);
    B64URL.encode(b)
}

// ---------- device keys ----------

/// Parse a device public key: base64 of an SEC1 P-256 point (65-byte uncompressed or 33-byte compressed).
pub fn parse_public_key(b64: &str) -> ApiResult<(Vec<u8>, VerifyingKey)> {
    let raw = B64
        .decode(b64.trim())
        .map_err(|_| ApiError::BadRequest("public_key is not base64".into()))?;
    let vk = VerifyingKey::from_sec1_bytes(&raw)
        .map_err(|_| ApiError::BadRequest("public_key is not a P-256 key".into()))?;
    let canonical = vk.to_encoded_point(false).as_bytes().to_vec();
    Ok((canonical, vk))
}

pub fn fingerprint(public_key_sec1: &[u8]) -> String {
    sha256_hex(public_key_sec1)
}

/// Verify a device signature (ECDSA P-256 / SHA-256), accepting DER (Android Keystore) or raw 64-byte form.
pub fn verify_device_signature(
    public_key_sec1: &[u8],
    message: &[u8],
    signature_b64: &str,
) -> bool {
    let Ok(vk) = VerifyingKey::from_sec1_bytes(public_key_sec1) else {
        return false;
    };
    let Ok(sig_bytes) = B64.decode(signature_b64.trim()) else {
        return false;
    };
    let sig = Signature::from_der(&sig_bytes).or_else(|_| Signature::from_slice(&sig_bytes));
    match sig {
        Ok(s) => vk.verify(message, &s).is_ok(),
        Err(_) => false,
    }
}

// ---------- challenges ----------

pub fn new_challenge(state: &AppState) -> String {
    let nonce = random_token(24);
    let now = now_ms();
    let mut map = state.0.challenges.lock().unwrap_or_else(|p| p.into_inner());
    map.retain(|_, exp| *exp > now);
    map.insert(nonce.clone(), now + CHALLENGE_MS);
    nonce
}

/// Consume a challenge. Each nonce works once and only before it expires.
pub fn take_challenge(state: &AppState, nonce: &str) -> bool {
    let mut map = state.0.challenges.lock().unwrap_or_else(|p| p.into_inner());
    matches!(map.remove(nonce), Some(exp) if exp > now_ms())
}

pub fn login_message(nonce: &str) -> Vec<u8> {
    format!("vahikosha-login-v1:{nonce}").into_bytes()
}

pub fn pair_message(code: &str, public_key_b64: &str) -> Vec<u8> {
    format!(
        "vahikosha-pair-v1:{}:{}",
        code.trim().to_uppercase(),
        public_key_b64.trim()
    )
    .into_bytes()
}

// ---------- TOTP ----------

pub fn totp_for(secret: &[u8], login_id: &str) -> ApiResult<totp_rs::TOTP> {
    totp_rs::TOTP::new(
        totp_rs::Algorithm::SHA1,
        6,
        1,
        30,
        secret.to_vec(),
        Some("Vahikosha".into()),
        login_id.to_string(),
    )
    .map_err(|e| ApiError::Internal(e.to_string()))
}

// ---------- sessions ----------

/// Who is calling: an active session on an active device for an active user.
#[derive(Debug, Clone)]
pub struct AuthCtx {
    pub user_id: String,
    pub device_id: String,
    pub session_id: String,
    pub restricted: bool,
}

impl FromRequestParts<AppState> for AuthCtx {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(ApiError::Unauthorized)?
            .trim()
            .to_string();
        let ctx = state
            .db(move |s| s.store.read(|c| session_from_token(c, &token)))
            .await?;
        // From outside the office, a session works only on the device whose certificate
        // opened the connection: a copied token is useless on another phone.
        if let Some(peer) = parts.extensions.get::<crate::relay::RelayPeer>()
            && peer.device_id != ctx.device_id
        {
            return Err(ApiError::Unauthorized);
        }
        // Touch the session; failure to record last-used time must not block the request.
        let sid = ctx.session_id.clone();
        let _ = state
            .db(move |s| {
                s.store.write(|tx| {
                    tx.execute(
                        "UPDATE device_session SET last_used_at = ?1 WHERE id = ?2",
                        params![now_ms(), sid],
                    )?;
                    Ok::<_, ApiError>(())
                })
            })
            .await;
        Ok(ctx)
    }
}

/// Same as AuthCtx but refuses restricted sessions (app code not yet set up).
#[derive(Debug, Clone)]
pub struct FullAuth(pub AuthCtx);

impl FromRequestParts<AppState> for FullAuth {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let ctx = AuthCtx::from_request_parts(parts, state).await?;
        if ctx.restricted {
            return Err(ApiError::Denied(
                "app_code_setup_required",
                "set up your app code before continuing".into(),
            ));
        }
        Ok(FullAuth(ctx))
    }
}

fn session_from_token(c: &Connection, token: &str) -> ApiResult<AuthCtx> {
    let now = now_ms();
    let row = c
        .query_row(
            "SELECT s.id, s.user_id, s.device_id, s.restricted
             FROM device_session s
             JOIN app_user u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND s.revoked_at IS NULL AND s.expires_at > ?2 AND u.status = 'active'",
            params![sha256_hex(token.as_bytes()), now],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)),
        )
        .optional()?;
    let (session_id, user_id, device_id, restricted) = row.ok_or(ApiError::Unauthorized)?;
    // The device must still be attached (active) to at least one workspace for this user.
    let attached: i64 = c.query_row(
        "SELECT count(*) FROM device_attachment WHERE device_id = ?1 AND user_id = ?2 AND status = 'active'",
        params![device_id, user_id],
        |r| r.get(0),
    )?;
    if attached == 0 {
        return Err(ApiError::Unauthorized);
    }
    Ok(AuthCtx {
        user_id,
        device_id,
        session_id,
        restricted: restricted == 1,
    })
}

pub fn create_session(
    c: &Connection,
    user_id: &str,
    device_id: &str,
    restricted: bool,
) -> ApiResult<(String, i64)> {
    let token = random_token(32);
    let now = now_ms();
    let expires = now + SESSION_HOURS * 3_600_000;
    c.execute(
        "INSERT INTO device_session (id, device_id, user_id, token_hash, created_at, expires_at, last_used_at, restricted)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5, ?7)",
        params![vk_store::ids::new_id(), device_id, user_id, sha256_hex(token.as_bytes()), now, expires, restricted as i64],
    )?;
    Ok((token, expires))
}

pub fn revoke_device_sessions(
    c: &Connection,
    device_id: &str,
    user_id: Option<&str>,
) -> ApiResult<usize> {
    let now = now_ms();
    let n = match user_id {
        Some(u) => c.execute(
            "UPDATE device_session SET revoked_at = ?1 WHERE device_id = ?2 AND user_id = ?3 AND revoked_at IS NULL",
            params![now, device_id, u],
        )?,
        None => c.execute(
            "UPDATE device_session SET revoked_at = ?1 WHERE device_id = ?2 AND revoked_at IS NULL",
            params![now, device_id],
        )?,
    };
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{SigningKey, signature::Signer};

    #[test]
    fn password_hash_round_trip_and_policy() {
        assert!(hash_password("short").is_err());
        let h = hash_password("a long enough password").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("a long enough password", &h));
        assert!(!verify_password("a long enough passworD", &h));
    }

    #[test]
    fn device_signatures_der_and_raw() {
        let sk = SigningKey::random(&mut OsRng);
        let pk = sk
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec();
        let sig: Signature = sk.sign(b"hello");
        assert!(verify_device_signature(
            &pk,
            b"hello",
            &B64.encode(sig.to_der().as_bytes())
        ));
        assert!(verify_device_signature(
            &pk,
            b"hello",
            &B64.encode(sig.to_bytes())
        ));
        assert!(!verify_device_signature(
            &pk,
            b"hellO",
            &B64.encode(sig.to_bytes())
        ));
    }
}
