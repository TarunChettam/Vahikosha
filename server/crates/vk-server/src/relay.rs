//! Reaching the office from outside, through the Vahikosha relay.
//!
//! The office server keeps one outgoing TLS connection to the relay (no port is opened on the
//! office router). When a phone connects to the relay, the relay sends `OPEN <token>`; the office
//! opens a second outgoing connection for it, and the phone's own TLS session runs inside it,
//! end to end with this server. The relay sees only encrypted bytes.
//!
//! Connections that arrive this way are stricter than the office Wi-Fi:
//! * the phone must show a device certificate issued by this office (see `devca`), still valid,
//!   not revoked, for a device that is still approved; checked before any request is read;
//! * every signed-in request must use a session of that same device;
//! * first-run setup and pairing are refused (a new phone pairs on the office Wi-Fi).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::error::ApiError;
use crate::state::AppState;
use crate::tls::ServerCert;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelaySettings {
    pub enabled: bool,
    /// Where the office connects, e.g. "relay.vahikosha.in:7443".
    pub office_address: String,
    /// The name in the relay's certificate, e.g. "relay.vahikosha.in".
    pub server_name: String,
    /// Phones connect to `<route>.<phone_host>:<phone_port>`.
    pub phone_host: String,
    pub phone_port: u16,
    /// The relay's certificate authority (PEM). The office trusts only relays it signed.
    pub ca_pem: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RelayStatus {
    /// off, connecting, connected, error
    pub state: &'static str,
    pub route: Option<String>,
    pub connected_since: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub phones_joined: u64,
    pub phones_refused: u64,
}

/// Which device a relayed connection belongs to (put on every request that came through it).
#[derive(Clone, Debug)]
pub struct RelayPeer {
    pub device_id: String,
}

fn settings_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("relay.json")
}

pub fn load_settings(data_dir: &std::path::Path) -> Option<RelaySettings> {
    let text = std::fs::read_to_string(settings_path(data_dir)).ok()?;
    match serde_json::from_str(&text) {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::warn!(error = %e, "relay.json could not be read; outside access stays off");
            None
        }
    }
}

pub fn save_settings(data_dir: &std::path::Path, s: &RelaySettings) -> std::io::Result<()> {
    let tmp = data_dir.join("relay.json.new");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(s).expect("settings serialise"),
    )?;
    std::fs::rename(tmp, settings_path(data_dir))
}

/// The office's route id at the relay: the first 32 hex characters of its certificate's SHA-256.
pub fn route_id(cert_fingerprint: &str) -> String {
    cert_fingerprint[..32].to_ascii_lowercase()
}

/// Address phones use from outside, if the relay is set up and switched on.
pub fn phone_url(s: &RelaySettings, cert_fingerprint: &str) -> String {
    format!(
        "https://{}.{}:{}",
        route_id(cert_fingerprint),
        s.phone_host,
        s.phone_port
    )
}

fn is_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Check settings before saving them, so a mistake is reported to the person, not logged later.
pub fn validate(s: &RelaySettings) -> Result<(), String> {
    let (host, port) = s
        .office_address
        .rsplit_once(':')
        .ok_or("The relay address needs a port, like relay.vahikosha.in:7443.")?;
    if !is_host(host) && host.parse::<std::net::IpAddr>().is_err() {
        return Err("The relay address is not a valid address.".into());
    }
    port.parse::<u16>()
        .map_err(|_| "The relay port is not a number.")?;
    if !is_host(&s.server_name) {
        return Err("The relay certificate name is not a valid name.".into());
    }
    if !is_host(&s.phone_host) || s.phone_host.len() > 200 {
        return Err("The address phones use is not a valid address.".into());
    }
    if s.phone_port == 0 {
        return Err("Enter the phone port (usually 443).".into());
    }
    roots(&s.ca_pem)?;
    Ok(())
}

