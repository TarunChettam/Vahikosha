//! Vahikosha Tally connector.
//!
//! Runs on the PC where Tally is. It reads Tally over Tally's XML port (9000) and sends the
//! data to the Vahikosha server, calling out over HTTPS only: nothing on the office network is
//! opened to the internet. It writes to Tally only entries that the Owner or an Accountant
//! pressed "Push to Tally" for in Vahikosha.

pub mod agent;
pub mod config;
pub mod page;
pub mod push;
pub mod server;
pub mod sync;
pub mod update;

/// The Vahikosha release key (Ed25519, hex), fixed when the program is built. Without it,
/// automatic updates are off.
pub fn release_key() -> Option<[u8; 32]> {
    let hex_key = option_env!("VK_RELEASE_PUBKEY")?;
    let bytes = hex::decode(hex_key.trim()).ok()?;
    bytes.try_into().ok()
}
