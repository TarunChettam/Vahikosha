//! Vahikosha desktop client core.
//!
//! Everything security-sensitive in the Windows app lives here, in Rust, not in the web view:
//! * the device's own P-256 key (made on this PC, stored protected by Windows DPAPI),
//! * the link to the office server, pinned to the server certificate's SHA-256 fingerprint,
//! * first-run setup, pairing with a code, and sign-in with a device signature.
//!
//! The Tauri layer only forwards calls to [`Client`] and never sees the device private key.

mod client;
mod identity;
mod link;
mod pin;

pub use client::{
    Client, ClientError, Endpoint, Health, LoginOutcome, PairOutcome, PairingQr, SetupOutcome,
    SetupRequest,
};
pub use identity::DeviceIdentity;
pub use link::{LinkStore, SavedLink};
pub use reqwest::Method;

/// Messages the device signs. They must match the server exactly.
pub mod messages {
    pub fn login(nonce: &str) -> String {
        format!("vahikosha-login-v1:{nonce}")
    }
    pub fn pair(code: &str, public_key_b64: &str) -> String {
        format!("vahikosha-pair-v1:{code}:{public_key_b64}")
    }
    pub const SETUP_CODE: &str = "SETUP";
}

/// Show a 64-hex fingerprint the way people compare it: 16 groups of 4, upper case.
pub fn format_fingerprint(hex: &str) -> String {
    hex.to_ascii_uppercase()
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Accept a fingerprint typed or scanned with spaces, colons or lower case.
pub fn normalise_fingerprint(input: &str) -> Option<String> {
    let s: String = input
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase();
    (s.len() == 64).then_some(s)
}
