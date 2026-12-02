//! Backup on one "PC", restore on another with the recovery code, then sign in there.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use http_body_util::BodyExt;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use tower::ServiceExt;
use vk_server::backup;

async fn call(
    app: &axum::Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"));
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let req = match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn app_for(dir: &std::path::Path) -> (axum::Router, String) {
    let (state, cert) = vk_server::open_state(&vk_server::Config {
        data_dir: dir.to_path_buf(),
        dev: true,
    })
    .unwrap();
    (
        vk_server::api::router(state)
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5000)))),
        cert.fingerprint,
    )
}

fn sign(k: &SigningKey, m: &str) -> String {
    let s: Signature = k.sign(m.as_bytes());
    B64.encode(s.to_der().as_bytes())
}

async fn login(app: &axum::Router, k: &SigningKey, device_id: &str) -> (StatusCode, Value) {
    let (_, ch) = call(app, Method::GET, "/auth/challenge", None, None).await;
    let nonce = ch["nonce"].as_str().unwrap().to_string();
    call(
        app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({
            "login_id": "owner", "password": "owner password 1", "device_id": device_id,
            "nonce": nonce, "signature": sign(k, &format!("vahikosha-login-v1:{nonce}")),
        })),
    )
    .await
}

#[tokio::test]
async fn backup_then_restore_on_a_new_pc() {
    let pc1 = tempfile::tempdir().unwrap();
    let (app, fp1) = app_for(pc1.path());
    let key = SigningKey::random(&mut rand::rngs::OsRng);
    let pk = B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
    let (st, s) = call(&app, Method::POST, "/setup", None, Some(json!({
        "organisation_name": "Demo", "workspace": { "name": "Demo Traders" },
        "owner": { "login_id": "owner", "display_name": "Asha", "password": "owner password 1" },
        "device": { "name": "Office PC", "platform": "windows", "public_key": pk },
        "signature": sign(&key, &format!("vahikosha-pair-v1:SETUP:{pk}")),
    }))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    let code = s["recovery_code"].as_str().unwrap().to_string();
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let device = s["device_id"].as_str().unwrap().to_string();

    // Owner (restricted until app code) cannot use data endpoints yet; use the library directly
    // for the backup list check, and the API after confirming permissions are enforced.
    let (_, l) = login(&app, &key, &device).await;
    let token = l["token"].as_str().unwrap().to_string();
    let (st, _) = call(
        &app,
        Method::POST,
        &format!("/w/{ws}/backups"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "restricted session must not make backups"
    );

    // Make two backups through the library (as the daily schedule does).
    let (state, _) = vk_server::open_state(&vk_server::Config {
        data_dir: pc1.path().to_path_buf(),
        dev: true,
    })
    .unwrap();
    let m1 = vk_server::api::backups::make_backup(&state.0, "scheduled").unwrap();
    let m2 = vk_server::api::backups::make_backup(&state.0, "manual").unwrap();
    let list = backup::list(pc1.path()).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, m2.id, "newest first");
    assert!(m1.audit_entries >= 1);
    // An interrupted backup (no manifest) is not listed.
    std::fs::create_dir_all(backup::backups_dir(pc1.path()).join("20260101-000000-broken"))
        .unwrap();
    assert_eq!(backup::list(pc1.path()).unwrap().len(), 2);
    let folder = backup::backups_dir(pc1.path()).join(&list[0].folder);

    // Wrong code: nothing restored.
    let pc2 = tempfile::tempdir().unwrap();
    let wrong = "0000000000000000000000000000000000";
    assert!(matches!(
        backup::restore(&folder, pc2.path(), wrong, true, None),
        Err(backup::BackupError::WrongRecoveryCode)
    ));
    assert!(!vk_server::db_path(pc2.path()).exists());

    // A changed file: refused.
    let tampered = tempfile::tempdir().unwrap();
    copy_dir(&folder, tampered.path());
    let db = tampered.path().join(backup::DB_FILE);
    let mut bytes = std::fs::read(&db).unwrap();
    let n = bytes.len() - 10;
    bytes[n] ^= 1;
    std::fs::write(&db, bytes).unwrap();
    assert!(matches!(
        backup::restore(tampered.path(), pc2.path(), &code, true, None),
        Err(backup::BackupError::Checksum(_))
    ));

    // Right code: restored, same certificate (paired devices keep working), owner can sign in.
    let r = backup::restore(&folder, pc2.path(), &code.to_lowercase(), true, None).unwrap();
    assert_eq!(r.backup_id, m2.id);
    assert!(r.previous_moved_to.is_none());
    let (app2, fp2) = app_for(pc2.path());
    assert_eq!(fp1, fp2);
    let (st, l2) = login(&app2, &key, &device).await;
    assert_eq!(st, StatusCode::OK, "{l2}");

    // Restoring over existing data keeps the old data aside.
    drop(app2);
    let again = tempfile::tempdir().unwrap();
    copy_dir(pc2.path(), again.path());
    let r2 = backup::restore(&folder, again.path(), &code, true, None).unwrap();
    let aside = r2.previous_moved_to.expect("old data moved aside");
    assert!(
        std::path::Path::new(&aside)
            .join("db")
            .join("office.vkdb")
            .exists()
    );

    // Online server (key kept in a systemd credential): the restored key is written to a file
    // only this account can read, and nothing is put into the data folder's key store.
    let online = tempfile::tempdir().unwrap();
    let key_file = online.path().join("restored.key");
    backup::restore(
        &folder,
        &online.path().join("data"),
        &code,
        true,
        Some(&key_file),
    )
    .unwrap();
    let hex_key = std::fs::read_to_string(&key_file).unwrap();
    assert_eq!(hex_key.len(), 64);
    assert!(!online.path().join("data/keys/db.key").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&key_file).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
    // It will not overwrite a key file that is already there.
    assert!(
        backup::restore(
            &folder,
            &online.path().join("data2"),
            &code,
            true,
            Some(&key_file)
        )
        .is_err()
    );
    assert!(
        !online.path().join("data2").exists(),
        "refused before touching anything"
    );
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}
