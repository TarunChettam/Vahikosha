//! The client core against a real office server running in this process, over real sockets:
//! plain HTTP on loopback for setup, and TLS pinned to the server certificate for a second PC.

use std::net::SocketAddr;

use serde_json::json;
use vk_client::{Client, ClientError, DeviceIdentity, Endpoint, PairingQr, SetupRequest};

struct Server {
    local: SocketAddr,
    lan: SocketAddr,
    fingerprint: String,
    _dir: tempfile::TempDir,
}

async fn start_server() -> Server {
    let dir = tempfile::tempdir().unwrap();
    let cfg = vk_server::Config {
        data_dir: dir.path().to_path_buf(),
        dev: true,
    };
    let (state, cert) = vk_server::open_state(&cfg).unwrap();
    let app = vk_server::api::router(state);

    let tls = axum_server::tls_rustls::RustlsConfig::from_config(
        vk_server::tls::server_config(&cert).unwrap(),
    );
    let lan_l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let local_l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (lan, local) = (lan_l.local_addr().unwrap(), local_l.local_addr().unwrap());
    let a = app.clone();
    tokio::spawn(async move {
        axum_server::from_tcp_rustls(lan_l, tls)
            .serve(a.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .unwrap();
    });
    tokio::spawn(async move {
        axum_server::from_tcp(local_l)
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .unwrap();
    });
    Server {
        local,
        lan,
        fingerprint: cert.fingerprint,
        _dir: dir,
    }
}

fn totp_from(secret_b32: &str) -> totp_rs::TOTP {
    let secret = totp_rs::Secret::Encoded(secret_b32.to_string())
        .to_bytes()
        .unwrap();
    totp_rs::TOTP::new(
        totp_rs::Algorithm::SHA1,
        6,
        1,
        30,
        secret,
        None,
        "owner".into(),
    )
    .unwrap()
}

fn step_code(totp: &totp_rs::TOTP, ahead: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    totp.generate((now / 30 + ahead) * 30)
}

#[tokio::test]
async fn setup_locally_then_pair_second_pc_over_pinned_tls() {
    let srv = start_server().await;
    let keys = tempfile::tempdir().unwrap();

    // --- Office PC: plain HTTP to itself only.
    let office_id = DeviceIdentity::load_or_create(&keys.path().join("office"), true).unwrap();
    let mut office = Client::new(Endpoint {
        base_url: format!("http://{}", srv.local),
        cert_sha256: None,
    })
    .unwrap();
    let h = office.health().await.unwrap();
    assert!(!h.setup_complete);
    assert_eq!(
        h.cert_fingerprint.as_deref(),
        Some(srv.fingerprint.as_str())
    );

    let s = office
        .setup(
            &office_id,
            &SetupRequest {
                organisation_name: "Demo Group".into(),
                server_name: None,
                workspace: json!({ "name": "Demo Traders", "state_code": "29" }),
                owner_login_id: "owner".into(),
                owner_display_name: "Asha Owner".into(),
                owner_password: "owner password 1".into(),
                owner_email: None,
                owner_mobile: None,
                device_name: "Office PC".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(s.recovery_code.len(), 35);

    let first = office
        .login(&office_id, &s.device_id, "owner", "owner password 1", None)
        .await
        .unwrap();
    assert!(first.app_code_setup_required);
    let secret = office
        .post("/auth/app-code/setup", &json!({}))
        .await
        .unwrap();
    let totp = totp_from(secret["secret_base32"].as_str().unwrap());
    office
        .post(
            "/auth/app-code/confirm",
            &json!({ "app_code": step_code(&totp, 0) }),
        )
        .await
        .unwrap();

    let ws = &s.workspace_id;
    let pc = office
        .post(
            &format!("/w/{ws}/devices/pairing-codes"),
            &json!({ "user_id": s.user_id }),
        )
        .await
        .unwrap();
    let mut qr: PairingQr = serde_json::from_value(pc["qr_payload"].clone()).unwrap();
    assert_eq!(qr.cert_sha256, srv.fingerprint);
    // In the office the QR lists the PC's LAN addresses; in this test the server listens on loopback.
    qr.hosts = vec![srv.lan.ip().to_string()];
    qr.port = srv.lan.port();

    // --- An impostor server: right address, but the PC expects a different certificate.
    let wrong = "ab".repeat(32);
    let fake = Client::new(Endpoint::lan(&qr.hosts[0], qr.port, &wrong)).unwrap();
    assert!(matches!(
        fake.health().await,
        Err(ClientError::CertificateMismatch)
    ));

    // --- Second PC over pinned TLS.
    let pc2_id = DeviceIdentity::load_or_create(&keys.path().join("pc2"), true).unwrap();
    let mut pc2 = Client::new(Endpoint::lan(&qr.hosts[0], qr.port, &qr.cert_sha256)).unwrap();
    assert!(pc2.health().await.unwrap().setup_complete);

    // Spaces and lower case in a typed code are fine.
    let typed = qr
        .code
        .to_lowercase()
        .chars()
        .flat_map(|c| [c, ' '])
        .collect::<String>();
    let p = pc2.pair(&pc2_id, &typed, "Accounts PC").await.unwrap();
    assert_eq!(p.status, "pending");
    assert_eq!(p.workspace_name, "Demo Traders");

    let err = pc2
        .login(
            &pc2_id,
            &p.device_id,
            "owner",
            "owner password 1",
            Some(&step_code(&totp, 1)),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "device_pending");

    office
        .post(
            &format!("/w/{ws}/devices/attachments/{}/approve", p.attachment_id),
            &json!({ "version": 1 }),
        )
        .await
        .unwrap();

    let ok = pc2
        .login(
            &pc2_id,
            &p.device_id,
            "owner",
            "owner password 1",
            Some(&step_code(&totp, 1)),
        )
        .await
        .unwrap();
    assert!(!ok.app_code_setup_required);
    let me = pc2.get("/me").await.unwrap();
    assert_eq!(me["device_id"], p.device_id.as_str());
    assert_eq!(me["workspaces"].as_array().unwrap().len(), 1);

    // Another PC's key cannot sign in as this one.
    let other = DeviceIdentity::load_or_create(&keys.path().join("other"), true).unwrap();
    let err = pc2
        .login(
            &other,
            &p.device_id,
            "owner",
            "owner password 1",
            Some(&step_code(&totp, 1)),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "device_not_recognised");

    pc2.logout().await.unwrap();
    assert!(pc2.token().is_none());
}

#[test]
fn plain_http_to_another_pc_is_refused() {
    let e = Client::new(Endpoint {
        base_url: "http://192.168.1.20:8470".into(),
        cert_sha256: None,
    });
    assert!(matches!(e, Err(ClientError::InsecureRemote)));
    let e = Client::new(Endpoint {
        base_url: "https://192.168.1.20:8471".into(),
        cert_sha256: None,
    });
    assert!(matches!(e, Err(ClientError::BadAddress(_))));
}

#[test]
fn device_key_survives_restart_and_is_bound_to_its_purpose() {
    let dir = tempfile::tempdir().unwrap();
    let a = DeviceIdentity::load_or_create(dir.path(), true).unwrap();
    let b = DeviceIdentity::load_or_create(dir.path(), true).unwrap();
    assert_eq!(a.public_key_b64(), b.public_key_b64());
    assert_eq!(a.short_id().len(), 9);
    // A blob protected for another purpose does not open as a device key.
    let blob = vk_protect::protect(&[7u8; 32], "vahikosha-db-key-v1", true).unwrap();
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("device.key"), blob).unwrap();
    assert!(DeviceIdentity::load_or_create(other.path(), true).is_err());
}

#[test]
fn fingerprints_format_and_normalise() {
    let fp = "0123456789abcdef".repeat(4);
    let shown = vk_client::format_fingerprint(&fp);
    assert_eq!(shown.split(' ').count(), 16);
    assert_eq!(
        vk_client::normalise_fingerprint(&shown).as_deref(),
        Some(fp.as_str())
    );
    assert_eq!(vk_client::normalise_fingerprint("abc"), None);
}
