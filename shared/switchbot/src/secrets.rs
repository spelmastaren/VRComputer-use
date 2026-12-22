//! Stores secrets in private files.
//!
//! The files are on the encrypted partition of the Arch system, which has no key ring service.

use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub struct Secrets {
    dir: PathBuf,
}

impl Secrets {
    pub fn open() -> Result<Self> {
        let config = dirs::config_dir().context("hittar ingen konfigurationsmapp")?;
        Ok(Self::in_dir(config.join("vrcu")))
    }

    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn get(&self, name: &str) -> Result<Option<String>> {
        let path = self.path(name);
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("kan inte läsa {}", path.display())),
        }
    }

    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        let path = self.path(name);
        write_private(&path, value.as_bytes())
            .with_context(|| format!("kan inte spara {}", path.display()))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.secret"))
    }
}

/// Writes a file that only the current user can read, replacing any old one in one step.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(path.parent().expect("path has a parent"))?;
    let temporary = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn round_trip_in_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Secrets::in_dir(dir.path().join("vrcu"));
        assert_eq!(store.get("host").unwrap(), None);
        store.set("host", "hemligt").unwrap();
        store.set("host", "nytt").unwrap();
        assert_eq!(store.get("host").unwrap().as_deref(), Some("nytt"));
        let mode = fs::metadata(store.path("host"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
