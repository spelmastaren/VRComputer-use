//! The rules for when the Bot may be pressed.

use crate::host::HostState;
use crate::secrets::{Location, Secrets};
use crate::switchbot::{Client, Credentials, Error};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long a PC gets to start before another press is allowed.
pub const BOOT_TIME: Duration = Duration::from_secs(180);
const SECRET_NAME: &str = "switchbot";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(flatten)]
    pub credentials: Credentials,
    pub device_id: String,
}

impl Config {
    pub fn load(secrets: &Secrets) -> Result<Option<Self>> {
        let Some(text) = secrets.get(SECRET_NAME)? else {
            return Ok(None);
        };
        serde_json::from_str(&text)
            .map(Some)
            .context("sparade SwitchBot-uppgifter är trasiga")
    }

    pub fn save(&self, secrets: &Secrets) -> Result<Location> {
        anyhow::ensure!(
            !self.credentials.token.is_empty()
                && !self.credentials.secret.is_empty()
                && !self.device_id.is_empty(),
            "token, secret och device_id måste alla vara ifyllda"
        );
        secrets.set(SECRET_NAME, &serde_json::to_string(self)?)
    }
}

#[derive(Debug)]
pub enum PressError {
    /// The PC answers, or we cannot tell whether it is off.
    NotOff(HostState),
    /// This device pressed recently, so the PC may still be starting.
    JustPressed {
        wait: Duration,
    },
    SwitchBot(Error),
    Internal(anyhow::Error),
}

impl fmt::Display for PressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PressError::NotOff(HostState::Unknown(why)) => {
                write!(f, "kan inte avgöra om datorn är av, trycker inte: {why}")
            }
            PressError::NotOff(HostState::NotPaired) => {
                f.write_str("datorn känner inte igen den här enheten, parkoppla igen")
            }
            PressError::NotOff(_) => f.write_str("datorn är redan på, ett tryck kan stänga av den"),
            PressError::JustPressed { wait } => write!(
                f,
                "Boten tryckte nyss och datorn kan hålla på att starta, vänta {} s",
                wait.as_secs().max(1)
            ),
            PressError::SwitchBot(e) => e.fmt(f),
            PressError::Internal(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for PressError {}

/// Remembers the last press, also between runs.
pub struct PressLog(PathBuf);

impl PressLog {
    pub fn open() -> Result<Self> {
        let dir = dirs::state_dir()
            .or_else(dirs::data_local_dir)
            .context("hittar ingen mapp för tillstånd")?;
        Ok(Self(dir.join("vrcu").join("last-press")))
    }

    pub fn at(path: impl AsRef<Path>) -> Self {
        Self(path.as_ref().to_path_buf())
    }

    fn remaining(&self) -> Option<Duration> {
        let pressed = fs::metadata(&self.0).ok()?.modified().ok()?;
        // A time in the future means the clock was changed. Then we cannot know, so ignore it.
        let age = SystemTime::now().duration_since(pressed).ok()?;
        BOOT_TIME.checked_sub(age).filter(|left| !left.is_zero())
    }

    fn record(&self) -> Result<()> {
        if let Some(dir) = self.0.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&self.0, b"pressed\n").context("kan inte spara tidpunkten för trycket")
    }

    fn forget(&self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Presses the Bot once, if `state` (a fresh check) and the press log allow it.
///
/// Only pass `Off` in place of `Unknown` when the user has said that the PC is off.
pub fn press_once(
    state: HostState,
    log: &PressLog,
    client: &Client,
    device_id: &str,
) -> Result<(), PressError> {
    if state != HostState::Off {
        return Err(PressError::NotOff(state));
    }
    if let Some(wait) = log.remaining() {
        return Err(PressError::JustPressed { wait });
    }
    // Recorded before the call: if we crash or lose the answer, the press may still have happened.
    log.record().map_err(PressError::Internal)?;
    client.press(device_id).map_err(|e| {
        if matches!(e, Error::Rejected(_)) {
            log.forget();
        }
        PressError::SwitchBot(e)
    })
}
