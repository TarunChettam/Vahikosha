//! Reaching the office from outside through the relay, end to end over real sockets:
//! a phone with its device certificate gets in and syncs; without a certificate, with a token
//! from another device, after being revoked, or asking for pairing, it is refused; the relay
//! never holds a key that could read the traffic.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use p256::pkcs8::EncodePrivateKey;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use vk_relay::{Limits, Relay, RelayConfig, make_certs, office_port_tls};

/// The phone trusts exactly the office certificate it paired with (like the Android app).
#[derive(Debug)]
struct Pin(Vec<u8>, Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if Sha256::digest(end.as_ref()).as_slice() == self.0.as_slice() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "certificate does not match the pin".into(),
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.1.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.1.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

struct Phone {
    port: u16,
    host: String,
    pin: Vec<u8>,
    identity: Option<(String, Vec<u8>)>, // certificate PEM, PKCS#8 key DER
}

impl Phone {
    async fn request(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Result<(u16, Value), String> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let b = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin(self.pin.clone(), provider)));
        let cfg = match &self.identity {
            Some((pem, key)) => b
                .with_client_auth_cert(
                    CertificateDer::pem_slice_iter(pem.as_bytes())
                        .collect::<Result<Vec<_>, _>>()
                        .unwrap(),
                    PrivateKeyDer::try_from(key.clone()).unwrap(),
                )
                .unwrap(),
            None => b.with_no_client_auth(),
        };
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .map_err(|e| e.to_string())?;
        let name = ServerName::try_from(self.host.clone()).unwrap();
        let mut tls = tokio::time::timeout(
            Duration::from_secs(10),
            tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect(name, tcp),
        )
        .await
        .map_err(|_| "handshake timed out".to_string())?
        .map_err(|e| format!("handshake: {e}"))?;
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!(
            "{method} /api/v1{path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            self.host
        );
        if let Some(t) = token {
            req += &format!("Authorization: Bearer {t}\r\n");
        }
        if !body.is_empty() || method != "GET" {
            req += &format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            );
        }
        req += "\r\n";
        req += &body;
        tls.write_all(req.as_bytes())
            .await
            .map_err(|e| format!("write: {e}"))?;
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), tls.read_to_end(&mut out))
            .await
            .map_err(|_| "read timed out".to_string())?
            .map_err(|e| format!("read: {e}"))?;
        let text = String::from_utf8_lossy(&out).to_string();
        let status: u16 = text
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or(format!("no answer: {text:?}"))?;
        let json = text
            .split("\r\n\r\n")
            .nth(1)
            .and_then(|b| serde_json::from_str(b).ok())
            .unwrap_or(Value::Null);
        Ok((status, json))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phones_reach_the_office_through_the_relay_only_with_a_good_device_certificate() {
    let h = Harness::new();
    let mut dev = Device::new();
    let s = h.setup(&mut dev).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&dev).await;
    let (ravi_phone, ravi) = h
        .phone_user(&owner, &ws, "ravi", "Ravi Sales", "salesperson")
        .await;
    let (_, sita) = h
        .phone_user(&owner, &ws, "sita", "Sita Sales", "salesperson")
        .await;

    // The relay, on its own ports, with its own private certificate authority.
    let rc = make_certs("relay.test").unwrap();
    let relay = Relay::new(RelayConfig {
        phone_domain: "r.test".into(),
        office_tls: office_port_tls(&rc.cert_pem, &rc.key_pem).unwrap(),
        limits: Limits::default(),
    });
    let pl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ol = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (phone_port, office_port) = (
        pl.local_addr().unwrap().port(),
        ol.local_addr().unwrap().port(),
    );
    {
        let r = relay.clone();
        tokio::spawn(async move { r.serve_phones(pl).await });
        let r = relay.clone();
        tokio::spawn(async move { r.serve_offices(ol).await });
    }

    // Before setup, outside access is off and phones get no outside address.
    vk_server::relay::spawn(
        h.state.clone(),
        h.cert.clone(),
        vk_server::api::router(h.state.clone()),
    );
    let (_, r) = h.get(&format!("/w/{ws}/relay"), &owner).await;
    assert_eq!(r["status"]["state"], "off", "{r}");
    let (_, c) = h
        .post("/devices/me/certificate", Some(&ravi), json!({}))
        .await;
    assert!(c["outside"].is_null());
    assert_eq!(c["issued_now"], true);

    // A salesperson cannot switch it on; the Owner can. A wrong authority is refused.
    let settings = json!({
        "enabled": true, "office_address": format!("127.0.0.1:{office_port}"), "server_name": "relay.test",
        "phone_host": "r.test", "phone_port": phone_port, "ca_pem": rc.ca_pem,
    });
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/relay"),
            Some(&ravi),
            Some(settings.clone()),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let mut bad = settings.clone();
    bad["ca_pem"] = json!("not a certificate");
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/relay"),
            Some(&owner),
            Some(bad),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, v) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/relay"),
            Some(&owner),
            Some(settings.clone()),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    let route = vk_server::relay::route_id(&h.cert.fingerprint);
    for _ in 0..100 {
        if relay.is_connected(&route) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (_, dbg) = h.get(&format!("/w/{ws}/relay"), &owner).await;
    assert!(
        relay.is_connected(&route),
        "the office connected to the relay: {dbg}"
    );
    let (_, r) = h.get(&format!("/w/{ws}/relay"), &owner).await;
    assert_eq!(r["status"]["state"], "connected", "{r}");
    assert_eq!(r["status"]["route"], route);

    // Ravi's phone (on the office Wi-Fi) gets its device certificate and the outside address.
    let (st, c) = h
        .post("/devices/me/certificate", Some(&ravi), json!({}))
        .await;
    assert_eq!(st, StatusCode::OK, "{c}");
    let url = c["outside"]["url"].as_str().unwrap();
    assert_eq!(url, format!("https://{route}.r.test:{phone_port}"));
    let (_, again) = h
        .post("/devices/me/certificate", Some(&ravi), json!({}))
        .await;
    assert_eq!(
        again["issued_now"], false,
        "the same certificate until it is near its end"
    );
    assert_eq!(again["certificate_pem"], c["certificate_pem"]);
    let pin = hex::decode(&h.cert.fingerprint).unwrap();
    let key = ravi_phone.key.to_pkcs8_der().unwrap().as_bytes().to_vec();
    let phone = Phone {
        port: phone_port,
        host: format!("{route}.r.test"),
        pin: pin.clone(),
        identity: Some((
            c["certificate_pem"].as_str().unwrap().to_string(),
            key.clone(),
        )),
    };

    // In through the relay: signed-in requests work, and so does sync.
    let (st, me) = phone
        .request("GET", "/me", Some(&ravi), None)
        .await
        .unwrap();
    assert_eq!(st, 200, "{me}");
    assert_eq!(me["user"]["login_id"], "ravi");
    let note = vk_store::ids::new_id();
    let (st, v) = phone
        .request("POST", &format!("/w/{ws}/sync/push"), Some(&ravi), Some(json!({ "ops": [{
            "op_id": "out-1", "entity": "visit_note", "entity_id": note, "kind": "create",
            "fields": { "party_name": "Ganesh Agencies", "note": "Sent from the road", "visited_at": vk_store::clock::now_ms() }
        }] })))
        .await
        .unwrap();
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["results"][0]["status"], "applied", "{v}");
    // Many connections at once.
    let mut joins = Vec::new();
    let phone = Arc::new(phone);
    for _ in 0..20 {
        let (p, t) = (phone.clone(), ravi.clone());
        joins.push(tokio::spawn(async move {
            p.request("GET", "/me", Some(&t), None).await
        }));
    }
    for j in joins {
        assert_eq!(j.await.unwrap().unwrap().0, 200);
    }

    // Another person's token does not work on Ravi's connection, even though it is valid.
    let (st, _) = phone
        .request("GET", "/me", Some(&sita), None)
        .await
        .unwrap();
    assert_eq!(st, 401);
    // Pairing and first-run setup are for the office Wi-Fi only.
    let (st, v) = phone
        .request("POST", "/pair", None, Some(json!({ "code": "ABCD-EFGH" })))
        .await
        .unwrap();
    assert_eq!(st, 403);
    assert_eq!(v["error"], "office_wifi_only");

    // No device certificate: refused before any request is read.
    let anon = Phone {
        port: phone_port,
        host: format!("{route}.r.test"),
        pin: pin.clone(),
        identity: None,
    };
    assert!(anon.request("GET", "/health", None, None).await.is_err());
    // A certificate made by someone else for Ravi's key is refused too.
    let fake_ca = make_certs("x.test").unwrap();
    let forged = Phone {
        port: phone_port,
        host: format!("{route}.r.test"),
        pin: pin.clone(),
        identity: Some((fake_ca.cert_pem.clone(), {
            let k = rustls::pki_types::PrivateKeyDer::from_pem_slice(fake_ca.key_pem.as_bytes())
                .unwrap();
            k.secret_der().to_vec()
        })),
    };
    assert!(forged.request("GET", "/health", None, None).await.is_err());
    // A route nobody has: the relay closes the connection.
    let nowhere = Phone {
        port: phone_port,
        host: format!("{}.r.test", "0".repeat(32)),
        pin: pin.clone(),
        identity: phone.identity.clone(),
    };
    assert!(nowhere.request("GET", "/health", None, None).await.is_err());
    // A look-alike office: the phone's pin refuses it, whatever the relay does.
    let wrong_pin = Phone {
        port: phone_port,
        host: format!("{route}.r.test"),
        pin: vec![0; 32],
        identity: phone.identity.clone(),
    };
    assert!(
        wrong_pin
            .request("GET", "/health", None, None)
            .await
            .is_err()
    );

    // The Owner revokes Ravi's phone: it can no longer come in from outside at all.
    let (_, list) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    let att = list["attachments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["device"]["id"] == ravi_phone.id.clone().unwrap().as_str())
        .unwrap();
    let (st, v) = h
        .post(
            &format!(
                "/w/{ws}/devices/attachments/{}/revoke",
                att["attachment_id"].as_str().unwrap()
            ),
            Some(&owner),
            json!({ "version": att["version"], "note": "phone lost" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(phone.request("GET", "/health", None, None).await.is_err());

    // Switching outside access off disconnects the office from the relay.
    let mut off = settings.clone();
    off["enabled"] = json!(false);
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/relay"),
            Some(&owner),
            Some(off),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    for _ in 0..100 {
        if !relay.is_connected(&route) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!relay.is_connected(&route));
    let (_, r) = h.get(&format!("/w/{ws}/relay"), &owner).await;
    assert_eq!(r["status"]["state"], "off");
    assert!(r["status"]["phones_joined"].as_u64().unwrap() >= 22, "{r}");
    assert!(r["status"]["phones_refused"].as_u64().unwrap() >= 2, "{r}");
}

#[tokio::test]
async fn an_office_reconnects_after_the_relay_restarts() {
    let h = Harness::new();
    let mut dev = Device::new();
    let s = h.setup(&mut dev).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&dev).await;
    let rc = make_certs("relay.test").unwrap();
    let ol = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = ol.local_addr().unwrap();
    let make = || {
        Relay::new(RelayConfig {
            phone_domain: "r.test".into(),
            office_tls: office_port_tls(&rc.cert_pem, &rc.key_pem).unwrap(),
            limits: Limits::default(),
        })
    };
    let relay = make();
    let r = relay.clone();
    let server = tokio::spawn(async move { r.serve_offices(ol).await });
    vk_server::relay::spawn(
        h.state.clone(),
        h.cert.clone(),
        vk_server::api::router(h.state.clone()),
    );
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/relay"),
            Some(&owner),
            Some(json!({
                "enabled": true, "office_address": addr.to_string(), "server_name": "relay.test",
                "phone_host": "r.test", "phone_port": 443, "ca_pem": rc.ca_pem,
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let route = vk_server::relay::route_id(&h.cert.fingerprint);
    async fn wait(r: Relay, route: &str) -> bool {
        for _ in 0..200 {
            if r.is_connected(route) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }
    assert!(wait(relay.clone(), &route).await);
    // The relay goes away (its connections are dropped), then comes back on the same address.
    server.abort();
    relay.close_all();
    drop(relay);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let relay2 = make();
    let ol = tokio::net::TcpListener::bind(addr).await.unwrap();
    let r = relay2.clone();
    tokio::spawn(async move { r.serve_offices(ol).await });
    assert!(
        wait(relay2.clone(), &route).await,
        "the office came back by itself"
    );
}
