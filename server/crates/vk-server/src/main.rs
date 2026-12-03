//! vahikosha-server
//!
//!   vahikosha-server online --data-dir DIR --web DIR [--listen 127.0.0.1:8480] [--dev]
//!       the online server: API and web app over plain HTTP on this machine only, behind the
//!       web proxy (Caddy) that holds the HTTPS certificate for app.vahikosha.in
//!   vahikosha-server setup-code [--data-dir DIR]    a new one-time code for first-run setup
//!   vahikosha-server make-key --out FILE            a new database key (for a systemd credential)
//!   vahikosha-server run [--data-dir DIR] [--dev]   office install: run in the foreground (console)
//!   vahikosha-server service                        entry point used by the Windows Service Manager
//!   vahikosha-server service --web DIR [--data-dir DIR] [--listen ADDR]
//!       the same, running the online server (installed by VahikoshaSetup.exe with "Host Vahikosha on this PC")
//!   vahikosha-server export-key --data-dir OLD [--key-file FILE] --out NEWDIR
//!       used by the Windows setup program when it moves an existing server into the service:
//!       checks the key opens OLD's database, then leaves a machine-protected copy in NEWDIR that
//!       the service takes over (and deletes) at its first start
//!
//! Office install
//! Listens on two ports:
//!   127.0.0.1:8470  plain HTTP, only reachable from this PC (the Windows app on the office PC, first-run setup)
//!   0.0.0.0:8471    HTTPS with the pinned server certificate, for other office PCs and phones

use std::net::SocketAddr;
use std::path::PathBuf;

use vk_server::{Config, api, default_data_dir, open_state};

use vk_server::net::{LAN_PORT, LOCAL_PORT};

struct Extra {
    key_file: Option<PathBuf>,
    from: Option<PathBuf>,
    web: Option<PathBuf>,
    listen: String,
    out: Option<PathBuf>,
}

fn parse_args() -> (String, Config, Extra) {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "run".into());
    let mut cfg = Config {
        data_dir: default_data_dir(),
        dev: false,
    };
    let mut from = None;
    let mut x = Extra {
        key_file: None,
        from: None,
        web: None,
        listen: "127.0.0.1:8480".into(),
        out: None,
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--web" => x.web = Some(PathBuf::from(args.next().expect("--web needs a folder"))),
            "--listen" => x.listen = args.next().expect("--listen needs an address"),
            "--key-file" => {
                x.key_file = Some(PathBuf::from(args.next().expect("--key-file needs a file")))
            }
            "--out" => x.out = Some(PathBuf::from(args.next().expect("--out needs a file"))),
            "--from" => {
                from = Some(PathBuf::from(
                    args.next().expect("--from needs a backup folder"),
                ))
            }
            "--data-dir" => {
                cfg.data_dir = PathBuf::from(args.next().expect("--data-dir needs a path"))
            }
            "--dev" => cfg.dev = true,
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    x.from = from;
    (cmd, cfg, x)
}

/// The online server: plain HTTP on this machine only; the web proxy in front holds HTTPS.
async fn serve_online(
    cfg: Config,
    web: Option<PathBuf>,
    listen: String,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> vk_server::anyhow_like::Result<()> {
    let (state, _cert) = open_state(&cfg)?;
    state
        .0
        .online
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let setup_done = {
        let s = state.clone();
        s.db(|i| {
            Ok(i.store.read(|c| {
                c.query_row("SELECT count(*) FROM organisation", [], |r| {
                    r.get::<_, i64>(0)
                })
            })? > 0)
        })
        .await?
    };
    if !setup_done && !vk_server::api::setup::setup_code_pending(&cfg.data_dir) {
        let code = vk_server::api::setup::new_setup_code(&cfg.data_dir)?;
        tracing::warn!(
            "first-run setup code: {code}  (type it on the setup screen; it works once)"
        );
    }
    tokio::spawn(scheduled_backups(state.clone()));
    let api = api::router(state);
    let app = match &web {
        Some(dir) => vk_server::web::with_web(api, dir),
        None => vk_server::web::api_only(api),
    }
    .layer(tower_http::trace::TraceLayer::new_for_http());
    let addr: SocketAddr = listen.parse()?;
    if !addr.ip().is_loopback() && !cfg.dev {
        return Err("listen on 127.0.0.1 only; the web proxy (Caddy) faces the internet".into());
    }
    tracing::info!(%addr, web = ?web, data_dir = %cfg.data_dir.display(), "Vahikosha online server starting");
    let l = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

/// Ctrl+C, or (on Linux) the stop signal systemd sends.
async fn stop_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// `vahikosha-server export-key --data-dir OLD [--key-file FILE] --out NEWDIR`
fn export_key_cmd(cfg: Config, key_file: Option<PathBuf>, out: Option<PathBuf>) -> ! {
    let Some(to) = out else {
        eprintln!(
            "usage: vahikosha-server export-key --data-dir OLD [--key-file FILE] --out NEWDIR"
        );
        std::process::exit(2);
    };
    let ks = vk_server::keys::KeyStore::new(&cfg.data_dir, cfg.dev);
    let key = match ks.load_existing(key_file.as_deref()) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("could not read the database key: {e}");
            std::process::exit(1);
        }
    };
    // Prove it is the right key before handing it over: it must open this folder's database.
    let db = vk_server::db_path(&cfg.data_dir);
    if !db.exists() {
        eprintln!("no database at {}", db.display());
        std::process::exit(1);
    }
    if let Err(e) = vk_store::Store::open(db, &key, vk_store::StoreOptions::default()) {
        eprintln!("this key does not open the database there: {e}");
        std::process::exit(1);
    }
    if let Err(e) = vk_server::keys::KeyStore::write_handover(&to, &key, cfg.dev) {
        eprintln!("could not write the handover key: {e}");
        std::process::exit(1);
    }
    println!("Key checked and handed over to {}", to.display());
    std::process::exit(0);
}

