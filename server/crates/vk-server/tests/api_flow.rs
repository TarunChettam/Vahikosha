//! End-to-end tests of the Local API: setup, sign-in with device keys and app codes,
//! members and roles, device pairing with owner approval, revocation, workspace isolation.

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

struct Device {
    key: SigningKey,
    id: Option<String>,
}

impl Device {
    fn new() -> Self {
        Self {
            key: SigningKey::random(&mut rand::rngs::OsRng),
            id: None,
        }
    }
    fn public_key(&self) -> String {
        B64.encode(self.key.verifying_key().to_encoded_point(false).as_bytes())
    }
    fn sign(&self, msg: &str) -> String {
        let sig: Signature = self.key.sign(msg.as_bytes());
        B64.encode(sig.to_der().as_bytes())
    }
    fn info(&self, name: &str, platform: &str) -> Value {
        json!({ "name": name, "platform": platform, "os_version": "test", "app_version": "0.1.0", "public_key": self.public_key() })
    }
}

struct Harness {
    app: Router,
    state: AppState,
    _dir: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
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
            _dir: dir,
        }
    }

    async fn call(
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

    async fn get(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.call(Method::GET, path, Some(token), None).await
    }
    async fn post(&self, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, path, token, Some(body)).await
    }

    async fn login(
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

    async fn setup(&self, owner_dev: &mut Device) -> Value {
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
    async fn owner_full_token(&self, owner_dev: &Device) -> (String, totp_rs::TOTP) {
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

fn next_step_code(totp: &totp_rs::TOTP) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    totp.generate((now / 30 + 1) * 30)
}

#[tokio::test]
async fn setup_then_owner_signs_in_with_app_code() {
    let h = Harness::new();
    let (_, health) = h.call(Method::GET, "/health", None, None).await;
    assert_eq!(health["setup_complete"], false);
    assert!(health["cert_fingerprint"].as_str().unwrap().len() == 64);

    let mut owner_dev = Device::new();
    let s = h.setup(&mut owner_dev).await;
    assert_eq!(s["recovery_code"].as_str().unwrap().len(), 35);
    let ws = s["workspace_id"].as_str().unwrap().to_string();

    // Setup works only once.
    let mut other = Device::new();
    let (st, _) = h
        .post(
            "/setup",
            None,
            json!({ "organisation_name": "X", "workspace": { "name": "X" },
                    "owner": { "login_id": "x123", "display_name": "X", "password": "another password" },
                    "device": other.info("X", "windows"),
                    "signature": other.sign(&format!("vahikosha-pair-v1:SETUP:{}", other.public_key())) }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    other.id = None;

    // First sign-in is restricted until the app code is set up.
    let (_, v) = h.login("owner", "owner password 1", &owner_dev, None).await;
    let restricted = v["token"].as_str().unwrap().to_string();
    let (st, v) = h.get(&format!("/w/{ws}/members"), &restricted).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(v["error"], "app_code_setup_required");

    let (token, totp) = h.owner_full_token(&owner_dev).await;
    let (st, v) = h.get(&format!("/w/{ws}/members"), &token).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["members"].as_array().unwrap().len(), 1);

    // From now on the app code is required, and a code cannot be used twice.
    let (st, v) = h.login("owner", "owner password 1", &owner_dev, None).await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("app_code_required"))
    );
    let code = next_step_code(&totp);
    let (st, v) = h
        .login("owner", "owner password 1", &owner_dev, Some(&code))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["app_code_setup_required"], false);
    let (st, v) = h
        .login("owner", "owner password 1", &owner_dev, Some(&code))
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("app_code_invalid"))
    );

    // A device that did not sign with its own key is refused.
    let mut impostor = Device::new();
    impostor.id = owner_dev.id.clone();
    let (st, v) = h
        .login(
            "owner",
            "owner password 1",
            &impostor,
            Some(&next_step_code(&totp)),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("device_not_recognised"))
    );
}

