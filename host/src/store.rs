//! What the host remembers: paired devices, its certificate and Sunshine details.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vrcu_protocol::Role;

/// Away from Sunshine's own 47989, so a separate Sunshine can keep running.
const FIRST_SUNSHINE_PORT: u16 = 48100;
/// One instance uses ports from 5 below to 21 above its base port.
const SUNSHINE_PORT_STEP: u16 = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// What it last connected as.
    #[serde(default)]
    pub role: Option<Role>,
    /// Its permanent key, unless it was paired over a direct connection.
    #[serde(default)]
    pub peer: Option<String>,
    /// Only a hash is kept, so reading this file does not give access.
    token_sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    devices: Vec<Device>,
    /// The hash of the token that the next paired device has been promised.
    promised_token: Option<String>,
    /// The address of the server that helps devices find this computer.
    pub server: Option<String>,
    /// Kept per monitor, so Moonlight pairings stay valid.
    sunshine_ports: BTreeMap<String, u16>,
    sunshine_display_ids: BTreeMap<String, String>,
    sunshine_password: String,
}

pub struct Store {
    dir: PathBuf,
    data: Data,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn random_hex<const N: usize>() -> String {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system has no random numbers");
    hex(&bytes)
}

/// Replaces the file in one step, so a crash can't leave half of it.
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let temporary = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary).with_context(|| format!("writing {}", temporary.display()))?;
    std::io::Write::write_all(&mut file, contents)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path).with_context(|| format!("replacing {}", path.display()))
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join("host.json");
        let mut data: Data = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).with_context(|| format!("{} is damaged", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Data::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        if data.sunshine_password.is_empty() {
            data.sunshine_password = random_hex::<16>();
        }
        let store = Self { dir: dir.into(), data };
        store.save()?;
        Ok(store)
    }

    fn save(&self) -> Result<()> {
        write_atomic(&self.dir.join("host.json"), &serde_json::to_vec_pretty(&self.data)?)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn devices(&self) -> &[Device] {
        &self.data.devices
    }

    fn add(&mut self, name: &str, role: Option<Role>, peer: Option<String>, token_sha256: String) -> Result<Device> {
        let device = Device { id: random_hex::<8>(), name: clean_name(name), role, peer, token_sha256 };
        let before = self.data.devices.clone();
        // Pairing the same device again replaces it.
        self.data.devices.retain(|d| d.peer.is_none() || d.peer != device.peer);
        self.data.devices.push(device.clone());
        if let Err(e) = self.save() {
            self.data.devices = before;
            return Err(e);
        }
        Ok(device)
    }

    /// Returns the new device and its token, which is not stored.
    pub fn add_device(&mut self, name: &str, role: Role) -> Result<(Device, String)> {
        let token = random_hex::<32>();
        Ok((self.add(name, Some(role), None, sha256_hex(token.as_bytes()))?, token))
    }

    /// Makes a token that belongs to whichever device pairs next. It is
    /// saved, since that device may not connect until much later.
    pub fn promise_token(&mut self) -> Result<String> {
        let token = random_hex::<32>();
        self.data.promised_token = Some(sha256_hex(token.as_bytes()));
        self.save()?;
        Ok(token)
    }

    pub fn is_promised(&self, token: &str) -> bool {
        self.data.promised_token.as_ref() == Some(&sha256_hex(token.as_bytes()))
    }

    /// Gives the promised token to a device that has paired.
    pub fn keep_promise(&mut self, name: &str, peer: &str) -> Result<()> {
        if let Some(token) = self.data.promised_token.take() {
            self.add(name, None, Some(peer.into()), token)?;
        }
        Ok(())
    }

    pub fn set_role(&mut self, id: &str, role: Role) -> Result<()> {
        match self.data.devices.iter_mut().find(|d| d.id == id && d.role != Some(role)) {
            Some(device) => device.role = Some(role),
            None => return Ok(()),
        }
        self.save()
    }

    pub fn server(&self) -> Option<&str> {
        self.data.server.as_deref()
    }

    pub fn set_server(&mut self, address: Option<String>) -> Result<()> {
        self.data.server = address;
        self.save()
    }

    pub fn find_device(&self, token: &str) -> Option<&Device> {
        let hash = sha256_hex(token.as_bytes());
        self.data.devices.iter().find(|d| d.token_sha256 == hash)
    }

    pub fn remove_device(&mut self, id: &str) -> Result<()> {
        self.data.devices.retain(|d| d.id != id);
        self.save()
    }

    pub fn sunshine_password(&self) -> &str {
        &self.data.sunshine_password
    }

    pub fn sunshine_port(&mut self, monitor: &str) -> Result<u16> {
        if let Some(port) = self.data.sunshine_ports.get(monitor) {
            return Ok(*port);
        }
        let port = (0..)
            .map(|n| FIRST_SUNSHINE_PORT + n * SUNSHINE_PORT_STEP)
            .take_while(|p| *p < 60000)
            .find(|p| !self.data.sunshine_ports.values().any(|used| used == p))
            .context("no free Sunshine ports")?;
        self.data.sunshine_ports.insert(monitor.into(), port);
        self.save()?;
        Ok(port)
    }

    pub fn sunshine_display_id(&self, monitor: &str) -> Option<&str> {
        self.data.sunshine_display_ids.get(monitor).map(String::as_str)
    }

    pub fn set_sunshine_display_id(&mut self, monitor: &str, id: &str) -> Result<()> {
        self.data.sunshine_display_ids.insert(monitor.into(), id.into());
        self.save()
    }
}

/// Names come from other devices and are shown on screen.
pub fn clean_name(name: &str) -> String {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() {
        "Namnlös enhet".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_devices_and_ports_without_storing_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let (device, token) = store.add_device("Quest\n3", Role::Vr).unwrap();
        let a = store.sunshine_port("a").unwrap();
        let b = store.sunshine_port("b").unwrap();
        assert!(b - a >= 27);

        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.find_device(&token).unwrap().name, "Quest3");
        assert!(store.find_device("wrong").is_none());
        assert_eq!((store.sunshine_port("b").unwrap(), store.sunshine_port("a").unwrap()), (b, a));
        assert!(!std::fs::read_to_string(dir.path().join("host.json")).unwrap().contains(&token));

        store.remove_device(&device.id).unwrap();
        assert!(Store::open(dir.path()).unwrap().find_device(&token).is_none());
    }

    #[test]
    fn a_damaged_file_is_reported_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("host.json"), "{").unwrap();
        assert!(Store::open(dir.path()).is_err());
        assert_eq!(std::fs::read_to_string(dir.path().join("host.json")).unwrap(), "{");
    }
}
