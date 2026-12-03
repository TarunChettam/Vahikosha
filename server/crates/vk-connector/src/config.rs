//! The connector's settings file. The secret of each link is protected with Windows DPAPI
//! (it can only be read back by the same Windows account on the same PC), never stored plain.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

const SECRET_PURPOSE: &str = "vahikosha-connector-secret";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TallyAddress {
    pub host: String,
    pub port: u16,
}

impl Default for TallyAddress {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 9000,
        }
    }
}

/// One business this PC sends Tally data to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    /// The Vahikosha server, e.g. https://app.vahikosha.space
    pub server: String,
    pub connector_id: String,
    /// The secret, protected by the OS, base64.
    pub secret_protected: String,
    pub workspace_id: String,
    pub workspace_name: String,
}

/// The Vahikosha address the link form starts with when nothing else was chosen.
pub const DEFAULT_SERVER: &str = "https://app.vahikosha.space";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub tally: TallyAddress,
    #[serde(default)]
    pub links: Vec<Link>,
    /// The Vahikosha address to link to, set by the setup program or Settings
    /// (`vahikosha-connector set-address URL`), and remembered after each link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_address: Option<String>,
}

impl Config {
    pub fn server_address(&self) -> String {
        self.server_address
            .clone()
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SERVER.to_string())
    }
}

/// Tidy an address typed by a person: add https:// when missing, drop a trailing slash, and
/// allow plain http only for this PC.
pub fn normalise_address(input: &str) -> Result<String, String> {
    let t = input.trim().trim_end_matches('/');
    if t.is_empty() {
        return Err("type the Vahikosha address".into());
    }
    let full = if t.contains("://") {
        t.to_string()
    } else {
        format!("https://{t}")
    };
    let local = full.starts_with("http://127.0.0.1") || full.starts_with("http://localhost");
    if !(full.starts_with("https://") || local) {
        return Err("the address must start with https://".into());
    }
    if full.contains(char::is_whitespace) {
        return Err("the address has a space in it".into());
    }
    Ok(full)
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read or write the settings file: {0}")]
    Io(#[from] std::io::Error),
    #[error("the settings file is damaged: {0}")]
    Format(#[from] serde_json::Error),
    #[error(transparent)]
    Protect(#[from] vk_protect::ProtectError),
}

/// Where settings live: %ProgramData%\Vahikosha\Connector on Windows.
pub fn default_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        base.join("Vahikosha").join("Connector")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("./vk-connector-data")
    }
}

pub struct Store {
    path: PathBuf,
    /// Allow storing the secret without OS protection (developer machines and tests only).
    pub insecure: bool,
}

impl Store {
    pub fn new(dir: &Path, insecure: bool) -> Self {
        Self {
            path: dir.join("connector.json"),
            insecure,
        }
    }

    pub fn load(&self) -> Result<Config, ConfigError> {
        match std::fs::read(&self.path) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Write atomically: a new file, flushed, then renamed over the old one.
    pub fn save(&self, cfg: &Config) -> Result<(), ConfigError> {
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = self.path.with_extension("json.new");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&serde_json::to_vec_pretty(cfg)?)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn protect_secret(&self, secret: &str) -> Result<String, ConfigError> {
        Ok(B64.encode(vk_protect::protect(
            secret.as_bytes(),
            SECRET_PURPOSE,
            self.insecure,
        )?))
    }

    pub fn secret(&self, link: &Link) -> Result<String, ConfigError> {
        let blob = B64
            .decode(&link.secret_protected)
            .map_err(|_| vk_protect::ProtectError::Unprotect)?;
        let raw = vk_protect::unprotect(&blob, SECRET_PURPOSE, self.insecure)?;
        String::from_utf8(raw).map_err(|_| vk_protect::ProtectError::Unprotect.into())
    }
}

#[cfg(test)]
mod address_tests {
    use super::*;

    #[test]
    fn addresses_are_tidied() {
        assert_eq!(
            normalise_address(" app.vahikosha.space/ ").unwrap(),
            "https://app.vahikosha.space"
        );
        assert_eq!(
            normalise_address("https://app.vahikosha.in").unwrap(),
            "https://app.vahikosha.in"
        );
        assert!(normalise_address("http://example.com").is_err());
        assert!(normalise_address("http://127.0.0.1:8480").is_ok());
        assert!(normalise_address("").is_err());
        assert_eq!(Config::default().server_address(), DEFAULT_SERVER);
    }
}
