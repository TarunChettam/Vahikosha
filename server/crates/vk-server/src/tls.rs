//! The server's TLS certificate. Made once at first start (ECDSA P-256, self-signed) and kept in
//! the data folder, with its private key protected the same way as the database key.
//! Devices do not trust it through a certificate authority: they pin its SHA-256 fingerprint,
//! which they receive in the pairing QR code from a screen the Owner is looking at.

use std::fs;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use sha2::{Digest, Sha256};

use crate::keys::{KeyError, derive_subkey, open, seal};

pub struct ServerCert {
    pub cert_pem: String,
    pub key_pem: String,
    pub fingerprint: String,
}

pub fn load_or_create(
    data_dir: &Path,
    db_key: &vk_store::DbKey,
    hostnames: &[String],
) -> Result<ServerCert, KeyError> {
    let dir = data_dir.join("tls");
    fs::create_dir_all(&dir)?;
    let cert_path = dir.join("server.crt.pem");
    let key_path = dir.join("server.key.sealed");
    let sub = derive_subkey(db_key, "tls-private-key");

    let (cert_pem, key_pem) = if cert_path.exists() && key_path.exists() {
        let cert_pem = fs::read_to_string(&cert_path)?;
        let sealed = fs::read(&key_path)?;
        let key = open(&sub, &sealed).ok_or(KeyError::Unprotect)?;
        (
            cert_pem,
            String::from_utf8(key).map_err(|_| KeyError::Unprotect)?,
        )
    } else {
        let mut names = vec!["localhost".to_string(), "vahikosha.local".to_string()];
        names.extend(hostnames.iter().cloned());
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .map_err(|e| KeyError::Format(e.to_string()))?;
        let mut params =
            rcgen::CertificateParams::new(names).map_err(|e| KeyError::Format(e.to_string()))?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "Vahikosha Server");
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2050, 1, 1);
        let cert = params
            .self_signed(&key)
            .map_err(|e| KeyError::Format(e.to_string()))?;
        let (cert_pem, key_pem) = (cert.pem(), key.serialize_pem());
        fs::write(&cert_path, &cert_pem)?;
        fs::write(&key_path, seal(&sub, key_pem.as_bytes()))?;
        (cert_pem, key_pem)
    };
    let fingerprint = fingerprint_of_pem(&cert_pem)?;
    Ok(ServerCert {
        cert_pem,
        key_pem,
        fingerprint,
    })
}

/// SHA-256 over the DER certificate, hex. This is what devices pin.
pub fn fingerprint_of_pem(pem: &str) -> Result<String, KeyError> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = B64
        .decode(body)
        .map_err(|e| KeyError::Format(e.to_string()))?;
    Ok(hex::encode(Sha256::digest(der)))
}

/// TLS settings for the LAN port. The crypto provider is chosen explicitly (ring), so the
/// build never depends on which provider some other crate happened to switch on.
pub fn server_config(cert: &ServerCert) -> Result<std::sync::Arc<rustls::ServerConfig>, KeyError> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let bad = |e: &dyn std::fmt::Display| KeyError::Format(e.to_string());
    let certs = CertificateDer::pem_slice_iter(cert.cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| bad(&e))?;
    let key = PrivateKeyDer::from_pem_slice(cert.key_pem.as_bytes()).map_err(|e| bad(&e))?;
    let mut cfg = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
    .map_err(|e| bad(&e))?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| bad(&e))?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(std::sync::Arc::new(cfg))
}
