//! Vahikosha relay.
//!
//! Phones outside the office cannot reach the office PC directly (no fixed address, no open
//! port). The office server keeps one outgoing connection to this relay. When a phone connects
//! here, the relay asks that office to open a second outgoing connection and joins the two.
//!
//! The relay never sees business data. The phone's TLS session runs end to end with the office
//! server: the phone pins the office certificate and shows its own device certificate, issued by
//! the office. The relay only reads the server name in the phone's first TLS message to find the
//! office, then forwards bytes.
//!
//! Office side (port for offices, TLS 1.3, the office proves its certificate's key):
//!   office -> relay  `VKRELAY/1 CONTROL\n`            relay -> office  `OK <route>\n`
//!   relay  -> office `OPEN <token>\n` | `PING\n`      office -> relay  `PONG\n`
//!   office -> relay  `VKRELAY/1 DATA <token>\n` on a new connection, then raw bytes.
//! `<route>` is the first 32 hex characters of the SHA-256 of the office certificate, so an office
//! can only ever receive phones that asked for its own certificate.
//! Phone side: a plain TCP port. The phone's TLS server name is `<route>.<phone domain>`.

pub mod sni;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime, pem::PemObject};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::time::timeout;

pub type OfficeStream = tokio_rustls::server::TlsStream<TcpStream>;

#[derive(Clone, Debug)]
pub struct Limits {
    /// Time a phone has to send its first TLS message.
    pub hello_timeout: Duration,
    /// Time the office has to answer an OPEN with a data connection.
    pub open_timeout: Duration,
    /// A joined connection with no bytes either way for this long is closed.
    pub idle_timeout: Duration,
    /// No joined connection lives longer than this.
    pub max_life: Duration,
    /// Joined connections at once for one office.
    pub per_office_tunnels: usize,
    /// Connections at once from one internet address.
    pub per_ip_live: usize,
    /// New connections from one address within `rate_window`.
    pub per_ip_new: u32,
    pub rate_window: Duration,
    /// Offices connected at once.
    pub max_offices: usize,
    pub ping_every: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            hello_timeout: Duration::from_secs(5),
            open_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(300),
            max_life: Duration::from_secs(12 * 3600),
            per_office_tunnels: 64,
            per_ip_live: 32,
            per_ip_new: 60,
            rate_window: Duration::from_secs(10),
            max_offices: 10_000,
            ping_every: Duration::from_secs(25),
        }
    }
}

pub struct RelayConfig {
    /// Phones ask for `<route>.<phone_domain>`.
    pub phone_domain: String,
    /// TLS for the office port (the relay's own certificate; offices must show theirs).
    pub office_tls: Arc<rustls::ServerConfig>,
    pub limits: Limits,
}

struct Office {
    tx: mpsc::Sender<String>,
    generation: u64,
    tunnels: Arc<Semaphore>,
}

struct Pending {
    route: String,
    tx: oneshot::Sender<OfficeStream>,
}

#[derive(Default)]
struct IpUse {
    live: usize,
    window_start: Option<Instant>,
    new_in_window: u32,
}

struct Shared {
    cfg: RelayConfig,
    offices: Mutex<HashMap<String, Office>>,
    pending: Mutex<HashMap<String, Pending>>,
    /// Phones and offices are counted apart: one office opens many data connections.
    phone_ips: Mutex<HashMap<IpAddr, IpUse>>,
    office_ips: Mutex<HashMap<IpAddr, IpUse>>,
    generation: AtomicU64,
}

#[derive(Clone)]
pub struct Relay(Arc<Shared>);

/// Releases an address's live-connection slot when the connection ends.
struct IpSlot(Arc<Shared>, IpAddr, bool);
impl Drop for IpSlot {
    fn drop(&mut self) {
        let map = if self.2 {
            &self.0.office_ips
        } else {
            &self.0.phone_ips
        };
        let mut ips = map.lock().unwrap();
        if let Some(u) = ips.get_mut(&self.1) {
            u.live = u.live.saturating_sub(1);
        }
    }
}

impl Relay {
    pub fn new(cfg: RelayConfig) -> Self {
        Relay(Arc::new(Shared {
            cfg,
            offices: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            phone_ips: Mutex::new(HashMap::new()),
            office_ips: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(1),
        }))
    }

    /// Offices connected now.
    pub fn office_count(&self) -> usize {
        self.0.offices.lock().unwrap().len()
    }

