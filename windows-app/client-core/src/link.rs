//! The saved link from this PC to its office server: where it is, which certificate to trust,
//! and this PC's device ID there. Written atomically so a crash never leaves half a file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{ClientError, Endpoint};

const LINK_FILE: &str = "server-link.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedLink {
    pub endpoint: Endpoint,
    pub device_id: String,
    pub workspace_name: Option<String>,
    /// "pending" until the Owner approves this PC, then "active".
    pub status: String,
    pub last_login_id: Option<String>,
}

pub struct LinkStore {
    path: PathBuf,
}

impl LinkStore {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(LINK_FILE),
        }
    }

    pub fn load(&self) -> Result<Option<SavedLink>, ClientError> {
        match fs::read(&self.path) {
            Ok(b) => serde_json::from_slice(&b)
                .map(Some)
                .map_err(|e| ClientError::Decode(format!("server link file: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, link: &SavedLink) -> Result<(), ClientError> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let mut f = fs::File::create(&tmp)?;
        f.write_all(
            &serde_json::to_vec_pretty(link).map_err(|e| ClientError::Decode(e.to_string()))?,
        )?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn forget(&self) -> Result<(), ClientError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_forget() {
        let d = tempfile::tempdir().unwrap();
        let s = LinkStore::new(d.path());
        assert_eq!(s.load().unwrap(), None);
        let l = SavedLink {
            endpoint: Endpoint::lan("192.168.1.20", 8471, &"ab".repeat(32)),
            device_id: "dev1".into(),
            workspace_name: Some("Demo".into()),
            status: "pending".into(),
            last_login_id: None,
        };
        s.save(&l).unwrap();
        assert_eq!(s.load().unwrap(), Some(l));
        s.forget().unwrap();
        assert_eq!(s.load().unwrap(), None);
    }
}
