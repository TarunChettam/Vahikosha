//! Thin Tauri layer: each command forwards to the Rust client core (`vk-client`).
//! The web view never holds the device private key or the session token; it only asks
//! this layer to act, and receives results or plain-language errors.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::Value;
use tauri::{Manager, State};
use tokio::sync::Mutex;
use vk_client::{
    Client, ClientError, DeviceIdentity, Endpoint, Health, LinkStore, LoginOutcome, Method,
    PairOutcome, SavedLink, SetupOutcome, SetupRequest,
};

/// On Windows the device key is always protected by DPAPI. Elsewhere (developer machines)
/// the key is stored unprotected, which is acceptable only because those are not real installs.
const ALLOW_INSECURE_KEY: bool = !cfg!(windows);

struct Session {
    identity: DeviceIdentity,
    links: LinkStore,
    link: Option<SavedLink>,
    client: Option<Client>,
}

struct AppState(Mutex<Session>);

#[derive(Debug, Serialize)]
struct CmdError {
    code: String,
    message: String,
}

impl From<ClientError> for CmdError {
    fn from(e: ClientError) -> Self {
        Self {
            code: e.code().to_string(),
            message: e.to_string(),
        }
    }
}

fn cmd_err(code: &str, message: &str) -> CmdError {
    CmdError {
        code: code.into(),
        message: message.into(),
    }
}

type CmdResult<T> = Result<T, CmdError>;

#[derive(Serialize)]
struct StatusOut {
    device_short_id: String,
    suggested_device_name: String,
    link: Option<SavedLink>,
    signed_in: bool,
}

fn suggested_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "This PC".into())
}

#[tauri::command]
async fn status(state: State<'_, AppState>) -> CmdResult<StatusOut> {
    let s = state.0.lock().await;
    Ok(StatusOut {
        device_short_id: s.identity.short_id(),
        suggested_device_name: suggested_name(),
        link: s.link.clone(),
        signed_in: s.client.as_ref().is_some_and(|c| c.token().is_some()),
    })
}

/// Check a server before linking to it. `None` means the server on this PC.
#[tauri::command]
async fn probe(endpoint: Option<Endpoint>) -> CmdResult<Health> {
    let c = Client::new(endpoint.unwrap_or_else(Endpoint::local))?;
    Ok(c.health().await?)
}

#[tauri::command]
async fn run_setup(state: State<'_, AppState>, req: SetupRequest) -> CmdResult<SetupOutcome> {
    let mut s = state.0.lock().await;
    if s.link.is_some() {
        return Err(cmd_err(
            "already_linked",
            "This PC is already linked to a server.",
        ));
    }
    let client = Client::new(Endpoint::local())?;
    let out = client.setup(&s.identity, &req).await?;
    let ws_name = req.workspace["name"].as_str().map(str::to_string);
    let link = SavedLink {
        endpoint: Endpoint::local(),
        device_id: out.device_id.clone(),
        workspace_name: ws_name,
        status: "active".into(),
        last_login_id: Some(req.owner_login_id.trim().to_lowercase()),
    };
    s.links.save(&link)?;
    s.link = Some(link);
    Ok(out)
}

#[tauri::command]
async fn pair_device(
    state: State<'_, AppState>,
    endpoint: Endpoint,
    code: String,
    device_name: String,
) -> CmdResult<PairOutcome> {
    let mut s = state.0.lock().await;
    let client = Client::new(endpoint.clone())?;
    let out = client.pair(&s.identity, &code, &device_name).await?;
    let link = SavedLink {
        endpoint,
        device_id: out.device_id.clone(),
        workspace_name: Some(out.workspace_name.clone()),
        status: out.status.clone(),
        last_login_id: None,
    };
    s.links.save(&link)?;
    s.link = Some(link);
    Ok(out)
}

#[tauri::command]
async fn sign_in(
    state: State<'_, AppState>,
    login_id: String,
    password: String,
    app_code: Option<String>,
) -> CmdResult<LoginOutcome> {
    let mut guard = state.0.lock().await;
    let s = &mut *guard;
    let mut link = s
        .link
        .clone()
        .ok_or_else(|| cmd_err("not_linked", "Connect this PC to the office server first."))?;
    let mut client = Client::new(link.endpoint.clone())?;
    let out = client
        .login(
            &s.identity,
            &link.device_id,
            &login_id,
            &password,
            app_code.as_deref().filter(|c| !c.trim().is_empty()),
        )
        .await?;
    link.status = "active".into();
    link.last_login_id = Some(login_id.trim().to_lowercase());
    s.links.save(&link)?;
    s.link = Some(link);
    s.client = Some(client);
    Ok(out)
}

#[tauri::command]
async fn sign_out(state: State<'_, AppState>) -> CmdResult<()> {
    let mut s = state.0.lock().await;
    if let Some(mut c) = s.client.take() {
        // The local session ends either way; a failed server call only means it expires there later.
        let _ = c.logout().await;
    }
    Ok(())
}

/// Any signed-in Local API call. Only relative API paths are accepted.
#[tauri::command]
async fn api(
    state: State<'_, AppState>,
    method: String,
    path: String,
    body: Option<Value>,
) -> CmdResult<Value> {
    if !path.starts_with('/') || path.contains("..") || path.contains("://") {
        return Err(cmd_err("bad_path", "That is not a Vahikosha API path."));
    }
    let method = match method.to_ascii_uppercase().as_str() {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "PATCH" => Method::PATCH,
        "PUT" => Method::PUT,
        "DELETE" => Method::DELETE,
        _ => return Err(cmd_err("bad_method", "Unsupported request type.")),
    };
    let s = state.0.lock().await;
    let c = s
        .client
        .as_ref()
        .filter(|c| c.token().is_some())
        .ok_or_else(|| cmd_err("not_signed_in", "Please sign in again."))?;
    Ok(c.call(method, &path, body.as_ref()).await?)
}

/// Unlink this PC (for example after its access was revoked). The device key is kept,
/// so the Owner still sees the same device if it is paired again.
#[tauri::command]
async fn forget_server(state: State<'_, AppState>) -> CmdResult<()> {
    let mut s = state.0.lock().await;
    s.client = None;
    s.links.forget()?;
    s.link = None;
    Ok(())
}

fn data_dir(app: &tauri::App) -> PathBuf {
    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| PathBuf::from("vk-desktop-data"))
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let dir = data_dir(app);
            let identity = DeviceIdentity::load_or_create(&dir.join("device"), ALLOW_INSECURE_KEY)
                .map_err(|e| format!("device key: {e}"))?;
            let links = LinkStore::new(&dir);
            let link = links.load().map_err(|e| e.to_string())?;
            app.manage(AppState(Mutex::new(Session {
                identity,
                links,
                link,
                client: None,
            })));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status,
            probe,
            run_setup,
            pair_device,
            sign_in,
            sign_out,
            api,
            forget_server
        ])
        .run(tauri::generate_context!())
        .expect("error while running Vahikosha");
}
