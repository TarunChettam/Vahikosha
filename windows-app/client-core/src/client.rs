//! HTTP client for the office server's Local API.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::identity::DeviceIdentity;
use crate::messages;
use crate::pin::{PinnedVerifier, client_config};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error(
        "the office server's security check number does not match the one this PC was paired with; do not sign in, and ask your Owner"
    )]
    CertificateMismatch,
    #[error("cannot reach the office server ({0})")]
    Network(String),
    #[error("{message}")]
    Api {
        status: u16,
        code: String,
        message: String,
    },
    #[error(
        "plain HTTP is only allowed to this PC itself; other servers need the security check number"
    )]
    InsecureRemote,
    #[error("invalid server address: {0}")]
    BadAddress(String),
    #[error("not signed in")]
    NotSignedIn,
    #[error("device key: {0}")]
    Identity(String),
    #[error(transparent)]
    Protect(#[from] vk_protect::ProtectError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("unexpected reply from the server: {0}")]
    Decode(String),
}

impl ClientError {
    /// Stable error code, the same as the server's where it came from the server.
    pub fn code(&self) -> &str {
        match self {
            Self::CertificateMismatch => "certificate_mismatch",
            Self::Network(_) => "network",
            Self::Api { code, .. } => code,
            Self::InsecureRemote => "insecure_remote",
            Self::BadAddress(_) => "bad_address",
            Self::NotSignedIn => "not_signed_in",
            Self::Identity(_) | Self::Protect(_) => "device_key",
            Self::Io(_) => "io",
            Self::Decode(_) => "decode",
        }
    }
}

/// Where the office server is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Endpoint {
    /// e.g. "https://192.168.1.20:8471" or "http://127.0.0.1:8470"
    pub base_url: String,
    /// SHA-256 of the server certificate, 64 lower-case hex. Required for anything but loopback.
    pub cert_sha256: Option<String>,
}

impl Endpoint {
    /// The server on this same PC (the office PC itself).
    pub fn local() -> Self {
        Self {
            base_url: "http://127.0.0.1:8470".into(),
            cert_sha256: None,
        }
    }

    pub fn lan(host: &str, port: u16, cert_sha256: &str) -> Self {
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        Self {
            base_url: format!("https://{host}:{port}"),
            cert_sha256: Some(cert_sha256.to_string()),
        }
    }
}

/// What a pairing QR code (or the same details typed in) contains.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingQr {
    pub v: u32,
    pub code: String,
    pub cert_sha256: String,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default = "default_port")]
    pub port: u16,
}

