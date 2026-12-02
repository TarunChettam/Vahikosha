//! The online server: first-run setup needs the one-time setup code, a browser can be the
//! Owner's approved device, and the web app is served with strict security headers.

mod common;

use std::sync::atomic::Ordering;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::*;
use serde_json::{Value, json};
use tower::ServiceExt;

fn setup_body(dev: &Device, code: Option<&str>) -> Value {
    json!({
        "organisation_name": "Demo Group",
        "workspace": { "name": "Demo Traders" },
        "owner": { "login_id": "owner", "display_name": "Asha Owner", "password": "owner password 1" },
        "device": dev.info("Chrome on the office laptop", "browser"),
        "signature": dev.sign(&format!("vahikosha-pair-v1:SETUP:{}", dev.public_key())),
        "setup_code": code,
    })
}

#[tokio::test]
async fn setup_needs_the_one_time_code_on_the_online_server() {
    let h = Harness::new();
    h.state.0.online.store(true, Ordering::Relaxed);
    let dev = Device::new();

    let (st, v) = h.post("/setup", None, setup_body(&dev, None)).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(v["error"], "setup_code_missing");

    let code = vk_server::api::setup::new_setup_code(h.dir.path()).unwrap();
    let (st, v) = h
        .post("/setup", None, setup_body(&dev, Some("AAAAA-BBBBB")))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(v["error"], "invalid_setup_code");

    let (st, v) = h
        .post("/setup", None, setup_body(&dev, Some(&code.to_lowercase())))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(
        !vk_server::api::setup::setup_code_pending(h.dir.path()),
        "used up"
    );

    // The browser is the Owner's approved device: sign-in works from it.
    let mut d = dev;
    d.id = Some(v["device_id"].as_str().unwrap().to_string());
    let (st, v) = h.login("owner", "owner password 1", &d, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // A second setup is refused even with a fresh code.
    let code = vk_server::api::setup::new_setup_code(h.dir.path()).unwrap();
    let (st, _) = h
        .post("/setup", None, setup_body(&Device::new(), Some(&code)))
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn the_web_app_is_served_with_strict_headers() {
    let h = Harness::new();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(
        web.path().join("index.html"),
        "<!doctype html><title>Vahikosha</title>",
    )
    .unwrap();
    std::fs::create_dir(web.path().join("assets")).unwrap();
    std::fs::write(web.path().join("assets/app-1a2b.js"), "console.log(1)").unwrap();
    let app = vk_server::web::with_web(vk_server::api::router(h.state.clone()), web.path());

    let get = |path: &str| {
        let app = app.clone();
        let req = Request::builder().uri(path).body(Body::empty()).unwrap();
        async move { app.oneshot(req).await.unwrap() }
    };
    let r = get("/").await;
    assert_eq!(r.status(), StatusCode::OK);
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("script-src 'self'") && csp.contains("frame-ancestors 'none'"));
    assert_eq!(r.headers()["x-frame-options"], "DENY");
    assert_eq!(r.headers()["cache-control"], "no-cache");

    // Links into the app get the app; built files are cached for good.
    let r = get("/tally/ledgers").await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = get("/assets/app-1a2b.js").await;
    assert_eq!(
        r.headers()["cache-control"],
        "public, max-age=31536000, immutable"
    );

    // API answers are never cached.
    let r = get("/api/v1/health").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["cache-control"], "no-store");
}

#[tokio::test]
async fn strangers_without_an_approved_device_cannot_lock_anyone_out() {
    let h = Harness::new();
    let mut owner = Device::new();
    h.setup(&mut owner).await;
    // Many wrong passwords from a device the server has never seen, and from a real device id
    // with a forged signature: refused before the password is looked at.
    let mut stranger = Device::new();
    stranger.id = owner.id.clone();
    for _ in 0..(vk_server::auth::MAX_FAILED_LOGINS + 2) {
        let (st, v) = h.login("owner", "wrong password 1", &stranger, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
        assert_eq!(v["error"], "device_not_recognised");
    }
    let mut unknown = Device::new();
    unknown.id = Some("no-such-device".into());
    let (_, v) = h.login("owner", "wrong password 1", &unknown, None).await;
    assert_eq!(v["error"], "device_not_recognised");
    // The Owner can still sign in on their own device.
    let (st, v) = h.login("owner", "owner password 1", &owner, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}
