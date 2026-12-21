//! Runs one Sunshine per monitor.
//!
//! Sunshine streams a single display, so every monitor gets its own instance
//! with its own port, settings and Moonlight pairings.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

use crate::hub::Hub;
use crate::platform::Display;
use crate::store::{clean_name, write_atomic};

const USER: &str = "vrcu";
const PROBE_PORT: u16 = 47900;
const DEVICES_MARKER: &str = "Currently available display devices:";
const APPROVAL_TIME: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "message")]
pub enum Status {
    Starting,
    Running,
    Failed(String),
}

/// None for the executable means that the app runs without video (mock mode).
pub struct Sunshine {
    exe: Option<PathBuf>,
    /// Accept video connections only from this computer.
    private: bool,
    hub: Arc<Hub>,
    dir: PathBuf,
    http: reqwest::Client,
    wanted: tokio::sync::watch::Sender<Vec<Display>>,
    status: Mutex<BTreeMap<String, Status>>,
}

pub fn find_executable() -> Option<PathBuf> {
    ["ProgramW6432", "ProgramFiles"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|dir| Path::new(&dir).join("Sunshine").join("sunshine.exe"))
        .find(|exe| exe.exists())
}

#[derive(Deserialize)]
struct SunshineDisplay {
    device_id: String,
    display_name: String,
}

/// Sunshine prints its displays as JSON when it starts. Returns None until the
/// whole list is in the log.
fn parse_displays(log: &str) -> Option<Vec<SunshineDisplay>> {
    let list = &log[log.rfind(DEVICES_MARKER)? + DEVICES_MARKER.len()..];
    serde_json::Deserializer::from_str(list).into_iter().next()?.ok()
}

fn config(dir: &Path, launch: &Launch, private: bool) -> String {
    let Launch { name, port, display, audio, .. } = *launch;
    let path = |file: &str| dir.join(file).display().to_string();
    let entries = [
        ("sunshine_name", name.replace(['\n', '\r', '#'], " ")),
        ("port", port.to_string()),
        ("output_name", display.into()),
        ("stream_audio", if audio { "enabled" } else { "disabled" }.into()),
        // Mouse and keyboard only come through the control channel, which
        // knows whose turn it is. Gamepads still go through Sunshine.
        ("mouse", "disabled".into()),
        ("keyboard", "disabled".into()),
        ("dd_configuration_option", "disabled".into()),
        ("upnp", "disabled".into()),
        ("origin_web_ui_allowed", "pc".into()),
        ("system_tray", "disabled".into()),
        ("file_state", path("state.json")),
        ("credentials_file", path("credentials.json")),
        ("file_apps", path("apps.json")),
        ("log_path", path("sunshine.log")),
        ("pkey", path("key.pem")),
        ("cert", path("cert.pem")),
    ];
    // Devices reach it through the link, which ends on this computer.
    let bind = private.then(|| ("bind_address", "127.0.0.1".to_owned()));
    entries.iter().chain(&bind).map(|(key, value)| format!("{key} = {value}\n")).collect()
}

struct Launch<'a> {
    folder: &'a str,
    name: &'a str,
    port: u16,
    display: &'a str,
    audio: bool,
}

