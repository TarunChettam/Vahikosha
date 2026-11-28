//! Shared test harness: an in-process server, device keys, sign-in with app codes.
#![allow(dead_code)]

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use http_body_util::BodyExt;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use tower::ServiceExt;
use vk_server::state::AppState;

pub struct Device {
    pub key: SigningKey,
    pub id: Option<String>,
}

impl Device {
    pub fn new() -> Self {
        Self {
            key: SigningKey::random(&mut rand::rngs::OsRng),
            id: None,
        }
    }
    pub fn public_key(&self) -> String {
        B64.encode(self.key.verifying_key().to_encoded_point(false).as_bytes())
    }
    pub fn sign(&self, msg: &str) -> String {
        let sig: Signature = self.key.sign(msg.as_bytes());
        B64.encode(sig.to_der().as_bytes())
    }
    pub fn info(&self, name: &str, platform: &str) -> Value {
        json!({ "name": name, "platform": platform, "os_version": "test", "app_version": "0.1.0", "public_key": self.public_key() })
    }
}

pub struct Harness {
    pub app: Router,
    pub state: AppState,
    pub dir: tempfile::TempDir,
}

impl Harness {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cfg = vk_server::Config {
            data_dir: dir.path().to_path_buf(),
            dev: true,
        };
        let (state, _cert) = vk_server::open_state(&cfg).unwrap();
        let app = vk_server::api::router(state.clone())
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5000))));
        Self {
            app,
            state,
            dir,
        }
    }

    pub async fn call(
        &self,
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
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, v)
    }

    pub async fn get(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.call(Method::GET, path, Some(token), None).await
    }
    pub async fn post(&self, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, path, token, Some(body)).await
    }

    pub async fn login(
        &self,
        login_id: &str,
        password: &str,
        dev: &Device,
        app_code: Option<&str>,
    ) -> (StatusCode, Value) {
        let (_, ch) = self.call(Method::GET, "/auth/challenge", None, None).await;
        let nonce = ch["nonce"].as_str().unwrap().to_string();
        self.post(
            "/auth/login",
            None,
            json!({
                "login_id": login_id, "password": password, "device_id": dev.id.clone().unwrap(),
                "nonce": nonce, "signature": dev.sign(&format!("vahikosha-login-v1:{nonce}")), "app_code": app_code,
            }),
        )
        .await
    }

    pub async fn setup(&self, owner_dev: &mut Device) -> Value {
        let (st, v) = self
            .post(
                "/setup",
                None,
                json!({
                    "organisation_name": "Demo Group",
                    "workspace": { "name": "Demo Traders", "gstin": "27AAPFU0939F1ZV", "state_code": "27" },
                    "owner": { "login_id": "Owner", "display_name": "Asha Owner", "password": "owner password 1" },
                    "device": owner_dev.info("Office PC", "windows"),
                    "signature": owner_dev.sign(&format!("vahikosha-pair-v1:SETUP:{}", owner_dev.public_key())),
                }),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        owner_dev.id = Some(v["device_id"].as_str().unwrap().to_string());
        v
    }

    /// Set up the owner's app code and return a full (unrestricted) owner token.
    pub async fn owner_full_token(&self, owner_dev: &Device) -> (String, totp_rs::TOTP) {
        let (st, v) = self
            .login("owner", "owner password 1", owner_dev, None)
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["app_code_setup_required"], true);
        let token = v["token"].as_str().unwrap().to_string();
        let (_, s) = self
            .post("/auth/app-code/setup", Some(&token), json!({}))
            .await;
        let secret = totp_rs::Secret::Encoded(s["secret_base32"].as_str().unwrap().to_string())
            .to_bytes()
            .unwrap();
        let totp = totp_rs::TOTP::new(
            totp_rs::Algorithm::SHA1,
            6,
            1,
            30,
            secret,
            Some("Vahikosha".into()),
            "owner".into(),
        )
        .unwrap();
        let (st, v) = self
            .post(
                "/auth/app-code/confirm",
                Some(&token),
                json!({ "app_code": totp.generate_current().unwrap() }),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        (token, totp)
    }
}

pub fn next_step_code(totp: &totp_rs::TOTP) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    totp.generate((now / 30 + 1) * 30)
}

pub mod fake_tally;
