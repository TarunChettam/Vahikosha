//! vahikosha-server
//!
//!   vahikosha-server run [--data-dir DIR] [--dev]   run in the foreground (console)
//!   vahikosha-server service                        entry point used by the Windows Service Manager
//!
//! Listens on two ports:
//!   127.0.0.1:8470  plain HTTP, only reachable from this PC (the Windows app on the office PC, first-run setup)
//!   0.0.0.0:8471    HTTPS with the pinned server certificate, for other office PCs and phones

use std::net::SocketAddr;
use std::path::PathBuf;

use vk_server::{Config, api, default_data_dir, open_state};

pub const LOCAL_PORT: u16 = 8470;
pub const LAN_PORT: u16 = 8471;

fn parse_args() -> (String, Config) {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "run".into());
    let mut cfg = Config {
        data_dir: default_data_dir(),
        dev: false,
    };
    while let Some(a) = args.next() {
        match a.as_str() {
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
    (cmd, cfg)
}

async fn serve(
    cfg: Config,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> vk_server::anyhow_like::Result<()> {
    let (state, cert) = open_state(&cfg)?;
    tracing::info!(data_dir = %cfg.data_dir.display(), cert_sha256 = %cert.fingerprint, "Vahikosha Server starting");
    let app = api::router(state).layer(tower_http::trace::TraceLayer::new_for_http());

    let handle = axum_server::Handle::new();
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert.cert_pem.into_bytes(),
        cert.key_pem.into_bytes(),
    )
    .await?;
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

fn init_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
}

fn main() {
    let (cmd, cfg) = parse_args();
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
        #[cfg(windows)]
        "service" => service::run(),
        other => {
            eprintln!("unknown command: {other} (use: run)");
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
