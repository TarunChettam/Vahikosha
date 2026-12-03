//! Vahikosha Sync: the icon by the clock (and a small window) on a Windows PC.
//!
//! It only shows and opens things. The work itself is done by Windows services that keep running
//! when this icon or its window is closed, and that start with Windows before anyone logs in:
//!   * VahikoshaConnector: Tally sync (always installed)
//!   * VahikoshaServer and Cloudflared: the server and the internet link (only on a PC that hosts Vahikosha)
//!
//!   vahikosha-sync               open the window (or bring the running one to the front)
//!   vahikosha-sync --background  just the tray icon (started at log-on)

#![cfg_attr(windows, windows_subsystem = "windows")]

mod status;

#[cfg(windows)]
mod app;

#[cfg(windows)]
fn main() {
    app::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Vahikosha Sync runs on Windows only.");
    std::process::exit(2);
}
