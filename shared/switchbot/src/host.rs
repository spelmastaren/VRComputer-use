//! The host this device is paired with, and what can be known about it.

use crate::secrets::Secrets;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Port of the host app's control channel.
pub const CONTROL_PORT: u16 = 47800;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostState {
    /// Connected to the host.
    Ready,
    /// The PC is on, but this device cannot connect to it, for this reason.
    OnButUnreachable(String),
    /// The host has removed this device, so it cannot say whether the PC is on.
    NotPaired,
    /// The PC is off, as far as can be told from here. It can still be on with its internet down
    /// or without the host app, so a person must agree before a press.
    Off,
    /// Cannot tell, for example because this device has no network.
    Unknown(String),
}

const PAIRED_HOST: &str = "host";

/// Holds the login token, so it is stored as a secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedHost {
    /// The host's permanent key. It works from any network, whatever the IP address.
    pub id: String,
    pub token: String,
    pub cert_sha256: String,
    /// Ports of the Sunshine instances that Moonlight on this device is paired with.
    #[serde(default)]
    pub sunshine_ports: Vec<u16>,
}

impl PairedHost {
    pub fn load(secrets: &Secrets) -> Result<Option<Self>> {
        let Some(text) = secrets.get(PAIRED_HOST)? else {
            return Ok(None);
        };
        serde_json::from_str(&text)
            .map(Some)
            .context("den sparade värddatorn är trasig, parkoppla igen")
    }

    pub fn save(&self, secrets: &Secrets) -> Result<()> {
        secrets.set(PAIRED_HOST, &serde_json::to_string(self)?)
    }
}
