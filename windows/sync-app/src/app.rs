//! The Windows side: tray icon, menu, windows and the background status checks.
//!
//! Like the Chittam Enterprises app: the main window is the whole Vahikosha app (sign-in is kept
//! between runs), and the icon by the clock has Open, Tally Sync settings, status and Exit.
//! Unlike it, Tally sync itself runs in a Windows service, so it keeps going after Exit, after
//! log-out and before anyone logs in.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::WindowId;
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

use crate::status::{self, Level, Light};

const CONNECTOR_PAGE: &str = "http://127.0.0.1:8475/";
const CONNECTOR_STATUS: &str = "http://127.0.0.1:8475/status.json";
const SERVER_HEALTH: &str = "http://127.0.0.1:8480/api/v1/health";
const DEFAULT_ADDRESS: &str = "https://app.vahikosha.space";

const ICON_OK: &[u8] = include_bytes!("../assets/tray-ok.rgba");
const ICON_WARN: &[u8] = include_bytes!("../assets/tray-warn.rgba");
const ICON_BAD: &[u8] = include_bytes!("../assets/tray-bad.rgba");

const NOT_RUNNING_PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>Tally Sync - Vahikosha</title>
<style>body{margin:0;font:13px/1.45 "Segoe UI",system-ui,sans-serif;color:#14234B;background:#FAFAFA}
.wrap{max-width:900px;margin:0 auto;padding:16px 20px}h1{font-size:20px;margin:0 0 12px}
.card{background:#fff;border:1px solid #E4E6EC;border-radius:6px;padding:12px 14px;max-width:520px}
.head{display:flex;align-items:center;gap:8px;font-weight:700;font-size:14px}.dot{width:10px;height:10px;border-radius:50%;background:#E9A51A}
p{color:#5B6478;margin:8px 0 0}</style></head>
<body><div class="wrap"><h1>Tally Sync</h1><div class="card">
<div class="head"><span class="dot"></span>Tally sync is starting</div>
<p>This window opens the sync page by itself once it answers.</p>
<p>If it stays like this, restart the PC. If it still does not start, run the Vahikosha setup again (it keeps your settings).</p>
</div></div><script>setInterval(()=>fetch("http://127.0.0.1:8475/status.json",{mode:"no-cors"}).then(()=>location.href="http://127.0.0.1:8475/").catch(()=>{}),3000)</script></body></html>"#;

#[derive(Debug, Clone)]
struct Snapshot {
    lights: Vec<Light>,
    address: String,
    connector_up: bool,
}

enum UserEvent {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    Status(Snapshot),
    Show,
}

fn icon(level: Level) -> tray_icon::Icon {
    let bytes = match level {
        Level::Ok => ICON_OK,
        Level::Warn => ICON_WARN,
        Level::Bad => ICON_BAD,
    };
    tray_icon::Icon::from_rgba(bytes.to_vec(), 32, 32).expect("tray icon")
}

fn window_icon() -> Option<tao::window::Icon> {
    tao::window::Icon::from_rgba(ICON_OK.to_vec(), 32, 32).ok()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// One copy per signed-in user. A second start asks the first to show its window, then exits.
fn single_instance(proxy: EventLoopProxy<UserEvent>) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent,
        WaitForSingleObject,
    };
    let mutex_name = wide("Local\\VahikoshaSync.Instance");
    let event_name = wide("Local\\VahikoshaSync.Show");
    // SAFETY: plain Win32 calls with valid, NUL-terminated names; handles live for the process.
    unsafe {
        let _m = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let ev = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
            if !ev.is_null() {
                SetEvent(ev);
            }
            return false;
        }
        let ev = CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr());
        let ev_addr = ev as usize;
        std::thread::spawn(move || {
            loop {
                if WaitForSingleObject(ev_addr as _, INFINITE) == WAIT_OBJECT_0 {
                    if proxy.send_event(UserEvent::Show).is_err() {
                        break;
                    }
                } else {
                    break;
                }
            }
        });
    }
    true
}

fn service_state(name: &str) -> Option<bool> {
    use windows_service::service::{ServiceAccess, ServiceState};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    let mgr = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).ok()?;
    let svc = mgr.open_service(name, ServiceAccess::QUERY_STATUS).ok()?;
    let st = svc.query_status().ok()?;
    Some(st.current_state == ServiceState::Running)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Checks every 10 seconds (the public address every minute) and sends a fresh snapshot.
fn watch_status(proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let local = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(4))
            .no_proxy()
            .build()
            .expect("http client");
        let public = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("http client");
        let mut last_public: Option<(Instant, bool)> = None;
        loop {
            let conn: Option<serde_json::Value> = local
                .get(CONNECTOR_STATUS)
                .send()
                .ok()
                .filter(|r| r.status().is_success())
                .and_then(|r| r.json().ok());
            let connector_up = conn.is_some();
            let address = conn
                .as_ref()
                .and_then(|c| c["server_address"].as_str())
                .filter(|a| !a.is_empty())
                .unwrap_or(DEFAULT_ADDRESS)
                .trim_end_matches('/')
                .to_string();
            let mut lights = vec![status::tally_sync(conn.as_ref(), now_ms())];

            let server_installed = service_state("VahikoshaServer").is_some();
            let server_ok = server_installed
                && local
                    .get(SERVER_HEALTH)
                    .send()
                    .is_ok_and(|r| r.status().is_success());
            lights.extend(status::server(server_installed, server_ok));

            let tunnel = service_state("Cloudflared");
            if tunnel == Some(true) {
                let stale = last_public.is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(60));
                if stale {
                    let ok = public
                        .get(format!("{address}/api/v1/health"))
                        .send()
                        .is_ok_and(|r| r.status().is_success());
                    last_public = Some((Instant::now(), ok));
                }
            } else {
                last_public = None;
            }
            lights.extend(status::internet_link(
                tunnel.is_some(),
                tunnel == Some(true),
                last_public.map(|(_, ok)| ok),
            ));
            if proxy
                .send_event(UserEvent::Status(Snapshot {
                    lights,
                    address,
                    connector_up,
                }))
                .is_err()
            {
                return;
            }
            std::thread::sleep(Duration::from_secs(10));
        }
    });
}

