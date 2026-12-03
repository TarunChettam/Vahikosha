//! vahikosha-connector
//!
//!   vahikosha-connector run [--data DIR] [--port 8475] [--dev]
//!       run in this window (the status page is at http://127.0.0.1:8475)
//!   vahikosha-connector install      (Windows, as administrator)
//!       install as a Windows service that starts with Windows and restarts if it stops
//!   vahikosha-connector uninstall
//!   vahikosha-connector set-address URL [--data DIR]
//!       the Vahikosha address the link form starts with (the setup program sets it)
//!   vahikosha-connector make-release-key --out DIR
//!   vahikosha-connector sign-release --key FILE --file EXE --version V --url URL
//!       for Vahikosha releases: prints the update offer the server hands to connectors

use std::path::PathBuf;

use vk_connector::agent::{self, Shared};
use vk_connector::{config, page};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn need(args: &[String], name: &str) -> String {
    arg(args, name).unwrap_or_else(|| {
        eprintln!("{name} is required");
        std::process::exit(2)
    })
}

fn logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
}

/// Run until stopped (or until an update asks for a restart). Returns the exit code.
pub async fn run(dir: PathBuf, port: u16, dev: bool) -> i32 {
    let shared = Shared::new(config::Store::new(&dir, dev), vk_connector::release_key());
    tracing::info!(data = %dir.display(), port, "Vahikosha Tally connector starting");
    let s2 = shared.clone();
    let web = tokio::spawn(async move {
        if let Err(e) = page::serve(s2, port).await {
            tracing::error!(error = %e, "status page could not start (is another connector running?)");
        }
    });
    let main = tokio::spawn(agent::run(shared.clone()));
    let mut restart = shared.restart.subscribe();
    let code = tokio::select! {
        _ = restart.wait_for(|r| *r) => 3,
        _ = tokio::signal::ctrl_c() => 0,
    };
    main.abort();
    web.abort();
    code
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => {
            logging();
            let dir = arg(&args, "--data")
                .map(PathBuf::from)
                .unwrap_or_else(config::default_dir);
            let port = arg(&args, "--port")
                .and_then(|p| p.parse().ok())
                .unwrap_or(page::PORT);
            let dev = args.iter().any(|a| a == "--dev");
            let rt = tokio::runtime::Runtime::new().expect("runtime");
            let code = rt.block_on(run(dir, port, dev));
            std::process::exit(code);
        }
        #[cfg(windows)]
        Some("install") => service::install(),
        #[cfg(windows)]
        Some("uninstall") => service::uninstall(),
        #[cfg(windows)]
        Some("service") => service::start(),
        Some("set-address") => {
            let Some(url) = args.get(1).filter(|a| !a.starts_with("--")) else {
                eprintln!("usage: vahikosha-connector set-address URL [--data DIR]");
                std::process::exit(2);
            };
            let dir = arg(&args, "--data")
                .map(PathBuf::from)
                .unwrap_or_else(config::default_dir);
            let address = match config::normalise_address(url) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2);
                }
            };
            let store = config::Store::new(&dir, cfg!(not(windows)));
            let mut cfg = store.load().unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1)
            });
            cfg.server_address = Some(address.clone());
            if let Err(e) = store.save(&cfg) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            println!("Vahikosha address set to {address}");
        }
        Some("make-release-key") => release::make_key(&need(&args, "--out")),
        Some("sign-release") => release::sign(
            &need(&args, "--key"),
            &need(&args, "--file"),
            &need(&args, "--version"),
            &need(&args, "--url"),
        ),
        _ => {
            eprintln!(
                "usage: vahikosha-connector run [--data DIR] [--port P] [--dev] | install | uninstall | make-release-key --out DIR | sign-release --key K --file F --version V --url U"
            );
            std::process::exit(2);
        }
    }
}

