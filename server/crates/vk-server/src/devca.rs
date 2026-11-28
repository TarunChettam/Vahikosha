//! The office's own certificate authority for devices.
//!
//! A phone that comes in through the relay (from outside the office) must show a device
//! certificate in its TLS handshake. The office issues it for the phone's own device key (the
//! key made in the phone's secure hardware at pairing), so the certificate proves nothing new
//! about the key; what it adds is that the connection is refused before any request is read
//! unless the office approved this exact device and has not revoked it.
//!
//! The CA key lives in the data folder, sealed with the database key, next to the server
//! certificate (and is included in backups with it).

use std::fs;
use std::path::Path;
use std::sync::Arc;

use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::error::{ApiError, ApiResult};
use crate::keys::{KeyError, derive_subkey, open, seal};

/// Device certificates last about a year; phones renew when less than 60 days are left.
pub const CERT_DAYS: i64 = 400;
pub const RENEW_BEFORE_MS: i64 = 60 * 86_400_000;

pub struct DeviceCa {
    issuer: rcgen::Certificate,
    key: rcgen::KeyPair,
    pub cert_pem: String,
    pub cert_der: Vec<u8>,
}

fn ca_params() -> rcgen::CertificateParams {
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).expect("no names");
    p.distinguished_name
        .push(rcgen::DnType::CommonName, "Vahikosha Office Device CA");
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    p.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    p.not_before = rcgen::date_time_ymd(2024, 1, 1);
    p.not_after = rcgen::date_time_ymd(2050, 1, 1);
    p
}

fn pem_to_der(pem: &str) -> Result<Vec<u8>, KeyError> {
    use base64::Engine;
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|e| KeyError::Format(e.to_string()))
}

impl DeviceCa {
    pub fn load_or_create(data_dir: &Path, db_key: &vk_store::DbKey) -> Result<Self, KeyError> {
        let fmt = |e: rcgen::Error| KeyError::Format(e.to_string());
        let dir = data_dir.join("tls");
        fs::create_dir_all(&dir)?;
        let cert_path = dir.join("device-ca.crt.pem");
        let key_path = dir.join("device-ca.key.sealed");
        let sub = derive_subkey(db_key, "device-ca-private-key");
        let (key, cert_pem) = if cert_path.exists() && key_path.exists() {
            let sealed = fs::read(&key_path)?;
            let pem = String::from_utf8(open(&sub, &sealed).ok_or(KeyError::Unprotect)?)
                .map_err(|_| KeyError::Unprotect)?;
            (
                rcgen::KeyPair::from_pem(&pem).map_err(fmt)?,
                fs::read_to_string(&cert_path)?,
            )
        } else {
            let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(fmt)?;
            let cert = ca_params().self_signed(&key).map_err(fmt)?;
            fs::write(&key_path, seal(&sub, key.serialize_pem().as_bytes()))?;
            fs::write(&cert_path, cert.pem())?;
            (key, cert.pem())
        };
        // rcgen signs with an issuer object built from the same name and key; the stored
        // certificate (what devices and the office trust) stays the one made at first start.
        let issuer = ca_params().self_signed(&key).map_err(fmt)?;
        let cert_der = pem_to_der(&cert_pem)?;
        Ok(Self {
            issuer,
            key,
            cert_pem,
            cert_der,
        })
    }

    /// Issue a certificate for a device's P-256 key (uncompressed SEC1 point).
    pub fn issue(&self, device_id: &str, public_key_sec1: &[u8], now_ms: i64) -> ApiResult<Issued> {
        struct DeviceKey<'a>(&'a [u8]);
        impl rcgen::PublicKeyData for DeviceKey<'_> {
            fn der_bytes(&self) -> &[u8] {
                self.0
            }
            fn algorithm(&self) -> &rcgen::SignatureAlgorithm {
                &rcgen::PKCS_ECDSA_P256_SHA256
            }
        }
        let bad = |e: rcgen::Error| ApiError::Internal(format!("device certificate: {e}"));
        let mut serial = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut serial);
        serial[0] &= 0x7f; // positive
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).map_err(bad)?;
        p.distinguished_name.push(
            rcgen::DnType::CommonName,
            format!("Vahikosha device {device_id}"),
        );
        p.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));
        p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
        p.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        p.use_authority_key_identifier_extension = true;
        let expires_at = now_ms + CERT_DAYS * 86_400_000;
        let ts = |ms: i64| {
            time::OffsetDateTime::from_unix_timestamp(ms / 1000)
                .map_err(|e| ApiError::Internal(e.to_string()))
        };
        p.not_before = ts(now_ms - 3_600_000)?; // phones' clocks drift
        p.not_after = ts(expires_at)?;
        let cert = p
            .signed_by(&DeviceKey(public_key_sec1), &self.issuer, &self.key)
            .map_err(bad)?;
        let der = cert.der().to_vec();
        Ok(Issued {
            serial: hex::encode(serial),
            sha256: hex::encode(Sha256::digest(&der)),
            pem: cert.pem(),
            der,
            expires_at,
        })
    }

    /// TLS settings for connections that arrive through the relay: the office's own certificate,
    /// and a device certificate from this CA is required from the phone.
    pub fn relay_tls(
        &self,
        cert: &crate::tls::ServerCert,
    ) -> Result<Arc<rustls::ServerConfig>, KeyError> {
        use rustls::pki_types::pem::PemObject;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};
        let bad = |e: &dyn std::fmt::Display| KeyError::Format(e.to_string());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from(self.cert_der.clone()))
            .map_err(|e| bad(&e))?;
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        )
        .build()
        .map_err(|e| bad(&e))?;
        let certs = CertificateDer::pem_slice_iter(cert.cert_pem.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| bad(&e))?;
        let key = PrivateKeyDer::from_pem_slice(cert.key_pem.as_bytes()).map_err(|e| bad(&e))?;
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .map_err(|e| bad(&e))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .map_err(|e| bad(&e))?;
        cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Arc::new(cfg))
    }
}

pub struct Issued {
    pub serial: String,
    pub sha256: String,
    pub pem: String,
    pub der: Vec<u8>,
    pub expires_at: i64,
}

/// Revoke every certificate of a device.
pub fn revoke_all(c: &Connection, device_id: &str, reason: &str) -> ApiResult<usize> {
    Ok(c.execute(
        "UPDATE device_cert SET revoked_at = ?1, revoke_reason = ?2 WHERE device_id = ?3 AND revoked_at IS NULL",
        params![vk_store::clock::now_ms(), reason, device_id],
    )?)
}

/// The device a relayed connection belongs to, if its certificate is still good: issued here,
/// not revoked, not expired, and the device is approved in at least one business.
pub fn device_for_cert(c: &Connection, cert_der: &[u8]) -> ApiResult<Option<String>> {
    let sha = hex::encode(Sha256::digest(cert_der));
    Ok(c.query_row(
        "SELECT dc.device_id FROM device_cert dc JOIN device d ON d.id = dc.device_id
         WHERE dc.cert_sha256 = ?1 AND dc.revoked_at IS NULL AND dc.expires_at > ?2
           AND d.security_status <> 'compromised'
           AND EXISTS (SELECT 1 FROM device_attachment a WHERE a.device_id = dc.device_id AND a.status = 'active')",
        params![sha, vk_store::clock::now_ms()],
        |r| r.get(0),
    )
    .optional()?)
}