fn roots(ca_pem: &str) -> Result<rustls::RootCertStore, String> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let mut roots = rustls::RootCertStore::empty();
    for c in CertificateDer::pem_slice_iter(ca_pem.as_bytes()) {
        roots
            .add(c.map_err(|_| "The relay security certificate is not readable. Paste the whole text again.")?)
            .map_err(|_| "The relay security certificate cannot be used. Ask Vahikosha Support for it again.")?;
    }
    if roots.is_empty() {
        return Err("Paste the relay security certificate. The text starts with -----BEGIN CERTIFICATE-----.".into());
    }
    Ok(roots)
}

fn client_tls(s: &RelaySettings, cert: &ServerCert) -> Result<Arc<rustls::ClientConfig>, String> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let certs = CertificateDer::pem_slice_iter(cert.cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let key = PrivateKeyDer::from_pem_slice(cert.key_pem.as_bytes()).map_err(|e| e.to_string())?;
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|e| e.to_string())?
    .with_root_certificates(roots(&s.ca_pem)?)
    .with_client_auth_cert(certs, key)
    .map_err(|e| e.to_string())?;
    Ok(Arc::new(cfg))
}

fn set_status(state: &AppState, f: impl FnOnce(&mut RelayStatus)) {
    f(&mut state.0.relay_status.lock().unwrap());
}

/// Refuse what must never come in from outside.
async fn guard(req: Request, next: Next) -> Response {
    let p = req.uri().path();
    if p == "/api/v1/setup" || p == "/api/v1/pair" {
        return ApiError::Denied(
            "office_wifi_only",
            "this can only be done on the office Wi-Fi".into(),
        )
        .into_response();
    }
    next.run(req).await
}

/// Keep the office connected to the relay while the settings say so. Runs for the server's life.
pub fn spawn(state: AppState, cert: Arc<ServerCert>, app: Router) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let relayed = app.layer(axum::middleware::from_fn(guard));
        let mut rx = state.0.relay_settings.subscribe();
        let mut backoff = Duration::from_secs(1);
        loop {
            let settings = rx.borrow_and_update().clone();
            let Some(s) = settings.filter(|s| s.enabled) else {
                set_status(&state, |st| {
                    st.state = "off";
                    st.route = None;
                    st.connected_since = None;
                });
                if rx.changed().await.is_err() {
                    return;
                }
                continue;
            };
            set_status(&state, |st| st.state = "connecting");
            let run = run_control(&state, &s, &cert, &relayed);
            let outcome = tokio::select! {
                r = run => Some(r),
                c = rx.changed() => { if c.is_err() { return; } None }
            };
            match outcome {
                None => {
                    backoff = Duration::from_secs(1);
                    continue; // settings changed: reconnect with the new ones now
                }
                Some(Ok(())) => backoff = Duration::from_secs(1),
                Some(Err(e)) => {
                    tracing::warn!(error = %e, "relay connection ended");
                    set_status(&state, |st| {
                        st.state = "error";
                        st.connected_since = None;
                        st.last_error = Some(e);
                        st.last_error_at = Some(vk_store::clock::now_ms());
                    });
                }
            }
            // Wait before trying again (1 s, doubling up to a minute, with jitter), unless the
            // settings change meanwhile.
            let jitter = Duration::from_millis(rand::random::<u64>() % 500);
            tokio::select! {
                _ = tokio::time::sleep(backoff + jitter) => {}
                c = rx.changed() => { if c.is_err() { return; } backoff = Duration::from_secs(1); continue; }
            }
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    })
}