    pub fn is_connected(&self, route: &str) -> bool {
        self.0.offices.lock().unwrap().contains_key(route)
    }

    pub async fn serve_phones(&self, listener: TcpListener) {
        loop {
            let Ok((sock, peer)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(why) = me.phone(sock, peer).await {
                    tracing::debug!(%peer, why, "phone connection closed");
                }
            });
        }
    }

    pub async fn serve_offices(&self, listener: TcpListener) {
        let acceptor = tokio_rustls::TlsAcceptor::from(self.0.cfg.office_tls.clone());
        loop {
            let Ok((sock, peer)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let me = self.clone();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Err(why) = me.office(acceptor, sock, peer).await {
                    tracing::debug!(%peer, why, "office connection closed");
                }
            });
        }
    }

    /// Drop every office connection (they reconnect by themselves). Used when stopping.
    pub fn close_all(&self) {
        self.0.offices.lock().unwrap().clear();
    }

    fn admit(&self, ip: IpAddr, office: bool) -> Result<IpSlot, &'static str> {
        let l = &self.0.cfg.limits;
        // An office opens one data connection per phone, so its address may hold more.
        let (live_max, new_max) = if office {
            (
                l.per_office_tunnels * 2 + 8,
                l.per_ip_new.max(l.per_office_tunnels as u32 * 4),
            )
        } else {
            (l.per_ip_live, l.per_ip_new)
        };
        let map = if office {
            &self.0.office_ips
        } else {
            &self.0.phone_ips
        };
        let mut ips = map.lock().unwrap();
        if ips.len() > 50_000 {
            let now = Instant::now();
            ips.retain(|_, u| {
                u.live > 0 || u.window_start.is_some_and(|t| now - t < l.rate_window)
            });
        }
        let u = ips.entry(ip).or_default();
        let now = Instant::now();
        if u.window_start.is_none_or(|t| now - t >= l.rate_window) {
            u.window_start = Some(now);
            u.new_in_window = 0;
        }
        if u.live >= live_max {
            return Err("too many connections from this address");
        }
        if u.new_in_window >= new_max {
            return Err("too many new connections from this address");
        }
        u.live += 1;
        u.new_in_window += 1;
        Ok(IpSlot(self.0.clone(), ip, office))
    }

    async fn phone(&self, mut sock: TcpStream, peer: SocketAddr) -> Result<(), &'static str> {
        let _slot = self.admit(peer.ip(), false)?;
        let l = self.0.cfg.limits.clone();
        let _ = sock.set_nodelay(true);
        // Read the ClientHello (and nothing we cannot hold).
        let mut buf = Vec::with_capacity(2048);
        let sni = timeout(l.hello_timeout, async {
            let mut chunk = [0u8; 2048];
            loop {
                match sni::parse(&buf) {
                    sni::Hello::Done { sni, .. } => return Ok(sni),
                    sni::Hello::Bad(e) => return Err(e),
                    sni::Hello::Partial => {}
                }
                if buf.len() > sni::MAX_HELLO + 1024 {
                    return Err("ClientHello too large");
                }
                let n = sock.read(&mut chunk).await.map_err(|_| "read failed")?;
                if n == 0 {
                    return Err("closed before the ClientHello");
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        })
        .await
        .map_err(|_| "no ClientHello in time")??;
        let sni = sni.ok_or("no server name")?;
        let route = sni::route_of(&sni, &self.0.cfg.phone_domain)
            .ok_or("server name is not an office route")?;

        let (tx, tunnels) = {
            let offices = self.0.offices.lock().unwrap();
            let o = offices.get(&route).ok_or("office is not connected")?;
            (o.tx.clone(), o.tunnels.clone())
        };
        let _permit: OwnedSemaphorePermit = tunnels
            .try_acquire_owned()
            .map_err(|_| "office has too many connections")?;
        let token = random_token();
        let (otx, orx) = oneshot::channel();
        self.0.pending.lock().unwrap().insert(
            token.clone(),
            Pending {
                route: route.clone(),
                tx: otx,
            },
        );
        if tx.try_send(format!("OPEN {token}\n")).is_err() {
            self.0.pending.lock().unwrap().remove(&token);
            return Err("office is not answering");
        }
        let office = match timeout(l.open_timeout, orx).await {
            Ok(Ok(s)) => s,
            _ => {
                self.0.pending.lock().unwrap().remove(&token);
                return Err("office did not open a data connection in time");
            }
        };
        let mut office = office;
        office
            .write_all(&buf)
            .await
            .map_err(|_| "office write failed")?;
        office.flush().await.map_err(|_| "office write failed")?;
        tracing::info!(route = %route, "phone joined to office");
        splice(sock, office, l.idle_timeout, l.max_life).await;
        Ok(())
    }

    async fn office(
        &self,
        acceptor: tokio_rustls::TlsAcceptor,
        sock: TcpStream,
        peer: SocketAddr,
    ) -> Result<(), &'static str> {
        let _slot = self.admit(peer.ip(), true)?;
        let _ = sock.set_nodelay(true);
        let mut tls = timeout(Duration::from_secs(10), acceptor.accept(sock))
            .await
            .map_err(|_| "office TLS took too long")?
            .map_err(|_| "office TLS failed")?;
        let route = {
            let (_, conn) = tls.get_ref();
            let cert = conn
                .peer_certificates()
                .and_then(|c| c.first())
                .ok_or("no office certificate")?;
            route_for_cert(cert.as_ref())
        };
        let line = timeout(Duration::from_secs(10), read_line(&mut tls))
            .await
            .map_err(|_| "no request line in time")??;
        if line == "VKRELAY/1 CONTROL" {
            return self.control(route, tls).await;
        }
        if let Some(token) = line.strip_prefix("VKRELAY/1 DATA ") {
            let p = self
                .0
                .pending
                .lock()
                .unwrap()
                .remove(token)
                .ok_or("unknown or expired token")?;
            if p.route != route {
                // A different office tried to take this phone: refuse and drop the phone too.
                tracing::warn!(route = %route, "data connection for another office's token");
                return Err("token belongs to another office");
            }
            let _ = p.tx.send(tls);
            return Ok(());
        }
        Err("unknown request line")
    }

    async fn control(&self, route: String, tls: OfficeStream) -> Result<(), &'static str> {
        let l = self.0.cfg.limits.clone();
        let generation = self.0.generation.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel::<String>(256);
        {
            let mut offices = self.0.offices.lock().unwrap();
            if !offices.contains_key(&route) && offices.len() >= l.max_offices {
                return Err("relay is full");
            }
            // A newer connection from the same office replaces the old one (after a network change).
            offices.insert(
                route.clone(),
                Office {
                    tx,
                    generation,
                    tunnels: Arc::new(Semaphore::new(l.per_office_tunnels)),
                },
            );
        }
        tracing::info!(route = %route, "office connected");
        let (mut rd, mut wr) = tokio::io::split(tls);
        let result: Result<(), &'static str> = async {
            wr.write_all(format!("OK {route}\n").as_bytes())
                .await
                .map_err(|_| "write failed")?;
            wr.flush().await.map_err(|_| "write failed")?;
            let mut ping = tokio::time::interval(l.ping_every);
            ping.tick().await;
            let mut last_pong = Instant::now();
            let (ltx, mut lrx) = mpsc::channel::<Result<String, &'static str>>(8);
            let reader = tokio::spawn(async move {
                loop {
                    let r = read_line(&mut rd).await;
                    let stop = r.is_err();
                    if ltx.send(r).await.is_err() || stop {
                        break;
                    }
                }
            });
            let out = loop {
                tokio::select! {
                    msg = rx.recv() => {
                        let Some(m) = msg else { break Err("replaced") };
                        if wr.write_all(m.as_bytes()).await.is_err() || wr.flush().await.is_err() {
                            break Err("write failed");
                        }
                    }
                    _ = ping.tick() => {
                        if last_pong.elapsed() > l.ping_every * 3 {
                            break Err("office stopped answering");
                        }
                        if wr.write_all(b"PING\n").await.is_err() || wr.flush().await.is_err() {
                            break Err("write failed");
                        }
                    }
                    line = lrx.recv() => match line {
                        Some(Ok(s)) if s == "PONG" => last_pong = Instant::now(),
                        Some(Ok(_)) => break Err("unexpected line from office"),
                        _ => break Err("office closed the connection"),
                    }
                }
            };
            reader.abort();
            out
        }
        .await;
        let mut offices = self.0.offices.lock().unwrap();
        if offices
            .get(&route)
            .is_some_and(|o| o.generation == generation)
        {
            offices.remove(&route);
        }
        tracing::info!(route = %route, "office disconnected");
        result
    }
}

