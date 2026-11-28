//! Addresses a device on the office network can use to reach this server. They go into the
//! pairing QR code, so a phone does not need anyone to type an IP address.

use std::net::{IpAddr, UdpSocket};

pub const LAN_PORT: u16 = 8471;
pub const LOCAL_PORT: u16 = 8470;

/// The PC's main LAN IPv4 address plus its computer name. No packet is sent: connecting a
/// UDP socket only asks the OS which local address it would route through.
pub fn lan_hosts() -> Vec<String> {
    let mut out: Vec<String> = primary_ipv4().into_iter().collect();
    if let Some(name) = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
    {
        let name = name.trim().to_string();
        if !name.is_empty()
            && name.len() <= 63
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            out.push(name);
        }
    }
    out
}

fn primary_ipv4() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:9").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() => Some(v4.to_string()),
        _ => None,
    }
}