async fn dial(
    s: &RelaySettings,
    tls: &Arc<rustls::ClientConfig>,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
    let tcp = timeout(
        Duration::from_secs(10),
        TcpStream::connect(&s.office_address),
    )
    .await
    .map_err(|_| "the relay did not answer in time".to_string())?
    .map_err(|e| format!("cannot reach the relay: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let name = rustls::pki_types::ServerName::try_from(s.server_name.clone())
        .map_err(|_| "bad relay name".to_string())?;
    timeout(
        Duration::from_secs(10),
        tokio_rustls::TlsConnector::from(tls.clone()).connect(name, tcp),
    )
    .await
    .map_err(|_| "the relay's security check took too long".to_string())?
    .map_err(|e| format!("the relay's security check failed: {e}"))
}

async fn run_control(
    state: &AppState,
    s: &RelaySettings,
    cert: &Arc<ServerCert>,
    relayed: &Router,
) -> Result<(), String> {
    let tls = client_tls(s, cert)?;
    let ca = state.0.device_ca().map_err(|e| e.to_string())?;
    let inner = tokio_rustls::TlsAcceptor::from(ca.relay_tls(cert).map_err(|e| e.to_string())?);
    let mut ctl = dial(s, &tls).await?;
    ctl.write_all(b"VKRELAY/1 CONTROL\n")
        .await
        .map_err(|e| e.to_string())?;
    ctl.flush().await.map_err(|e| e.to_string())?;
    let ok = timeout(Duration::from_secs(10), vk_relay::read_line(&mut ctl))
        .await
        .map_err(|_| "the relay did not confirm in time".to_string())??;
    let want = route_id(&cert.fingerprint);
    if ok != format!("OK {want}") {
        return Err(format!("the relay answered {ok:?}"));
    }
    tracing::info!(route = %want, "connected to the relay");
    set_status(state, |st| {
        st.state = "connected";
        st.route = Some(want.clone());
        st.connected_since = Some(vk_store::clock::now_ms());
        st.last_error = None;
    });
    loop {
        // The relay pings every 25 s; silence for 90 s means the connection is gone.
        let line = timeout(Duration::from_secs(90), vk_relay::read_line(&mut ctl))
            .await
            .map_err(|_| "the relay went quiet".to_string())?
            .map_err(|e| format!("relay connection lost ({e})"))?;
        if line == "PING" {
            ctl.write_all(b"PONG\n").await.map_err(|e| e.to_string())?;
            ctl.flush().await.map_err(|e| e.to_string())?;
        } else if let Some(token) = line.strip_prefix("OPEN ") {
            if token.len() > 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("the relay sent a bad request".into());
            }
            let (state, s, tls, inner, app, token) = (
                state.clone(),
                s.clone(),
                tls.clone(),
                inner.clone(),
                relayed.clone(),
                token.to_string(),
            );
            tokio::spawn(async move {
                if let Err(e) = serve_phone(&state, &s, &tls, inner, app, &token).await {
                    tracing::info!(reason = %e, "phone through the relay was refused");
                    set_status(&state, |st| st.phones_refused += 1);
                }
            });
        } else {
            return Err(format!("the relay sent {line:?}"));
        }
    }
}

async fn serve_phone(
    state: &AppState,
    s: &RelaySettings,
    tls: &Arc<rustls::ClientConfig>,
    inner: tokio_rustls::TlsAcceptor,
    app: Router,
    token: &str,
) -> Result<(), String> {
    let mut data = dial(s, tls).await?;
    data.write_all(format!("VKRELAY/1 DATA {token}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    data.flush().await.map_err(|e| e.to_string())?;
    // The phone's own TLS session, inside the relay connection. A phone without a device
    // certificate from this office fails here.
    let phone = timeout(Duration::from_secs(15), inner.accept(data))
        .await
        .map_err(|_| "the phone's security check took too long".to_string())?
        .map_err(|e| format!("the phone's security check failed: {e}"))?;
    let der = phone
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec())
        .ok_or("the phone showed no device certificate")?;
    let device = state
        .db(move |st| st.store.read(|c| crate::devca::device_for_cert(c, &der)))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("the device certificate is revoked, expired or not approved")?;
    set_status(state, |st| st.phones_joined += 1);
    let svc = app
        .layer(axum::Extension(RelayPeer { device_id: device }))
        // Requests from outside never look like they came from this PC.
        .layer(axum::Extension(ConnectInfo(SocketAddr::from((
            [0, 0, 0, 0],
            0,
        )))));
    let svc = hyper_util::service::TowerToHyperService::new(svc);
    hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new())
        .serve_connection(hyper_util::rt::TokioIo::new(phone), svc)
        .await
        .map_err(|e| format!("connection ended: {e}"))?;
    Ok(())
}
