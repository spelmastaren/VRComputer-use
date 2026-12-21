//! What a device remembers: its own key, the devices it is paired with and the server to use.
//! No IP address is ever an identity here. `last_addrs` is only a hint for a faster reconnect.

use std::{
    fs, io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use iroh::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize};

use crate::server::Setup;

/// How to reach the server that helps two devices find each other. See `server/README.md`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Relay {
    #[serde(alias = "relay_url")]
    pub url: String,
    /// UDP port that tells a device which address it has on the internet.
    #[serde(default = "default_discovery_port")]
    pub discovery_port: u16,
    /// The only certificate authority to trust for this server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_pem: Option<String>,
}

fn default_discovery_port() -> u16 {
    7842
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Peer {
    pub id: EndpointId,
    pub name: String,
    /// True when this device opens the connection (client and headset). The host only answers.
    pub dial: bool,
    #[serde(default)]
    pub last_addrs: Vec<std::net::SocketAddr>,
}

#[derive(Serialize, Deserialize)]
pub struct State {
    secret: String,
    #[serde(default)]
    pub relay: Option<Relay>,
    /// Only on the host: the right to open pairing windows and to list devices on the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<Setup>,
    #[serde(default)]
    pub peers: Vec<Peer>,
    #[serde(skip)]
    path: PathBuf,
}

impl State {
    /// Loads `link.json` in `dir`, or creates it with a new key.
    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join("link.json");
        match fs::read(&path) {
            Ok(bytes) => {
                // Never replace an unreadable file: a new key would silently undo every pairing.
                let mut state: State = serde_json::from_slice(&bytes)
                    .with_context(|| format!("{} is damaged", path.display()))?;
                state.path = path;
                state.secret()?;
                Ok(state)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_all(dir)?;
                let state = State {
                    secret: hex(&SecretKey::generate().to_bytes()),
                    relay: None,
                    setup: None,
                    peers: vec![],
                    path,
                };
                state.save()?;
                Ok(state)
            }
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn secret(&self) -> Result<SecretKey> {
        let bytes = unhex(&self.secret).context("the key in link.json is damaged")?;
        Ok(SecretKey::from_bytes(&bytes))
    }

    pub fn put_peer(&mut self, peer: Peer) {
        self.peers.retain(|p| p.id != peer.id);
        self.peers.push(peer);
    }

    /// Writes to a temporary file first, so a power cut cannot leave half a file.
    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

impl State {
    /// Uses the server that this setup code belongs to, or none.
    pub fn use_server(&mut self, setup: Option<Setup>) -> Result<()> {
        self.relay = setup.as_ref().map(Setup::relay);
        self.setup = setup;
        self.save()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_survives_reopening_and_damage_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let id = State::open(dir.path()).unwrap().secret().unwrap().public();
        assert_eq!(State::open(dir.path()).unwrap().secret().unwrap().public(), id);

        let file = dir.path().join("link.json");
        fs::write(&file, "{ broken").unwrap();
        assert!(State::open(dir.path()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ broken");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_read_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        State::open(dir.path()).unwrap();
        let mode = fs::metadata(dir.path().join("link.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
