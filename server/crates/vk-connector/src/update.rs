//! Automatic updates. The server offers a newer version; the connector accepts it only if the
//! offer is signed with the Vahikosha release key built into this program and the downloaded
//! file matches the signed SHA-256. Then it swaps its own program file and exits, and Windows
//! starts the new version (the service is set to restart).

use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use vk_tally::wire::UpdateOffer;

use crate::agent::{Shared, VERSION};
use crate::server::Server;

pub fn message(version: &str, sha256: &str) -> String {
    format!(
        "vahikosha-connector-update-v1:{version}:{}",
        sha256.to_ascii_lowercase()
    )
}

/// "1.10.2" > "1.9.0", comparing number by number.
pub fn newer(candidate: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> { s.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parse(candidate) > parse(current)
}

pub fn verify(key: &[u8; 32], offer: &UpdateOffer) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(key) else {
        return false;
    };
    let Ok(sig) = base64::engine::general_purpose::STANDARD.decode(&offer.signature) else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(&sig) else {
        return false;
    };
    vk.verify(message(&offer.version, &offer.sha256).as_bytes(), &sig)
        .is_ok()
}

pub async fn consider(shared: &Shared, server: &Server, offer: UpdateOffer) {
    if !newer(&offer.version, VERSION) || *shared.restart.borrow() {
        return;
    }
    let Some(key) = shared.release_key else {
        tracing::info!(version = %offer.version, "an update is available, but updates are off in this build");
        return;
    };
    if !verify(&key, &offer) {
        tracing::warn!(version = %offer.version, "update offer has a bad signature; ignored");
        return;
    }
    let bytes = match server.download(&offer.url).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "could not download the update");
            return;
        }
    };
    if hex::encode(Sha256::digest(&bytes)) != offer.sha256.to_ascii_lowercase() {
        tracing::warn!("downloaded update does not match its signed checksum; ignored");
        return;
    }
    match install(&bytes) {
        Ok(()) => {
            tracing::info!(version = %offer.version, "update installed; restarting");
            shared
                .status
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .update = Some(format!("Updated to {}; restarting", offer.version));
            shared.restart.send_replace(true);
        }
        Err(e) => tracing::warn!(error = %e, "could not install the update"),
    }
}

/// Put the new program in place of the running one. Windows lets a running program be renamed
/// but not overwritten, so: write new, rename current to .old, rename new to current.
fn install(bytes: &[u8]) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    let old = exe.with_extension("old");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&new)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old)?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn versions_compare_number_by_number() {
        assert!(newer("1.10.0", "1.9.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn only_signed_offers_pass() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let key = sk.verifying_key().to_bytes();
        let sha = "ab".repeat(32);
        let sig = sk.sign(message("0.2.0", &sha).as_bytes());
        let mut offer = UpdateOffer {
            version: "0.2.0".into(),
            url: "https://example.in/c.exe".into(),
            sha256: sha,
            signature: base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()),
        };
        assert!(verify(&key, &offer));
        offer.version = "0.3.0".into();
        assert!(!verify(&key, &offer));
    }
}
