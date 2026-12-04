//! Calls to the Vahikosha server. HTTPS only (plain HTTP is accepted for this PC itself, for
//! tests and development). Every call after linking carries the connector's own credentials.

use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use vk_tally::wire::*;

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("cannot reach the Vahikosha server: {0}")]
    Network(String),
    #[error("{message}")]
    Refused {
        status: u16,
        code: String,
        message: String,
    },
    #[error("the server address must start with https://")]
    NotHttps,
}

impl ServerError {
    pub fn code(&self) -> &str {
        match self {
            ServerError::Network(_) => "server_unreachable",
            ServerError::Refused { code, .. } => code,
            ServerError::NotHttps => "server_not_https",
        }
    }
    /// The server no longer knows this connector: stop using the link.
    pub fn is_unlinked(&self) -> bool {
        matches!(self, ServerError::Refused { code, .. } if code == "connector_unlinked")
    }
}

#[derive(Clone)]
pub struct Server {
    base: String,
    http: reqwest::Client,
    auth: Option<String>,
    /// The business the calls are for, when one PC link feeds several.
    business: Option<String>,
}

/// Check and tidy a server address the Owner typed.
pub fn normalise_base(url: &str) -> Result<String, ServerError> {
    let u = url.trim().trim_end_matches('/').to_string();
    let local = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| u.starts_with(p));
    if !(u.starts_with("https://") || local) {
        return Err(ServerError::NotHttps);
    }
    Ok(u)
}

fn client(timeout: Duration) -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .use_rustls_tls()
        .https_only(false)
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(15))
        .user_agent(concat!("vahikosha-connector/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

impl Server {
    pub fn new(base: &str) -> Result<Self, ServerError> {
        Ok(Self {
            base: normalise_base(base)?,
            // The wait call can hang for 25 seconds; uploads of big months take longer.
            http: client(Duration::from_secs(180)),
            auth: None,
            business: None,
        })
    }

    pub fn with_credentials(mut self, connector_id: &str, secret: &str) -> Self {
        self.auth = Some(format!("Connector {connector_id}.{secret}"));
        self
    }

    /// The same link, with every call naming this business.
    pub fn for_business(&self, workspace_id: &str) -> Self {
        let mut s = self.clone();
        s.business = Some(workspace_id.to_string());
        s
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ServerError> {
        let mut req = self
            .http
            .post(format!("{}/api/v1/connector{path}", self.base))
            .json(body);
        if let Some(a) = &self.auth {
            req = req.header(reqwest::header::AUTHORIZATION, a);
        }
        if let Some(b) = &self.business {
            req = req.header(vk_tally::wire::BUSINESS_HEADER, b);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ServerError::Network(plain(&e)))?;
        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ServerError::Network(plain(&e)))?;
        if !status.is_success() {
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
            return Err(ServerError::Refused {
                status: status.as_u16(),
                code: v["error"].as_str().unwrap_or("error").to_string(),
                message: v["message"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("the server answered {status}")),
            });
        }
        serde_json::from_slice(&bytes)
            .map_err(|e| ServerError::Network(format!("unexpected answer: {e}")))
    }

    pub async fn link(&self, req: &LinkRequest) -> Result<LinkReply, ServerError> {
        self.post("/link", req).await
    }
    pub async fn hello(&self, h: &Hello) -> Result<Orders, ServerError> {
        self.post("/hello", h).await
    }
    pub async fn wait(&self) -> Result<Orders, ServerError> {
        self.post("/wait", &serde_json::json!({})).await
    }
    pub async fn start_run(&self, r: &StartRun) -> Result<RunStarted, ServerError> {
        self.post("/runs", r).await
    }
    pub async fn rows(&self, run: &str, rows: &Rows) -> Result<serde_json::Value, ServerError> {
        self.post(&format!("/runs/{run}/rows"), rows).await
    }
    pub async fn present(&self, run: &str, p: &Present) -> Result<serde_json::Value, ServerError> {
        self.post(&format!("/runs/{run}/present"), p).await
    }
    pub async fn finish(&self, run: &str, f: &Finish) -> Result<serde_json::Value, ServerError> {
        self.post(&format!("/runs/{run}/finish"), f).await
    }
    pub async fn pushes(&self) -> Result<Vec<PushJob>, ServerError> {
        self.post("/pushes", &serde_json::json!({})).await
    }
    pub async fn push_sent(&self, id: &str) -> Result<serde_json::Value, ServerError> {
        self.post(&format!("/pushes/{id}/sent"), &serde_json::json!({}))
            .await
    }
    pub async fn push_result(
        &self,
        id: &str,
        r: &PushResult,
    ) -> Result<serde_json::Value, ServerError> {
        self.post(&format!("/pushes/{id}/result"), r).await
    }

    /// Download an update file (HTTPS only).
    pub async fn download(&self, url: &str) -> Result<Vec<u8>, ServerError> {
        if !url.starts_with("https://") && normalise_base(url).is_err() {
            return Err(ServerError::NotHttps);
        }
        let resp = client(Duration::from_secs(600))
            .get(url)
            .send()
            .await
            .map_err(|e| ServerError::Network(plain(&e)))?;
        if !resp.status().is_success() {
            return Err(ServerError::Network(format!(
                "download answered {}",
                resp.status()
            )));
        }
        Ok(resp
            .bytes()
            .await
            .map_err(|e| ServerError::Network(plain(&e)))?
            .to_vec())
    }
}

fn plain(e: &reqwest::Error) -> String {
    use std::error::Error;
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(x) = src {
        s = format!("{s}: {x}");
        src = x.source();
    }
    s
}