fn default_port() -> u16 {
    8471
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Health {
    pub status: String,
    pub version: String,
    pub schema_version: i64,
    pub setup_complete: bool,
    pub server_id: Option<String>,
    pub cert_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupRequest {
    pub organisation_name: String,
    pub server_name: Option<String>,
    /// Business profile: name, gstin, pan, state_code, address, fy_start_month, ...
    pub workspace: Value,
    pub owner_login_id: String,
    pub owner_display_name: String,
    pub owner_password: String,
    pub owner_email: Option<String>,
    pub owner_mobile: Option<String>,
    pub device_name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SetupOutcome {
    pub recovery_code: String,
    pub organisation_id: String,
    pub workspace_id: String,
    pub user_id: String,
    pub device_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PairOutcome {
    pub device_id: String,
    pub attachment_id: String,
    pub status: String,
    pub workspace_name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LoginOutcome {
    pub token: String,
    pub expires_at: i64,
    pub user_id: String,
    pub app_code_setup_required: bool,
    pub must_change_password: bool,
}

pub struct Client {
    endpoint: Endpoint,
    http: reqwest::Client,
    verifier: Option<Arc<PinnedVerifier>>,
    token: Option<String>,
}

pub const PLATFORM: &str = "windows";

fn device_info(id: &DeviceIdentity, name: &str) -> Value {
    json!({
        "name": name,
        "platform": PLATFORM,
        "os_version": std::env::consts::OS,
        "app_version": env!("CARGO_PKG_VERSION"),
        "public_key": id.public_key_b64(),
    })
}

impl Client {
    pub fn new(endpoint: Endpoint) -> Result<Self, ClientError> {
        let url = url::Url::parse(&endpoint.base_url)
            .map_err(|e| ClientError::BadAddress(e.to_string()))?;
        let builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .user_agent(concat!("Vahikosha-Windows/", env!("CARGO_PKG_VERSION")));
        let (http, verifier) = match url.scheme() {
            "http" => {
                let loopback = match url.host() {
                    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                    Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
                    None => false,
                };
                if !loopback {
                    return Err(ClientError::InsecureRemote);
                }
                // No TLS is used here, but reqwest still needs a TLS config. One that trusts
                // no certificate at all keeps this client from ever reaching an HTTPS server.
                let (cfg, _) =
                    client_config([0u8; 32]).map_err(|e| ClientError::Network(e.to_string()))?;
                (builder.use_preconfigured_tls(cfg).build(), None)
            }
            "https" => {
                let fp = endpoint
                    .cert_sha256
                    .as_deref()
                    .and_then(crate::normalise_fingerprint)
                    .ok_or(ClientError::BadAddress(
                        "a security check number is needed for this server".into(),
                    ))?;
                let pin: [u8; 32] = hex::decode(fp)
                    .ok()
                    .and_then(|b| b.try_into().ok())
                    .ok_or(ClientError::BadAddress("bad security check number".into()))?;
                let (cfg, verifier) =
                    client_config(pin).map_err(|e| ClientError::Network(e.to_string()))?;
                (builder.use_preconfigured_tls(cfg).build(), Some(verifier))
            }
            other => {
                return Err(ClientError::BadAddress(format!(
                    "unsupported scheme {other}"
                )));
            }
        };
        let http = http.map_err(|e| ClientError::Network(e.to_string()))?;
        Ok(Self {
            endpoint,
            http,
            verifier,
            token: None,
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token;
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}/api/v1{}",
            self.endpoint.base_url.trim_end_matches('/'),
            path
        )
    }

    fn map_send_error(&self, e: reqwest::Error) -> ClientError {
        if let Some(v) = &self.verifier
            && v.mismatch_seen.swap(false, Ordering::SeqCst)
        {
            return ClientError::CertificateMismatch;
        }
        ClientError::Network(e.to_string())
    }

    /// Send any request to the Local API. `path` starts with "/", e.g. "/me" or "/w/{id}/members".
    pub async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, ClientError> {
        let mut req = self.http.request(method, self.url(path));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req.send().await.map_err(|e| self.map_send_error(e))?;
        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;
        let v: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).map_err(|e| ClientError::Decode(e.to_string()))?
        };
        if status.is_success() {
            Ok(v)
        } else {
            Err(ClientError::Api {
                status: status.as_u16(),
                code: v["error"].as_str().unwrap_or("error").to_string(),
                message: v["message"]
                    .as_str()
                    .unwrap_or("the server refused the request")
                    .to_string(),
            })
        }
    }

    pub async fn get(&self, path: &str) -> Result<Value, ClientError> {
        self.call(reqwest::Method::GET, path, None).await
    }
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, ClientError> {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }
    pub async fn patch(&self, path: &str, body: &Value) -> Result<Value, ClientError> {
        self.call(reqwest::Method::PATCH, path, Some(body)).await
    }

    fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, ClientError> {
        serde_json::from_value(v).map_err(|e| ClientError::Decode(e.to_string()))
    }

    pub async fn health(&self) -> Result<Health, ClientError> {
        Self::decode(self.get("/health").await?)
    }

    /// First-run setup. The server accepts this only from the office PC itself.
    pub async fn setup(
        &self,
        id: &DeviceIdentity,
        req: &SetupRequest,
    ) -> Result<SetupOutcome, ClientError> {
        let pk = id.public_key_b64();
        let body = json!({
            "organisation_name": req.organisation_name,
            "server_name": req.server_name,
            "workspace": req.workspace,
            "owner": {
                "login_id": req.owner_login_id,
                "display_name": req.owner_display_name,
                "password": req.owner_password,
                "email": req.owner_email,
                "mobile": req.owner_mobile,
            },
            "device": device_info(id, &req.device_name),
            "signature": id.sign(&messages::pair(messages::SETUP_CODE, &pk)),
        });
        Self::decode(self.post("/setup", &body).await?)
    }

    /// Ask to attach this PC with a pairing code. The Owner must still approve it.
    pub async fn pair(
        &self,
        id: &DeviceIdentity,
        code: &str,
        device_name: &str,
    ) -> Result<PairOutcome, ClientError> {
        let code: String = code
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_uppercase();
        // The server signs over the code as shown on screen: two groups of five.
        let code = if code.len() == 10 {
            format!("{}-{}", &code[..5], &code[5..])
        } else {
            code
        };
        let body = json!({
            "code": code,
            "device": device_info(id, device_name),
            "signature": id.sign(&messages::pair(&code, &id.public_key_b64())),
        });
        Self::decode(self.post("/pair", &body).await?)
    }

    /// Sign in. On success the session token is kept in this client.
    pub async fn login(
        &mut self,
        id: &DeviceIdentity,
        device_id: &str,
        login_id: &str,
        password: &str,
        app_code: Option<&str>,
    ) -> Result<LoginOutcome, ClientError> {
        let ch = self.get("/auth/challenge").await?;
        let nonce = ch["nonce"]
            .as_str()
            .ok_or_else(|| ClientError::Decode("no challenge".into()))?
            .to_string();
        let body = json!({
            "login_id": login_id,
            "password": password,
            "device_id": device_id,
            "nonce": nonce,
            "signature": id.sign(&messages::login(&nonce)),
            "app_code": app_code.map(|c| c.trim().replace(' ', "")),
        });
        let out: LoginOutcome = Self::decode(self.post("/auth/login", &body).await?)?;
        self.token = Some(out.token.clone());
        Ok(out)
    }

    pub async fn logout(&mut self) -> Result<(), ClientError> {
        if self.token.is_none() {
            return Err(ClientError::NotSignedIn);
        }
        let r = self.post("/auth/logout", &json!({})).await;
        self.token = None;
        r.map(|_| ())
    }
}