/// `vahikosha-server restore --from <backup folder> [--data-dir <dir>] [--out <key file>]`, with the server stopped.
/// The recovery code is read from the keyboard (or VK_RECOVERY_CODE for scripted tests).
fn restore_cmd(cfg: Config, from: Option<PathBuf>, out: Option<PathBuf>) -> ! {
    let Some(folder) = from else {
        eprintln!(
            "usage: vahikosha-server restore --from <backup folder> [--data-dir <dir>] [--out <key file>]"
        );
        std::process::exit(2);
    };
    if vk_server::keys::external_key_path().is_some() && out.is_none() {
        eprintln!(
            "This server takes its database key from outside (systemd credential or VK_DB_KEY_FILE)."
        );
        eprintln!(
            "Run restore with --out FILE; it writes the restored key there for you to install."
        );
        std::process::exit(2);
    }
    if let Some(o) = out.as_ref().filter(|o| o.exists()) {
        eprintln!("{} already exists; not replacing it", o.display());
        std::process::exit(1);
    }
    let code = match std::env::var("VK_RECOVERY_CODE") {
        Ok(c) => c,
        Err(_) => {
            eprint!("Type the Owner's recovery code: ");
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).is_err() {
                std::process::exit(2);
            }
            line
        }
    };
    match vk_server::backup::restore(&folder, &cfg.data_dir, code.trim(), cfg.dev, out.as_deref()) {
        Ok(r) => {
            println!(
                "Restored backup {} ({} audit entries, data format {}).",
                r.backup_id, r.audit_entries, r.schema_version
            );
            if let Some(p) = r.previous_moved_to {
                println!("The data that was here before was kept in {p}.");
            }
            println!("Start the Vahikosha Server service now.");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("Restore did not happen: {e}");
            std::process::exit(1);
        }
    }
}

async fn serve(
    cfg: Config,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> vk_server::anyhow_like::Result<()> {
    let (state, cert) = open_state(&cfg)?;
    tracing::info!(data_dir = %cfg.data_dir.display(), cert_sha256 = %cert.fingerprint, "Vahikosha Server starting");
    tokio::spawn(scheduled_backups(state.clone()));
    let app = api::router(state).layer(tower_http::trace::TraceLayer::new_for_http());

    let handle = axum_server::Handle::new();
    let tls =
        axum_server::tls_rustls::RustlsConfig::from_config(vk_server::tls::server_config(&cert)?);
    let lan = axum_server::bind_rustls(SocketAddr::from(([0, 0, 0, 0], LAN_PORT)), tls)
        .handle(handle.clone())
        .serve(
            app.clone()
                .into_make_service_with_connect_info::<SocketAddr>(),
        );
    let local = axum_server::bind(SocketAddr::from(([127, 0, 0, 1], LOCAL_PORT)))
        .handle(handle.clone())
        .serve(app.into_make_service_with_connect_info::<SocketAddr>());

    let h = handle.clone();
    tokio::spawn(async move {
        shutdown.await;
        tracing::info!("shutting down");
        h.graceful_shutdown(Some(std::time::Duration::from_secs(10)));
    });
    tokio::try_join!(lan, local)?;
    Ok(())
}

/// Once an hour, make a backup if the newest good one is more than a day old.
async fn scheduled_backups(state: vk_server::state::AppState) {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
    loop {
        tick.tick().await;
        let st = state.clone();
        let res = tokio::task::spawn_blocking(move || {
            let s = &st.0;
            let due = vk_server::backup::latest_at(&s.data_dir)
                .is_none_or(|t| vk_store::clock::now_ms() - t > DAY_MS);
            if !due || !s.keys.has_recovery() {
                return Ok(None);
            }
            let m = vk_server::api::backups::make_backup(s, "scheduled")?;
            let _ = s.store.write(|tx| {
                vk_store::audit::append(
                    tx,
                    &vk_store::audit::AuditEntry {
                        action: "backup.created",
                        entity_type: "backup",
                        entity_id: Some(&m.id),
                        detail: serde_json::json!({ "kind": "scheduled" }),
                        ..Default::default()
                    },
                )
            });
            Ok::<_, vk_server::backup::BackupError>(Some(m.id))
        })
        .await;
        match res {
            Ok(Ok(Some(id))) => tracing::info!(%id, "scheduled backup made"),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => tracing::error!(error = %e, "scheduled backup failed"),
            Err(e) => tracing::error!(error = %e, "scheduled backup worker failed"),
        }
    }
}

fn init_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
}

