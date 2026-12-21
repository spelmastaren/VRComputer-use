//! Stores secrets in the system's secret store, or in a private file where there is none.
//!
//! The Arch system has no Secret Service, so there the file lives on its encrypted partition.
//! Set `VRCU_SECRET_STORE=file` to skip the secret store.
//!
//! Do not call this from async code: the Secret Service client blocks.

use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const SERVICE: &str = "vrcomputer-use";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    SecretStore,
    File(PathBuf),
}

pub struct Secrets {
    dir: PathBuf,
    use_keyring: bool,
}

impl Secrets {
    pub fn open() -> Result<Self> {
        let dir = dirs::config_dir()
            .context("hittar ingen konfigurationsmapp")?
            .join("vrcu");
        let use_keyring = std::env::var("VRCU_SECRET_STORE").as_deref() != Ok("file");
        Ok(Self { dir, use_keyring })
    }

    /// Uses only files in `dir`.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            use_keyring: false,
        }
    }

    pub fn get(&self, name: &str) -> Result<Option<String>> {
        // A file exists only if the secret store was missing when the secret was saved.
        let path = self.path(name);
        match fs::read_to_string(&path) {
            Ok(text) => return Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("kan inte läsa {}", path.display())),
        }
        Ok(self.entry(name).and_then(|entry| entry.get_password().ok()))
    }

    pub fn set(&self, name: &str, value: &str) -> Result<Location> {
        let path = self.path(name);
        if let Some(entry) = self.entry(name) {
            if entry.set_password(value).is_ok() {
                remove_if_present(&path)?;
                return Ok(Location::SecretStore);
            }
        }
        write_private(&path, value.as_bytes())
            .with_context(|| format!("kan inte spara {}", path.display()))?;
        Ok(Location::File(path))
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        if let Some(entry) = self.entry(name) {
            let _ = entry.delete_credential();
        }
        remove_if_present(&self.path(name))
    }

    fn entry(&self, name: &str) -> Option<keyring::Entry> {
        self.use_keyring
            .then(|| keyring::Entry::new(SERVICE, name).ok())
            .flatten()
    }

    fn path(&self, name: &str) -> PathBuf {
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.dir.join(format!("{safe}.secret"))
    }
}

fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Writes a file that only the current user can read, replacing any old one in one step.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(path.parent().expect("path has a parent"))?;
    let temporary = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_in_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Secrets::in_dir(dir.path().join("vrcu"));
        assert_eq!(store.get("host/a:1").unwrap(), None);
        let Location::File(path) = store.set("host/a:1", "hemligt").unwrap() else {
            panic!()
        };
        store.set("host/a:1", "nytt").unwrap();
        assert_eq!(store.get("host/a:1").unwrap().as_deref(), Some("nytt"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        store.delete("host/a:1").unwrap();
        assert!(!path.exists());
        assert_eq!(store.get("host/a:1").unwrap(), None);
    }
}