#[tokio::test]
async fn pairing_needs_owner_approval_and_revoke_cuts_access() {
    let h = Harness::new();
    let mut owner_dev = Device::new();
    let ws = h.setup(&mut owner_dev).await["workspace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (owner, _) = h.owner_full_token(&owner_dev).await;

    // Add a salesperson.
    let (st, m) = h
        .post(&format!("/w/{ws}/members"), Some(&owner), json!({
            "login_id": "ravi", "display_name": "Ravi Sales", "temporary_password": "temporary pass 1", "role_code": "salesperson"
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{m}");
    let ravi = m["user_id"].as_str().unwrap().to_string();

    // Pairing code for Ravi, used by his phone.
    let (st, pc) = h
        .post(
            &format!("/w/{ws}/devices/pairing-codes"),
            Some(&owner),
            json!({ "user_id": ravi }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{pc}");
    let code = pc["code"].as_str().unwrap().to_string();
    let mut phone = Device::new();
    let (st, p) = h
        .post("/pair", None, json!({
            "code": code.to_lowercase(), "device": phone.info("Ravi's phone", "android"),
            "signature": phone.sign(&format!("vahikosha-pair-v1:{}:{}", code, phone.public_key())),
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["status"], "pending");
    phone.id = Some(p["device_id"].as_str().unwrap().to_string());
    let att = p["attachment_id"].as_str().unwrap().to_string();

    // The code works only once.
    let mut phone2 = Device::new();
    let (st, v) = h
        .post("/pair", None, json!({ "code": code, "device": phone2.info("Other", "android"),
            "signature": phone2.sign(&format!("vahikosha-pair-v1:{}:{}", code, phone2.public_key())) }))
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("invalid_pairing_code"))
    );
    phone2.id = None;

    // Waiting for approval.
    let (st, v) = h.login("ravi", "temporary pass 1", &phone, None).await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("device_pending"))
    );

    // Owner approves.
    let (st, v) = h
        .post(
            &format!("/w/{ws}/devices/attachments/{att}/approve"),
            Some(&owner),
            json!({ "version": 1 }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = h.login("ravi", "temporary pass 1", &phone, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["must_change_password"], true);
    assert_eq!(
        v["app_code_setup_required"], false,
        "a salesperson does not need an app code"
    );
    let ravi_token = v["token"].as_str().unwrap().to_string();

    // Permissions are enforced on the server.
    let (st, _) = h.get(&format!("/w/{ws}/members"), &ravi_token).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = h.get(&format!("/w/{ws}/me/permissions"), &ravi_token).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["role_code"], "salesperson");
    let (st, _) = h
        .post(
            &format!("/w/{ws}/devices/pairing-codes"),
            Some(&ravi_token),
            json!({ "user_id": ravi }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Revoke: existing session stops working and the device cannot sign in again.
    let (st, v) = h
        .post(
            &format!("/w/{ws}/devices/attachments/{att}/revoke"),
            Some(&owner),
            json!({ "version": 2, "note": "Phone lost" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = h.get("/me", &ravi_token).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, v) = h.login("ravi", "temporary pass 1", &phone, None).await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("device_revoked"))
    );

    // History keeps the whole story.
    let (_, hist) = h
        .get(
            &format!("/w/{ws}/devices/{}/history", phone.id.clone().unwrap()),
            &owner,
        )
        .await;
    let kinds: Vec<&str> = hist["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["revoke", "approve", "pair_requested"]);

    // The Owner can reactivate it.
    let (st, v) = h
        .post(
            &format!("/w/{ws}/devices/attachments/{att}/reactivate"),
            Some(&owner),
            json!({ "version": 3 }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = h.login("ravi", "temporary pass 1", &phone, None).await;
    assert_eq!(st, StatusCode::OK);

    // The audit chain is intact after all of this.
    let n = h.state.0.store.read(vk_store::audit::verify).unwrap();
    assert!(n >= 8, "expected a full audit trail, got {n}");
}

#[tokio::test]
async fn administrator_cannot_approve_devices_or_touch_owner() {
    let h = Harness::new();
    let mut owner_dev = Device::new();
    let ws = h.setup(&mut owner_dev).await["workspace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (owner, _) = h.owner_full_token(&owner_dev).await;

    let (_, m) = h
        .post(&format!("/w/{ws}/members"), Some(&owner), json!({
            "login_id": "meena", "display_name": "Meena Admin", "temporary_password": "admin password 1", "role_code": "administrator"
        }))
        .await;
    let meena = m["user_id"].as_str().unwrap().to_string();
    let (_, pc) = h
        .post(
            &format!("/w/{ws}/devices/pairing-codes"),
            Some(&owner),
            json!({ "user_id": meena }),
        )
        .await;
    let code = pc["code"].as_str().unwrap().to_string();
    let mut pc2 = Device::new();
    let (_, p) = h
        .post(
            "/pair",
            None,
            json!({ "code": code, "device": pc2.info("Front desk PC", "windows"),
            "signature": pc2.sign(&format!("vahikosha-pair-v1:{}:{}", code, pc2.public_key())) }),
        )
        .await;
    pc2.id = Some(p["device_id"].as_str().unwrap().to_string());
    let att = p["attachment_id"].as_str().unwrap().to_string();
    h.post(
        &format!("/w/{ws}/devices/attachments/{att}/approve"),
        Some(&owner),
        json!({ "version": 1 }),
    )
    .await;

    // Admins must set up an app code too.
    let (_, v) = h.login("meena", "admin password 1", &pc2, None).await;
    assert_eq!(v["app_code_setup_required"], true);
    let t = v["token"].as_str().unwrap().to_string();
    let (_, s) = h.post("/auth/app-code/setup", Some(&t), json!({})).await;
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
        "meena".into(),
    )
    .unwrap();
    h.post(
        "/auth/app-code/confirm",
        Some(&t),
        json!({ "app_code": totp.generate_current().unwrap() }),
    )
    .await;
    let admin = t;

    // Admin can add people and make pairing codes...
    let (st, v) = h
        .post(&format!("/w/{ws}/members"), Some(&admin), json!({
            "login_id": "kiran", "display_name": "Kiran", "temporary_password": "kiran password 1", "role_code": "warehouse_staff"
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let kiran = v["user_id"].as_str().unwrap().to_string();
    let (st, pc) = h
        .post(
            &format!("/w/{ws}/devices/pairing-codes"),
            Some(&admin),
            json!({ "user_id": kiran }),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let code = pc["code"].as_str().unwrap().to_string();
    let phone = Device::new();
    let (_, p) = h
        .post("/pair", None, json!({ "code": code, "device": phone.info("Kiran phone", "android"),
            "signature": phone.sign(&format!("vahikosha-pair-v1:{}:{}", code, phone.public_key())) }))
        .await;
    let att = p["attachment_id"].as_str().unwrap().to_string();

    // ...but cannot approve devices, give the Owner role, or change the Owner.
    let (st, _) = h
        .post(
            &format!("/w/{ws}/devices/attachments/{att}/approve"),
            Some(&admin),
            json!({ "version": 1 }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = h
        .post(&format!("/w/{ws}/members"), Some(&admin), json!({
            "login_id": "sneaky", "display_name": "S", "temporary_password": "sneaky password", "role_code": "owner"
        }))
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("owner_only"))
    );
    let (_, members) = h.get(&format!("/w/{ws}/members"), &admin).await;
    let owner_member = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role_code"] == "owner")
        .unwrap()
        .clone();
    let (st, _) = h
        .call(
            Method::PATCH,
            &format!(
                "/w/{ws}/members/{}",
                owner_member["member_id"].as_str().unwrap()
            ),
            Some(&admin),
            Some(json!({ "version": owner_member["version"], "status": "removed" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // The last Owner cannot be demoted, even by... there is only one Owner, and they cannot change themselves.
    let (st, _) = h
        .call(
            Method::PATCH,
            &format!(
                "/w/{ws}/members/{}",
                owner_member["member_id"].as_str().unwrap()
            ),
            Some(&owner),
            Some(json!({ "version": owner_member["version"], "role_code": "viewer" })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn businesses_are_isolated_and_lockout_works() {
    let h = Harness::new();
    let mut owner_dev = Device::new();
    let ws1 = h.setup(&mut owner_dev).await["workspace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (owner, totp) = h.owner_full_token(&owner_dev).await;

    let (st, v) = h
        .post(
            "/workspaces",
            Some(&owner),
            json!({ "name": "Demo Agencies" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let ws2 = v["id"].as_str().unwrap().to_string();
    let (_, me) = h.get("/me", &owner).await;
    assert_eq!(me["workspaces"].as_array().unwrap().len(), 2);

    // A salesperson in business 1 cannot see business 2 at all.
    let (_, m) = h
        .post(&format!("/w/{ws1}/members"), Some(&owner), json!({
            "login_id": "ravi", "display_name": "Ravi", "temporary_password": "temporary pass 1", "role_code": "salesperson"
        }))
        .await;
    let ravi = m["user_id"].as_str().unwrap().to_string();
    let (_, pc) = h
        .post(
            &format!("/w/{ws1}/devices/pairing-codes"),
            Some(&owner),
            json!({ "user_id": ravi }),
        )
        .await;
    let code = pc["code"].as_str().unwrap().to_string();
    let mut phone = Device::new();
    let (_, p) = h
        .post("/pair", None, json!({ "code": code, "device": phone.info("Phone", "android"),
            "signature": phone.sign(&format!("vahikosha-pair-v1:{}:{}", code, phone.public_key())) }))
        .await;
    phone.id = Some(p["device_id"].as_str().unwrap().to_string());
    h.post(
        &format!(
            "/w/{ws1}/devices/attachments/{}/approve",
            p["attachment_id"].as_str().unwrap()
        ),
        Some(&owner),
        json!({ "version": 1 }),
    )
    .await;
    let (_, v) = h.login("ravi", "temporary pass 1", &phone, None).await;
    let ravi_token = v["token"].as_str().unwrap().to_string();
    let (st, _) = h
        .get(&format!("/w/{ws2}/me/permissions"), &ravi_token)
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = h
        .get(&format!("/w/{ws1}/me/permissions"), &ravi_token)
        .await;
    assert_eq!(st, StatusCode::OK);

    // Five wrong passwords lock the account for a while, even with the right password after.
    for _ in 0..5 {
        let (st, _) = h
            .login("owner", "wrong password!", &owner_dev, Some("000000"))
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    let (st, v) = h
        .login(
            "owner",
            "owner password 1",
            &owner_dev,
            Some(&next_step_code(&totp)),
        )
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("locked"))
    );

    // Unknown user IDs get the same answer as a wrong password.
    let (st, v) = h
        .login("nobody", "whatever password", &owner_dev, None)
        .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("invalid_credentials"))
    );
}

#[tokio::test]
async fn optimistic_versions_stop_lost_updates() {
    let h = Harness::new();
    let mut owner_dev = Device::new();
    let ws = h.setup(&mut owner_dev).await["workspace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (owner, _) = h.owner_full_token(&owner_dev).await;
    let (st, v) = h
        .call(
            Method::PATCH,
            &format!("/w/{ws}"),
            Some(&owner),
            Some(json!({ "version": 1, "name": "Demo Traders Pvt Ltd" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["version"], 2);
    // A second edit based on the old version is refused instead of silently overwriting.
    let (st, _) = h
        .call(
            Method::PATCH,
            &format!("/w/{ws}"),
            Some(&owner),
            Some(json!({ "version": 1, "name": "Stale edit" })),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = h
        .call(
            Method::PATCH,
            &format!("/w/{ws}"),
            Some(&owner),
            Some(json!({ "version": 2, "gstin": "27AAPFU0939F1ZX" })),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "bad GSTIN check digit is rejected"
    );
}