fn main() {
    let (cmd, cfg, x) = parse_args();
    if cmd != "service" {
        // The Windows service has no console; it logs to a file in its data folder instead.
        init_logging();
    }
    match cmd.as_str() {
        "online" => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            if let Err(e) = rt.block_on(serve_online(cfg, x.web, x.listen, stop_signal())) {
                eprintln!("Vahikosha online server could not start: {e}");
                std::process::exit(1);
            }
        }
        "setup-code" => {
            std::fs::create_dir_all(&cfg.data_dir).expect("data folder");
            match vk_server::api::setup::new_setup_code(&cfg.data_dir) {
                Ok(code) => println!(
                    "Setup code: {code}\nType it on the first-run setup screen. It works once."
                ),
                Err(e) => {
                    eprintln!("could not make a setup code: {e}");
                    std::process::exit(1);
                }
            }
        }
        "make-key" => {
            let Some(out) = x.out else {
                eprintln!("usage: vahikosha-server make-key --out FILE");
                std::process::exit(2);
            };
            if let Err(e) = vk_server::keys::write_key_file(&out, &vk_server::keys::new_key_hex()) {
                eprintln!("could not write {}: {e}", out.display());
                std::process::exit(1);
            }
            println!(
                "Database key written to {}. Keep a copy somewhere safe and offline.",
                out.display()
            );
        }
        "run" => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            let result = rt.block_on(serve(cfg, async {
                let _ = tokio::signal::ctrl_c().await;
            }));
            if let Err(e) = result {
                eprintln!("Vahikosha Server could not start: {e}");
                std::process::exit(1);
            }
        }
        "restore" => restore_cmd(cfg, x.from, x.out),
        "export-key" => export_key_cmd(cfg, x.key_file, x.out),
        #[cfg(windows)]
        "service" => service::run(),
        other => {
            eprintln!(
                "unknown command: {other} (use: online, setup-code, make-key, run, restore, export-key)"
            );
            std::process::exit(2);
        }
    }
}

#[cfg(windows)]
mod service {
    //! Windows Service wrapper. Installed by the setup program as "VahikoshaServer",
    //! running under its own virtual account (NT SERVICE\VahikoshaServer), start type automatic.
    use std::ffi::OsString;
    use std::time::Duration;

    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    const NAME: &str = "VahikoshaServer";

    define_windows_service!(ffi_service_main, service_main);

    pub fn run() {
        if let Err(e) = service_dispatcher::start(NAME, ffi_service_main) {
            eprintln!("could not start as a Windows service: {e}");
            std::process::exit(1);
        }
    }

    fn service_main(_args: Vec<OsString>) {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let mut tx = Some(tx);
        let handler = move |event| match event {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(());
                }
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let Ok(status) = service_control_handler::register(NAME, handler) else {
            return;
        };
        let set = |state, accept, code| {
            let _ = status.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: accept,
                exit_code: ServiceExitCode::Win32(code),
                checkpoint: 0,
                wait_hint: Duration::from_secs(10),
                process_id: None,
            });
        };
        set(
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            0,
        );
        // The service's own arguments (set by the setup program) choose what it runs:
        // with --web it is the online server behind the Cloudflare tunnel, otherwise the office server.
        let (_, cfg, x) = super::parse_args();
        let _ = std::fs::create_dir_all(cfg.data_dir.join("logs"));
        if let Ok(f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(cfg.data_dir.join("logs").join("server.log"))
        {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| "info".into()),
                )
                .with_writer(std::sync::Mutex::new(f))
                .with_ansi(false)
                .try_init();
        }
        let stop = async move {
            let _ = rx.await;
        };
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let result = rt.block_on(async move {
            if x.web.is_some() {
                super::serve_online(cfg, x.web, x.listen, stop).await
            } else {
                super::serve(cfg, stop).await
            }
        });
        if let Err(e) = &result {
            tracing::error!("server stopped with an error: {e}");
        }
        set(
            ServiceState::Stopped,
            ServiceControlAccept::empty(),
            if result.is_ok() { 0 } else { 1 },
        );
    }
}