fn open_in_browser(target: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let op = wide("open");
    let t = wide(target);
    // SAFETY: valid NUL-terminated strings; ShellExecuteW does not keep them.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            t.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn program_data() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("Vahikosha")
}

/// WebView2 keeps its files in the user's own folder (Program Files is read-only).
fn webview_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Vahikosha")
        .join("Sync")
        .join("WebView2")
}

/// One of the two windows: the Vahikosha app, or this PC's Tally Sync settings.
struct Ui {
    window: Window,
    webview: WebView,
}

fn origin(url: &str) -> String {
    let rest = url.split_once("://");
    match rest {
        Some((scheme, r)) => format!("{scheme}://{}", r.split('/').next().unwrap_or("")),
        None => url.to_string(),
    }
}

fn splash(target_url: &str) -> String {
    let safe: String = target_url
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || ":/.-_".contains(*c))
        .collect();
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Vahikosha</title>
<style>html,body{{height:100%;margin:0}}body{{display:flex;align-items:center;justify-content:center;
font:15px "Segoe UI",system-ui,sans-serif;color:#14234B;background:#FAFAFA}}
.b{{width:64px;height:64px;border-radius:16px;background:#24458F;color:#fff;display:flex;align-items:center;
justify-content:center;font-weight:700;font-size:22px;margin:0 auto 14px}}p{{color:#4A5573;text-align:center}}</style></head>
<body><div><div class="b">V</div><div style="font-size:20px;font-weight:700;text-align:center">Vahikosha</div>
<p id="t">Opening...</p></div>
<script>setTimeout(function(){{location.replace("{safe}")}},150);
setTimeout(function(){{document.getElementById("t").textContent="Still opening. Check the internet if this stays.";}},12000);</script>
</body></html>"#
    )
}

/// The main window: the Vahikosha app itself.
fn open_app_window(
    target: &EventLoopWindowTarget<UserEvent>,
    ctx: &mut WebContext,
    address: &str,
) -> Option<Ui> {
    let window = WindowBuilder::new()
        .with_title("Vahikosha")
        .with_inner_size(tao::dpi::LogicalSize::new(1360.0, 880.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(420.0, 520.0))
        .with_window_icon(window_icon())
        .build(target)
        .ok()?;
    let home = origin(address);
    let home2 = home.clone();
    let webview = WebViewBuilder::new_with_web_context(ctx)
        .with_background_color((250, 250, 250, 255))
        .with_navigation_handler(move |url| {
            // The app stays in this window; WhatsApp and other outside links open outside.
            let inside =
                url.starts_with(&home) || url.starts_with("about:") || url.starts_with("data:");
            if !inside
                && (url.starts_with("http")
                    || url.starts_with("mailto:")
                    || url.starts_with("tel:")
                    || url.starts_with("whatsapp:"))
            {
                open_in_browser(&url);
            }
            inside
        })
        .with_new_window_req_handler(move |url, _features| {
            if url.starts_with(&home2) {
                NewWindowResponse::Allow
            } else {
                open_in_browser(&url);
                NewWindowResponse::Deny
            }
        })
        .with_html(splash(address))
        .build(&window)
        .ok()?;
    Some(Ui { window, webview })
}

/// The Tally Sync settings window: this PC's link, Tally and companies page.
fn open_settings_window(
    target: &EventLoopWindowTarget<UserEvent>,
    ctx: &mut WebContext,
    connector_up: bool,
) -> Option<Ui> {
    let window = WindowBuilder::new()
        .with_title("Tally Sync - Vahikosha")
        .with_inner_size(tao::dpi::LogicalSize::new(900.0, 640.0))
        .with_window_icon(window_icon())
        .build(target)
        .ok()?;
    let builder = WebViewBuilder::new_with_web_context(ctx).with_navigation_handler(|url| {
        let local = url.starts_with("http://127.0.0.1:8475") || url.starts_with("about:");
        if !local && (url.starts_with("http://") || url.starts_with("https://")) {
            open_in_browser(&url);
        }
        local || url.starts_with("data:")
    });
    let builder = if connector_up {
        builder.with_url(CONNECTOR_PAGE)
    } else {
        builder.with_html(NOT_RUNNING_PAGE)
    };
    let webview = builder.build(&window).ok()?;
    Some(Ui { window, webview })
}

fn bring_up(u: &Ui) {
    u.window.set_visible(true);
    u.window.set_minimized(false);
    u.window.set_focus();
}

fn hide_if(ui: &Option<Ui>, id: WindowId) {
    if let Some(u) = ui.as_ref().filter(|u| u.window.id() == id) {
        u.window.set_visible(false);
    }
}

pub fn main() {
    let background = std::env::args().any(|a| a == "--background");
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    if !single_instance(event_loop.create_proxy()) {
        return;
    }

    let p = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::Tray(e));
    }));
    let p = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e| {
        let _ = p.send_event(UserEvent::Menu(e));
    })));

    // The same menu as the Chittam Enterprises app, plus the three status lines.
    let open_app = MenuItem::new("Open Vahikosha", true, None);
    let open_settings = MenuItem::new("Tally Sync settings...", true, None);
    let line_sync = MenuItem::new("Tally sync: checking...", false, None);
    let line_server = MenuItem::new("", false, None);
    let line_link = MenuItem::new("", false, None);
    let reload = MenuItem::new("Reload app", true, None);
    let open_logs = MenuItem::new("Open the log folder", true, None);
    let exit = MenuItem::new("Exit (Tally sync keeps running)", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &open_app,
        &PredefinedMenuItem::separator(),
        &open_settings,
        &line_sync,
        &PredefinedMenuItem::separator(),
        &reload,
        &open_logs,
        &PredefinedMenuItem::separator(),
        &exit,
    ]);
    let mut host_lines_added = false;

    let mut tray: Option<TrayIcon> = None;
    let mut app_ui: Option<Ui> = None;
    let mut settings_ui: Option<Ui> = None;
    let mut ctx = WebContext::new(Some(webview_data_dir()));
    let mut last = Snapshot {
        lights: vec![],
        address: DEFAULT_ADDRESS.into(),
        connector_up: false,
    };
    let mut first_status = true;
    let show_on_start = !background;
    let proxy = event_loop.create_proxy();

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                tray = TrayIconBuilder::new()
                    .with_menu(Box::new(menu.clone()))
                    .with_menu_on_left_click(false)
                    .with_tooltip("Vahikosha")
                    .with_icon(icon(Level::Ok))
                    .build()
                    .ok();
                watch_status(proxy.clone());
            }
            Event::UserEvent(UserEvent::Status(s)) => {
                if s.lights.len() > 1 && !host_lines_added {
                    let _ = menu.insert(&line_server, 4);
                    let _ = menu.insert(&line_link, 5);
                    host_lines_added = true;
                }
                let line = |l: Option<&Light>| {
                    l.map(|l| format!("{}  {}", l.mark(), l.text))
                        .unwrap_or_default()
                };
                line_sync.set_text(line(s.lights.first()));
                line_server.set_text(line(s.lights.iter().find(|l| l.text.starts_with("Server"))));
                line_link.set_text(line(
                    s.lights
                        .iter()
                        .find(|l| l.text.starts_with("Internet link")),
                ));
                if let Some(t) = &tray {
                    let _ = t.set_icon(Some(icon(status::overall(&s.lights))));
                    let _ = t.set_tooltip(Some(status::tooltip(&s.lights)));
                }
                last = s;
                if first_status {
                    first_status = false;
                    if show_on_start {
                        let _ = proxy.send_event(UserEvent::Show);
                    }
                }
            }
            Event::UserEvent(UserEvent::Show) => match &app_ui {
                Some(u) => bring_up(u),
                None => app_ui = open_app_window(target, &mut ctx, &last.address),
            },
            Event::UserEvent(UserEvent::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }))
            | Event::UserEvent(UserEvent::Tray(TrayIconEvent::DoubleClick { .. })) => {
                let _ = proxy.send_event(UserEvent::Show);
            }
            Event::UserEvent(UserEvent::Menu(e)) => {
                if e.id == *open_app.id() {
                    let _ = proxy.send_event(UserEvent::Show);
                } else if e.id == *open_settings.id() {
                    match &settings_ui {
                        Some(u) => {
                            let _ = if last.connector_up {
                                u.webview.load_url(CONNECTOR_PAGE)
                            } else {
                                u.webview.load_html(NOT_RUNNING_PAGE)
                            };
                            bring_up(u);
                        }
                        None => {
                            settings_ui = open_settings_window(target, &mut ctx, last.connector_up)
                        }
                    }
                } else if e.id == *reload.id() {
                    match &app_ui {
                        Some(u) => {
                            let _ = u.webview.reload();
                            bring_up(u);
                        }
                        None => app_ui = open_app_window(target, &mut ctx, &last.address),
                    }
                } else if e.id == *open_logs.id() {
                    open_in_browser(&program_data().display().to_string());
                } else if e.id == *exit.id() {
                    // Only this app closes; the Tally sync service keeps syncing.
                    tray = None;
                    app_ui = None;
                    settings_ui = None;
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Closing a window hides it; the icon stays by the clock, like the Chittam app.
                hide_if(&app_ui, window_id);
                hide_if(&settings_ui, window_id);
            }
            _ => {}
        }
    });
}
