//! The connector's main loop: for each linked business, report in, sync when the server says a
//! sync is due, and wait for the next order. Survives the Tally PC losing the internet, Tally
//! being closed, and the server restarting; it just tries again.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::watch;
use vk_tally::TallyClient;
use vk_tally::wire::{Hello, LinkRequest, OpenCompany, TallyState};

use crate::config::{self, Config, TallyAddress};
use crate::server::{Server, ServerError};
use crate::sync;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Default)]
pub struct LinkStatus {
    pub workspace_id: String,
    pub workspace_name: String,
    pub server: String,
    /// "starting", "idle", "syncing", "pushing", "offline", "unlinked", "error".
    pub state: String,
    pub company: Option<String>,
    pub last_sync_at: Option<i64>,
    pub last_outcome: Option<sync::Outcome>,
    pub last_error: Option<String>,
    pub last_contact_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Status {
    pub version: String,
    pub pc_name: String,
    pub tally_address: TallyAddress,
    /// The address the link form starts with.
    pub server_address: String,
    pub tally: TallyState,
    pub links: Vec<LinkStatus>,
    pub update: Option<String>,
}

pub struct Shared {
    pub store: config::Store,
    pub status: Mutex<Status>,
    /// Bumped whenever the settings change, so the loops restart with the new settings.
    pub reload: watch::Sender<u64>,
    /// Release key for updates (None = updates switched off in this build).
    pub release_key: Option<[u8; 32]>,
    /// Set after an update was installed: the program should exit so Windows restarts it.
    pub restart: watch::Sender<bool>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn pc_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Tally PC".into())
}

pub fn os_name() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Shared {
    pub fn new(store: config::Store, release_key: Option<[u8; 32]>) -> Arc<Self> {
        Arc::new(Self {
            store,
            status: Mutex::new(Status {
                version: VERSION.into(),
                pc_name: pc_name(),
                ..Default::default()
            }),
            reload: watch::Sender::new(0),
            release_key,
            restart: watch::Sender::new(false),
        })
    }

    fn set_link(&self, ws: &str, f: impl FnOnce(&mut LinkStatus)) {
        let mut st = self.status.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(l) = st.links.iter_mut().find(|l| l.workspace_id == ws) {
            f(l);
        }
    }

    pub fn snapshot(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Link this PC to a business with the one-time code from the web app.
    pub async fn link(&self, server: &str, code: &str) -> Result<String, String> {
        let name = self.link_quietly(server, code).await?;
        self.reload.send_modify(|v| *v += 1);
        Ok(name)
    }

    /// Link and save, without restarting the running links (the caller restarts them once).
    async fn link_quietly(&self, server: &str, code: &str) -> Result<String, String> {
        let srv = Server::new(server).map_err(|e| e.to_string())?;
        let reply = srv
            .link(&LinkRequest {
                code: code.trim().to_string(),
                pc_name: pc_name(),
                version: VERSION.into(),
                os: os_name(),
            })
            .await
            .map_err(|e| e.to_string())?;
        let mut cfg = self.store.load().map_err(|e| e.to_string())?;
        cfg.links.retain(|l| l.workspace_id != reply.workspace_id);
        cfg.server_address = Some(srv.base().to_string());
        cfg.links.push(config::Link {
            server: srv.base().to_string(),
            connector_id: reply.connector_id,
            secret_protected: self
                .store
                .protect_secret(&reply.secret)
                .map_err(|e| e.to_string())?,
            workspace_id: reply.workspace_id,
            workspace_name: reply.workspace_name.clone(),
        });
        self.store.save(&cfg).map_err(|e| e.to_string())?;
        Ok(reply.workspace_name)
    }

    /// Change the Vahikosha address the link form starts with.
    pub fn set_address(&self, address: &str) -> Result<String, String> {
        let a = config::normalise_address(address)?;
        let mut cfg = self.store.load().map_err(|e| e.to_string())?;
        cfg.server_address = Some(a.clone());
        self.store.save(&cfg).map_err(|e| e.to_string())?;
        self.reload.send_modify(|v| *v += 1);
        Ok(a)
    }

    /// Forget a business on this PC (the web app can also unlink it from the other side).
    pub fn forget(&self, ws: &str) -> Result<(), String> {
        let mut cfg = self.store.load().map_err(|e| e.to_string())?;
        cfg.links.retain(|l| l.workspace_id != ws);
        self.store.save(&cfg).map_err(|e| e.to_string())?;
        self.reload.send_modify(|v| *v += 1);
        Ok(())
    }

    pub fn set_tally(&self, addr: TallyAddress) -> Result<(), String> {
        if TallyClient::new(&addr.host, addr.port, Duration::from_secs(5)).is_err()
            || addr.port == 0
        {
            return Err(
                "enter the name or IP address of the PC running Tally, and its port".into(),
            );
        }
        let mut cfg = self.store.load().map_err(|e| e.to_string())?;
        cfg.tally = addr;
        self.store.save(&cfg).map_err(|e| e.to_string())?;
        self.reload.send_modify(|v| *v += 1);
        Ok(())
    }
}

/// Ask Tally on this PC which product answers and which companies are open.
pub async fn probe(addr: &TallyAddress) -> TallyState {
    let client = match TallyClient::new(&addr.host, addr.port, Duration::from_secs(20)) {
        Ok(c) => c,
        Err(e) => {
            return TallyState {
                error_code: Some(e.code().into()),
                error: Some(e.to_string()),
                ..Default::default()
            };
        }
    };
    let product = match client.ping().await {
        Ok(p) => p,
        Err(e) => {
            return TallyState {
                error_code: Some(e.code().into()),
                error: Some(e.to_string()),
                ..Default::default()
            };
        }
    };
    match client.companies().await {
        Ok(list) => TallyState {
            reachable: true,
            product: Some(product.code().into()),
            companies: list
                .into_iter()
                .map(|c| OpenCompany {
                    name: c.name,
                    guid: c.guid,
                    books_from: c.books_from,
                    last_voucher_date: c.last_voucher_date,
                })
                .collect(),
            error_code: None,
            error: None,
        },
        Err(e) => TallyState {
            reachable: true,
            product: Some(product.code().into()),
            error_code: Some(e.code().into()),
            error: Some(e.to_string()),
            ..Default::default()
        },
    }
}

/// Run every linked business until the settings change, then start again with the new ones.
pub async fn run(shared: Arc<Shared>) {
    let mut reload = shared.reload.subscribe();
    loop {
        let cfg: Config = match shared.store.load() {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, "cannot read the connector settings");
                Config::default()
            }
        };
        {
            let mut st = shared.status.lock().unwrap_or_else(|p| p.into_inner());
            st.tally_address = cfg.tally.clone();
            st.server_address = cfg.server_address();
            st.links = cfg
                .links
                .iter()
                .map(|l| LinkStatus {
                    workspace_id: l.workspace_id.clone(),
                    workspace_name: l.workspace_name.clone(),
                    server: l.server.clone(),
                    state: "starting".into(),
                    ..Default::default()
                })
                .collect();
        }
        let mut tasks = tokio::task::JoinSet::new();
        // Tally answers one request at a time: businesses on this PC take turns.
        let tally_lock = Arc::new(tokio::sync::Mutex::new(()));
        for l in cfg.links.clone() {
            tasks.spawn(link_loop(
                shared.clone(),
                cfg.tally.clone(),
                l,
                tally_lock.clone(),
            ));
        }
        if cfg.links.is_empty() {
            // Keep Tally's state fresh on the status page even before linking.
            let s2 = shared.clone();
            let addr = cfg.tally.clone();
            tasks.spawn(async move {
                loop {
                    let ts = probe(&addr).await;
                    s2.status.lock().unwrap_or_else(|p| p.into_inner()).tally = ts;
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            });
        }
        let _ = reload.changed().await;
        tasks.shutdown().await;
    }
}

async fn link_loop(
    shared: Arc<Shared>,
    addr: TallyAddress,
    link: config::Link,
    tally_lock: Arc<tokio::sync::Mutex<()>>,
) {
    let ws = link.workspace_id.clone();
    let secret = match shared.store.secret(&link) {
        Ok(s) => s,
        Err(e) => {
            shared.set_link(&ws, |l| {
                l.state = "error".into();
                l.last_error = Some(format!("{e}; link this PC again with a new code"));
            });
            return;
        }
    };
    let server = match Server::new(&link.server) {
        Ok(s) => s.with_credentials(&link.connector_id, &secret),
        Err(e) => {
            shared.set_link(&ws, |l| {
                l.state = "error".into();
                l.last_error = Some(e.to_string());
            });
            return;
        }
    };
    let tally = TallyClient::new(&addr.host, addr.port, sync::REQUEST_TIMEOUT).ok();
    let mut backoff = Duration::from_secs(5);
    let mut not_before = Instant::now();
    loop {
        let ts = {
            let _g = tally_lock.lock().await;
            probe(&addr).await
        };
        shared
            .status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tally = ts.clone();
        let hello = Hello {
            version: VERSION.into(),
            os: os_name(),
            pc_name: pc_name(),
            tally: ts.clone(),
        };
        let orders = match server.hello(&hello).await {
            Ok(o) => {
                backoff = Duration::from_secs(5);
                o
            }
            Err(e) if e.is_unlinked() => {
                tracing::warn!(business = %link.workspace_name, "unlinked in Vahikosha; forgetting this link");
                shared.set_link(&ws, |l| {
                    l.state = "unlinked".into();
                    l.last_error = Some(e.to_string());
                });
                let mut cfg = shared.store.load().unwrap_or_default();
                cfg.links.retain(|l| l.connector_id != link.connector_id);
                let _ = shared.store.save(&cfg);
                return;
            }
            Err(e) => {
                shared.set_link(&ws, |l| {
                    l.state = "offline".into();
                    l.last_error = Some(e.to_string());
                });
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(120));
                continue;
            }
        };
        shared.set_link(&ws, |l| {
            l.last_contact_at = Some(now_ms());
            l.company = orders.company.as_ref().map(|c| c.name.clone());
            if l.state == "offline" || l.state == "starting" {
                l.state = "idle".into();
                l.last_error = None;
            }
        });
        if let Some(offer) = orders.update.clone() {
            crate::update::consider(&shared, &server, offer).await;
        }
        // The Owner ticked more Tally companies: link this PC to their businesses too, then
        // restart every link once so the new ones start syncing.
        if !orders.join.is_empty() {
            let mut joined = 0;
            for j in &orders.join {
                match shared.link_quietly(&link.server, &j.code).await {
                    Ok(name) => {
                        tracing::info!(business = %name, "joined a business ticked in Vahikosha");
                        joined += 1;
                    }
                    Err(e) => {
                        tracing::warn!(business = %j.workspace_name, error = %e, "could not join a business")
                    }
                }
            }
            if joined > 0 {
                shared.reload.send_modify(|v| *v += 1);
                return;
            }
        }

        let mut idle = true;
        if orders.sync_due && orders.company.is_some() && Instant::now() >= not_before {
            if let (true, Some(t)) = (ts.reachable, tally.as_ref()) {
                idle = false;
                shared.set_link(&ws, |l| l.state = "syncing".into());
                let res = {
                    let _g = tally_lock.lock().await;
                    sync::run(t, &server, &orders).await
                };
                match res {
                    Ok(out) => shared.set_link(&ws, |l| {
                        l.state = "idle".into();
                        l.last_sync_at = Some(now_ms());
                        l.last_outcome = Some(out);
                        l.last_error = None;
                    }),
                    Err(e) => {
                        tracing::warn!(error = %e, "sync failed");
                        shared.set_link(&ws, |l| {
                            l.state = "error".into();
                            l.last_error = Some(e.to_string());
                        });
                        not_before = Instant::now() + Duration::from_secs(30);
                    }
                }
            } else {
                shared.set_link(&ws, |l| {
                    l.state = "error".into();
                    l.last_error = ts.error.clone();
                });
                not_before = Instant::now() + Duration::from_secs(30);
            }
        }
        if orders.pushes_waiting
            && let (true, Some(t)) = (ts.reachable, tally.as_ref())
        {
            idle = false;
            shared.set_link(&ws, |l| l.state = "pushing".into());
            let _g = tally_lock.lock().await;
            if let Err(e) = crate::push::run(t, &server).await {
                shared.set_link(&ws, |l| l.last_error = Some(e.to_string()));
            }
            shared.set_link(&ws, |l| {
                if l.state == "pushing" {
                    l.state = "idle".into()
                }
            });
        }
        if !idle {
            continue;
        }
        if orders.sync_due || orders.pushes_waiting {
            // Due but not possible now (Tally closed, or just failed): look again shortly.
            tokio::time::sleep(Duration::from_secs(15)).await;
            continue;
        }
        // Nothing to do: wait for an order (returns at once when someone presses Sync now).
        match server.wait().await {
            Ok(_) => {}
            Err(ServerError::Refused { .. }) => {}
            Err(_) => tokio::time::sleep(Duration::from_secs(5)).await,
        }
    }
}