impl Sunshine {
    pub fn new(exe: Option<PathBuf>, private: bool, hub: Arc<Hub>) -> Result<Arc<Self>> {
        let dir = hub.with_store(|s| s.dir().join("sunshine"));
        let http = reqwest::Client::builder()
            // Sunshine signs its own certificate. Requests only go to 127.0.0.1.
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Arc::new(Self {
            exe,
            private,
            hub,
            dir,
            http,
            wanted: tokio::sync::watch::channel(Vec::new()).0,
            status: Mutex::default(),
        }))
    }

    pub fn status(&self) -> BTreeMap<String, Status> {
        self.status.lock().unwrap().clone()
    }

    pub fn set_displays(&self, displays: Vec<Display>) {
        // Moving a monitor or changing its resolution does not need a restart,
        // and games change resolution often.
        let key = |displays: &[Display]| {
            displays.iter().map(|d| (d.id.clone(), d.device.clone(), d.primary)).collect::<Vec<_>>()
        };
        self.wanted.send_if_modified(|current| {
            let changed = key(current) != key(&displays);
            if changed {
                *current = displays;
            }
            changed
        });
    }

    /// Keeps the instances in step with the monitors. Never returns.
    pub async fn run(self: Arc<Self>) {
        let mut wanted = self.wanted.subscribe();
        loop {
            let displays = wanted.borrow_and_update().clone();
            *self.status.lock().unwrap() = displays.iter().map(|d| (d.id.clone(), Status::Starting)).collect();
            tokio::select! {
                // Dropping the work stops its Sunshine processes.
                _ = self.run_all(&displays) => unreachable!("runs until cancelled"),
                changed = wanted.changed() => changed.expect("self holds the sender"),
            }
        }
    }

    async fn run_all(&self, displays: &[Display]) {
        if self.exe.is_some() {
            while let Err(e) = self.learn_display_ids(displays).await {
                tracing::error!("finding Sunshine's displays: {e:#}");
                for display in displays {
                    self.set_status(display, Status::Failed(format!("{e:#}")));
                }
                sleep(Duration::from_secs(15)).await;
            }
        }
        futures_util::future::join_all(displays.iter().map(|d| self.keep_running(d))).await;
        std::future::pending().await
    }

    fn set_status(&self, display: &Display, status: Status) {
        self.status.lock().unwrap().insert(display.id.clone(), status);
    }

    /// Sunshine has its own ids for displays, which it only tells in its log.
    async fn learn_display_ids(&self, displays: &[Display]) -> Result<()> {
        let unknown = |hub: &Hub| hub.with_store(|s| displays.iter().any(|d| s.sunshine_display_id(&d.id).is_none()));
        if !unknown(&self.hub) {
            return Ok(());
        }
        let launch = Launch { folder: "probe", name: "Probe", port: PROBE_PORT, display: "", audio: false };
        let mut child = self.launch(&launch).await?;
        let found = timeout(Duration::from_secs(30), async {
            loop {
                sleep(Duration::from_millis(250)).await;
                let log = std::fs::read(self.dir.join("probe/sunshine.log")).unwrap_or_default();
                if let Some(found) = parse_displays(&String::from_utf8_lossy(&log)) {
                    return Ok(found);
                }
                if let Some(status) = child.try_wait()? {
                    bail!("Sunshine stopped at once ({status})");
                }
            }
        })
        .await
        .context("Sunshine did not list its displays")??;
        child.kill().await?;
        for display in displays {
            if let Some(match_) = found.iter().find(|f| f.display_name == display.device) {
                self.hub.with_store(|s| s.set_sunshine_display_id(&display.id, &match_.device_id))?;
            }
        }
        ensure!(!unknown(&self.hub), "Sunshine does not see every monitor");
        Ok(())
    }

    /// Starts the monitor's instance, and starts it again whenever it stops.
    async fn keep_running(&self, display: &Display) {
        if self.exe.is_none() {
            return self.set_status(display, Status::Running);
        }
        let mut wait = Duration::from_secs(1);
        loop {
            let started = Instant::now();
            let e = match self.run_once(display).await {
                Ok(()) => anyhow::anyhow!("Sunshine stopped"),
                Err(e) => e,
            };
            let monitor = &display.name;
            tracing::warn!(monitor, "{e:#}");
            self.set_status(display, Status::Failed(format!("{e:#}")));
            if started.elapsed() > Duration::from_secs(60) {
                wait = Duration::from_secs(1);
            }
            sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(60));
        }
    }

    async fn run_once(&self, display: &Display) -> Result<()> {
        let (port, id) = self.hub.with_store(|s| {
            anyhow::Ok((s.sunshine_port(&display.id)?, s.sunshine_display_id(&display.id).map(String::from)))
        })?;
        let launch = Launch {
            folder: &display.id,
            name: &display.name,
            port,
            display: &id.context("the monitor has no Sunshine id")?,
            audio: display.primary,
        };
        let mut child = self.launch(&launch).await?;
        loop {
            let exit = timeout(Duration::from_secs(1), child.wait()).await;
            if let Ok(status) = exit {
                bail!("Sunshine stopped ({})", status?);
            }
            // It answers here only once it is ready to stream.
            if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                self.set_status(display, Status::Running);
                let status = child.wait().await?;
                bail!("Sunshine stopped ({status})");
            }
        }
    }

    fn command(&self, conf: &Path) -> Result<Command> {
        let exe = self.exe.as_ref().context("Sunshine is not installed")?;
        let mut command = Command::new(exe);
        command.arg(conf).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        if let Some(dir) = exe.parent().filter(|d| !d.as_os_str().is_empty()) {
            command.current_dir(dir);
        }
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        Ok(command)
    }

    async fn launch(&self, launch: &Launch<'_>) -> Result<Child> {
        let dir = self.dir.join(launch.folder);
        std::fs::create_dir_all(&dir)?;
        let conf = dir.join("sunshine.conf");
        write_atomic(&conf, config(&dir, launch, self.private).as_bytes())?;
        write_atomic(&dir.join("apps.json"), json!({"env": {}, "apps": [{"name": "Desktop"}]}).to_string().as_bytes())?;
        // Otherwise the last run's list of displays could be read.
        match std::fs::remove_file(dir.join("sunshine.log")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).context("removing the old log"),
            _ => {}
        }
        if !dir.join("credentials.json").exists() {
            let password = self.hub.with_store(|s| s.sunshine_password().to_owned());
            let set = self.command(&conf)?.args(["--creds", USER, &password]).status();
            let status = timeout(Duration::from_secs(20), set).await.context("setting Sunshine's password")??;
            ensure!(dir.join("credentials.json").exists(), "Sunshine did not save its password ({status})");
        }
        self.command(&conf)?.spawn().context("starting Sunshine")
    }

    /// Gives Sunshine the PIN that a Moonlight client at `peer` is pairing with.
    pub async fn approve_pairing(&self, port: u16, pin: &str, name: &str, peer: IpAddr) -> Result<()> {
        ensure!(pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit()), "the Moonlight PIN must be 4 digits");
        ensure!(self.exe.is_some(), "the host runs without Sunshine");
        let name = clean_name(name);
        let password = self.hub.with_store(|s| s.sunshine_password().to_owned());
        approve(&self.http, &format!("https://127.0.0.1:{}/api/pin", port + 1), &password, pin, &name, peer).await
    }
}