/// The route id an office gets: first 32 hex characters of SHA-256 over its certificate.
pub fn route_for_cert(der: &[u8]) -> String {
    hex::encode(Sha256::digest(der))[..32].to_string()
}

fn random_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 18];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// Read one `\n`-ended line of at most 128 bytes, byte by byte, so nothing after it is consumed.
pub async fn read_line<R: AsyncRead + Unpin>(r: &mut R) -> Result<String, &'static str> {
    let mut out = Vec::with_capacity(64);
    loop {
        let b = r.read_u8().await.map_err(|_| "closed")?;
        if b == b'\n' {
            break;
        }
        if out.len() >= 128 {
            return Err("line too long");
        }
        out.push(b);
    }
    String::from_utf8(out).map_err(|_| "line is not text")
}

/// Join two connections until both sides finish, nothing moves for `idle`, or `max_life` passes.
pub async fn splice<A, B>(a: A, b: B, idle: Duration, max_life: Duration)
where
    A: AsyncRead + AsyncWrite + Send + 'static,
    B: AsyncRead + AsyncWrite + Send + 'static,
{
    let start = Instant::now();
    let last = Arc::new(AtomicU64::new(0));
    let (ar, aw) = tokio::io::split(a);
    let (br, bw) = tokio::io::split(b);
    let pumps = async {
        tokio::join!(
            pump(ar, bw, last.clone(), start),
            pump(br, aw, last.clone(), start)
        );
    };
    let watchdog = async {
        let step = (idle / 4).max(Duration::from_millis(50));
        loop {
            tokio::time::sleep(step).await;
            let quiet = start
                .elapsed()
                .saturating_sub(Duration::from_millis(last.load(Ordering::Relaxed)));
            if quiet >= idle || start.elapsed() >= max_life {
                break;
            }
        }
    };
    tokio::select! {
        _ = pumps => {}
        _ = watchdog => {}
    }
}