mod release {
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};

    pub fn make_key(out: &str) {
        let dir = std::path::Path::new(out);
        std::fs::create_dir_all(dir).expect("output folder");
        let key_path = dir.join("release.key");
        if key_path.exists() {
            eprintln!("{} already exists; not replacing it", key_path.display());
            std::process::exit(1);
        }
        let mut seed = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut seed);
        let sk = SigningKey::from_bytes(&seed);
        std::fs::write(&key_path, hex::encode(seed)).expect("write key");
        println!(
            "Release key written to {}. Keep it secret and backed up.",
            key_path.display()
        );
        println!(
            "Build connectors with VK_RELEASE_PUBKEY={}",
            hex::encode(sk.verifying_key().to_bytes())
        );
    }

    pub fn sign(key: &str, file: &str, version: &str, url: &str) {
        let seed: [u8; 32] = hex::decode(std::fs::read_to_string(key).expect("read key").trim())
            .ok()
            .and_then(|b| b.try_into().ok())
            .unwrap_or_else(|| {
                eprintln!("the key file is not a Vahikosha release key");
                std::process::exit(1)
            });
        let sk = SigningKey::from_bytes(&seed);
        let sha = hex::encode(Sha256::digest(std::fs::read(file).expect("read file")));
        let sig = sk.sign(vk_connector::update::message(version, &sha).as_bytes());
        let offer = serde_json::json!({
            "version": version, "url": url, "sha256": sha,
            "signature": base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()),
        });
        println!("{}", serde_json::to_string_pretty(&offer).expect("json"));
    }
}

#[cfg(windows)]
mod service {
    use std::ffi::OsString;
    use std::time::Duration;

    use windows_service::service::{
        ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
        ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
        ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_service::{define_windows_service, service_dispatcher};

    const NAME: &str = "VahikoshaConnector";

    pub fn install() {
        let mgr = ServiceManager::local_computer(
            None::<&str>,
            ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
        )
        .unwrap_or_else(|e| {
            eprintln!("open the command prompt as administrator ({e})");
            std::process::exit(1)
        });
        let exe = std::env::current_exe().expect("program path");
        let info = ServiceInfo {
            name: OsString::from(NAME),
            display_name: OsString::from("Vahikosha Tally connector"),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe,
            launch_arguments: vec![OsString::from("service")],
            dependencies: vec![],
            account_name: None,
            account_password: None,
        };
        let svc = mgr
            .create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)
            .unwrap_or_else(|e| {
                eprintln!("could not install the service: {e}");
                std::process::exit(1)
            });
        let _ = svc.set_description("Sends Tally data from this PC to Vahikosha.");
        // Restart after a stop that was not asked for (this is also how updates take effect).
        let _ = svc.update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86400)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(5),
                },
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(30),
                },
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(60),
                },
            ]),
        });
        let _ = svc.set_failure_actions_on_non_crash_failures(true);
        let _ = svc.start::<&str>(&[]);
        println!("Installed and started. Open http://127.0.0.1:8475 to link this PC.");
    }

    pub fn uninstall() {
        let mgr = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .expect("service manager");
        let svc = mgr
            .open_service(NAME, ServiceAccess::STOP | ServiceAccess::DELETE)
            .unwrap_or_else(|e| {
                eprintln!("the service is not installed ({e})");
                std::process::exit(1)
            });
        let _ = svc.stop();
        svc.delete().expect("remove service");
        println!("Removed.");
    }

    define_windows_service!(ffi_main, service_main);

    pub fn start() {
        service_dispatcher::start(NAME, ffi_main).expect("run as a Windows service");
    }

    fn service_main(_args: Vec<OsString>) {
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let handler = move |c| match c {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = stop_tx.send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let Ok(status) = service_control_handler::register(NAME, handler) else {
            return;
        };
        let set = |state, code| {
            let _ = status.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: if state == ServiceState::Running {
                    ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
                } else {
                    ServiceControlAccept::empty()
                },
                exit_code: ServiceExitCode::Win32(code),
                checkpoint: 0,
                wait_hint: Duration::from_secs(10),
                process_id: None,
            });
        };
        set(ServiceState::Running, 0);
        let dir = vk_connector::config::default_dir();
        let _ = std::fs::create_dir_all(&dir);
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("connector.log"));
        if let Ok(f) = log {
            let _ = tracing_subscriber::fmt()
                .with_writer(std::sync::Mutex::new(f))
                .with_ansi(false)
                .try_init();
        }
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let code = rt.block_on(async move {
            let stop = tokio::task::spawn_blocking(move || stop_rx.recv());
            tokio::select! {
                c = super::run(dir, vk_connector::page::PORT, false) => c,
                _ = stop => 0,
            }
        });
        // A non-zero exit after an update makes Windows start the new program.
        set(ServiceState::Stopped, code as u32);
    }
}
