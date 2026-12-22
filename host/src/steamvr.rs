//! Starts SteamVR on this computer when the headset asks for it.
//!
//! The work is done by `scripts/steamvr.ps1`, which prints one line of JSON.

use std::sync::{Arc, Mutex};

use serde::Deserialize;
use tokio::sync::watch;
use vrcu_protocol::{FromHost, SteamvrState};

use crate::platform::Platform;

pub const SCRIPT: &str = include_str!("../../scripts/steamvr.ps1");

/// How it went, in the same form as the script prints it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Outcome {
    pub state: SteamvrState,
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

impl Outcome {
    pub fn failed(problem: &str, message: impl Into<String>) -> Self {
        Self { state: SteamvrState::Failed, problem: Some(problem.into()), message: Some(message.into()) }
    }

    /// Reads what the script printed. Other lines can come from Windows.
    pub fn parse(output: &str) -> Self {
        let line = output.lines().rev().find_map(|line| serde_json::from_str(line.trim()).ok());
        line.unwrap_or_else(|| Self::failed("script_failed", "The SteamVR script gave no answer"))
    }
}

impl From<Outcome> for FromHost {
    fn from(Outcome { state, problem, message }: Outcome) -> Self {
        FromHost::Steamvr { state, problem, message }
    }
}

pub struct Steamvr {
    platform: Arc<dyn Platform>,
    running: Mutex<Option<watch::Receiver<Option<Outcome>>>>,
}

impl Steamvr {
    pub fn new(platform: Arc<dyn Platform>) -> Arc<Self> {
        Arc::new(Self { platform, running: Mutex::default() })
    }

    /// Starts SteamVR and waits for it. A second request joins the first.
    pub async fn start(&self) -> Outcome {
        let mut result = {
            let mut running = self.running.lock().unwrap();
            match &*running {
                // The sender is gone once the script has ended.
                Some(result) if result.has_changed().is_ok() => result.clone(),
                _ => {
                    let (done, result) = watch::channel(None);
                    let platform = self.platform.clone();
                    tokio::task::spawn_blocking(move || done.send(Some(platform.start_steamvr())));
                    running.insert(result).clone()
                }
            }
        };
        let outcome = match result.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone(),
            Err(_) => None,
        };
        outcome.unwrap_or_else(|| Outcome::failed("script_failed", "The SteamVR script could not run"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_scripts_answer() {
        assert_eq!(Outcome::parse("noise\r\n{\"state\":\"ready\"}\r\n").state, SteamvrState::Ready);
        let failed = Outcome::parse(r#"{"state":"failed","problem":"steam_missing","message":"No Steam"}"#);
        assert_eq!(failed, Outcome::failed("steam_missing", "No Steam"));
        assert_eq!(Outcome::parse("").problem.as_deref(), Some("script_failed"));
    }

    #[tokio::test]
    async fn two_requests_start_it_once_and_a_later_one_starts_it_again() {
        let mock = crate::platform::mock::Mock::default();
        let steamvr = Steamvr::new(Arc::new(mock.clone()));
        let (a, b) = tokio::join!(steamvr.start(), steamvr.start());
        assert_eq!((a.state, b.state), (SteamvrState::Ready, SteamvrState::Ready));
        assert_eq!(*mock.steamvr_starts.lock().unwrap(), 1);
        // Lets the finished one end.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        steamvr.start().await;
        assert_eq!(*mock.steamvr_starts.lock().unwrap(), 2);
    }
}