async fn pump<R, W>(mut r: R, mut w: W, last: Arc<AtomicU64>, start: Instant)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if w.write_all(&buf[..n]).await.is_err() {
            break;
        }
        last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    let _ = w.shutdown().await;
}

// ---------- certificates ----------

/// Accepts any office certificate, but rustls still checks that the office holds its key
/// (the handshake signature). The route id is derived from the certificate, so this is safe.
#[derive(Debug)]
struct OfficeCertKey(Arc<CryptoProvider>);

impl ClientCertVerifier for OfficeCertKey {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _end: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// TLS settings for the office port, from the relay's certificate and key (PEM).
pub fn office_port_tls(cert_pem: &str, key_pem: &str) -> Result<Arc<rustls::ServerConfig>, String> {
    let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(|e| e.to_string())?;
    let p = provider();
    let cfg = rustls::ServerConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_client_cert_verifier(Arc::new(OfficeCertKey(p)))
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(cfg))
}

pub struct RelayCerts {
    /// Give this to office servers: they trust only relays it signed.
    pub ca_pem: String,
    pub cert_pem: String,
    pub key_pem: String,
}

/// A private certificate authority for the relay, and the relay's certificate for `host`.
pub fn make_certs(host: &str) -> Result<RelayCerts, String> {
    let e = |e: rcgen::Error| e.to_string();
    let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(e)?;
    let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).map_err(e)?;
    ca.distinguished_name
        .push(rcgen::DnType::CommonName, "Vahikosha Relay CA");
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    ca.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    ca.not_before = rcgen::date_time_ymd(2024, 1, 1);
    ca.not_after = rcgen::date_time_ymd(2045, 1, 1);
    let ca_cert = ca.self_signed(&ca_key).map_err(e)?;
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(e)?;
    let mut p = rcgen::CertificateParams::new(vec![host.to_string()]).map_err(e)?;
    p.distinguished_name.push(rcgen::DnType::CommonName, host);
    p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    p.not_before = rcgen::date_time_ymd(2024, 1, 1);
    p.not_after = rcgen::date_time_ymd(2040, 1, 1);
    let cert = p.signed_by(&key, &ca_cert, &ca_key).map_err(e)?;
    Ok(RelayCerts {
        ca_pem: ca_cert.pem(),
        cert_pem: cert.pem(),
        key_pem: key.serialize_pem(),
    })
}