/// The client may start pairing slightly after it has sent us the PIN, so this
/// keeps trying for a while.
async fn approve(http: &reqwest::Client, url: &str, password: &str, pin: &str, name: &str, peer: IpAddr) -> Result<()> {
    let deadline = Instant::now() + APPROVAL_TIME;
    loop {
        let listed = http.get(url).basic_auth(USER, Some(password)).send().await?;
        let body = if listed.status() == reqwest::StatusCode::NOT_FOUND {
            // Older Sunshine has no list, and gives the PIN to whoever is waiting.
            Some(json!({"pin": pin, "name": name}))
        } else {
            let list: Value = listed.error_for_status()?.json().await?;
            let ours = |p: &&Value| {
                p["address"].as_str().and_then(|a| a.parse::<IpAddr>().ok()).map(|a| a.to_canonical())
                    == Some(peer.to_canonical())
            };
            let waiting = list["pairings"].as_array().and_then(|all| all.iter().rfind(ours));
            waiting.map(|p| json!({"pairing_id": p["id"], "pin": pin, "name": name}))
        };
        if let Some(body) = body {
            let answer: Value = http
                .post(url)
                .basic_auth(USER, Some(password))
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            if answer["status"] == true || answer["status"] == "true" {
                return Ok(());
            }
        }
        ensure!(Instant::now() < deadline, "Moonlight did not start pairing in time");
        sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn reads_the_displays_from_a_sunshine_log() {
        let list = r#"[
          {"device_id": "{aa}", "display_name": "", "friendly_name": "off", "info": null},
          {"device_id": "{bb}", "display_name": "\\\\.\\DISPLAY1", "friendly_name": "ROG",
           "info": {"origin_point": {"x": 0, "y": 0}, "primary": true}}
        ]"#;
        let log = format!("[t]: Info: Sunshine version\n[t]: Info: {DEVICES_MARKER}\n{list}\n[t]: Info: next [1]\n");
        let displays = parse_displays(&log).unwrap();
        assert_eq!(displays.len(), 2);
        assert_eq!((&*displays[1].device_id, &*displays[1].display_name), ("{bb}", r"\\.\DISPLAY1"));
        assert!(parse_displays(&log[..log.find("ROG").unwrap()]).is_none(), "half a list is not a list");
        assert!(parse_displays("nothing yet").is_none());
    }

    #[test]
    fn a_monitor_name_cannot_add_settings() {
        let config = {
            let name = "Evil\nupnp = enabled";
            config(Path::new("d"), &Launch { folder: "f", name, port: 48100, display: "{bb}", audio: true }, true)
        };
        assert_eq!(config.lines().filter(|l| l.starts_with("upnp")).count(), 1);
        assert!(config.contains("output_name = {bb}\n") && config.contains("stream_audio = enabled\n"));
        assert!(config.contains("bind_address = 127.0.0.1\n"));
    }

    /// A stand-in for Sunshine's web API that gives one answer per request.
    async fn api(answers: Vec<(u16, &'static str)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/pin", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = String::new();
                let mut buffer = [0; 4096];
                while !request.contains("\r\n\r\n") || (request.starts_with("POST") && !request.ends_with('}')) {
                    let n = stream.read(&mut buffer).await.unwrap();
                    request.push_str(std::str::from_utf8(&buffer[..n]).unwrap());
                }
                let length = body.len();
                let answer =
                    format!("HTTP/1.1 {status} X\r\nconnection: close\r\ncontent-length: {length}\r\n\r\n{body}");
                stream.write_all(answer.as_bytes()).await.unwrap();
                requests.push(request);
            }
            requests
        });
        (url, task)
    }

    #[tokio::test]
    async fn approves_only_the_pairing_from_the_same_device() {
        let (url, task) = api(vec![
            (200, r#"{"pairings":[{"id":"stranger","address":"10.0.0.9"}]}"#),
            (200, r#"{"pairings":[{"id":"ours","address":"10.0.0.2"},{"id":"stranger","address":"10.0.0.9"}]}"#),
            (200, r#"{"status":true}"#),
        ])
        .await;
        let peer = "::ffff:10.0.0.2".parse().unwrap();
        approve(&reqwest::Client::new(), &url, "pw", "1234", "Quest", peer).await.unwrap();
        let requests = task.await.unwrap();
        assert!(requests[2].contains(r#""pairing_id":"ours""#), "{}", requests[2]);
    }

    #[tokio::test]
    async fn supports_sunshine_without_a_pairing_list() {
        let (url, task) = api(vec![(404, ""), (200, r#"{"status":"true"}"#)]).await;
        let peer = "10.0.0.2".parse().unwrap();
        approve(&reqwest::Client::new(), &url, "pw", "1234", "Quest", peer).await.unwrap();
        assert!(task.await.unwrap()[1].contains(r#""pin":"1234""#));
    }
}
