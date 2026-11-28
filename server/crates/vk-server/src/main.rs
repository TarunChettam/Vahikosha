//! vahikosha-server
//!
//!   vahikosha-server run [--data-dir DIR] [--dev]   run in the foreground (console)
//!   vahikosha-server service                        entry point used by the Windows Service Manager
//!
//! Listens on two ports:
//!   127.0.0.1:8470  plain HTTP, only reachable from this PC (the Windows app on the office PC, first-run setup)
//!   0.0.0.0:8471    HTTPS with the pinned server certificate, for other office PCs and phones
//! and, when outside access is switched on, keeps an outgoing connection to the Vahikosha relay.

use std::net::SocketAddr;
use std::path::PathBuf;

use vk_server::{Config, api, default_data_dir, open_state};

use vk_server::net::{LAN_PORT, LOCAL_PORT};

fn parse_args() -> (String, Config, Option<PathBuf>) {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "run".into());
    let mut cfg = Config {
        data_dir: default_data_dir(),
        dev: false,
    };
    let mut from = None;
    while let Some(a) = args.next() {
        match a.as_str() {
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
    (cmd, cfg, from)
}

/// `vk-server restore --from <backup folder> [--data-dir <dir>]`, with the server stopped.
/// The recovery code is read from the keyboard (or VK_RECOVERY_CODE for scripted tests).
fn restore_cmd(cfg: Config, from: Option<PathBuf>) -> ! {
    let Some(folder) = from else {
        eprintln!("usage: vk-server restore --from <backup folder> [--data-dir <dir>]");
        std::process::exit(2);
    };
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
    match vk_server::backup::restore(&folder, &cfg.data_dir, code.trim(), cfg.dev) {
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
    tokio::spawn(vk_server::tally::scheduler(state.clone()));
    let app = api::router(state.clone()).layer(tower_http::trace::TraceLayer::new_for_http());
    // Outside access through the relay (stays idle until an Owner switches it on).
    let cert = std::sync::Arc::new(cert);
    vk_server::relay::spawn(state, cert.clone(), app.clone());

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
    let (cmd, cfg, from) = parse_args();
    init_logging();
    match cmd.as_str() {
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
        "restore" => restore_cmd(cfg, from),
        #[cfg(windows)]
        "service" => service::run(),
        other => {
            eprintln!("unknown command: {other} (use: run, restore)");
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
        let cfg = vk_server::Config {
            data_dir: vk_server::default_data_dir(),
            dev: false,
        };
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let result = rt.block_on(super::serve(cfg, async move {
            let _ = rx.await;
        }));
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
