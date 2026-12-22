//! How the window and the command line talk to the running host.
//!
//! One JSON line each way over 127.0.0.1. The secret is in a file, which keeps
//! web pages and other accounts on the computer out.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use vrcu_protocol::{Monitor, Role, SteamvrState};

use crate::app::Parts;
use crate::store::{random_hex, write_atomic};
use crate::sunshine::Status as SunshineStatus;

const MAX_REQUEST: u64 = 64 * 1024;
/// Opening pairing includes asking our server.
const ANSWER_TIME: Duration = Duration::from_secs(20);
const STEAMVR_TIME: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize)]
struct Access {
    port: u16,
    secret: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    Status,
    StartPairing,
    CancelPairing,
    RemoveDevice {
        id: String,
    },
    /// With the setup code from our server, or none to stop using it.
    SetServer {
        code: Option<String>,
    },
    /// What a headset asks for, to find out why it does not work.
    StartSteamvr,
}

#[derive(Serialize, Deserialize)]
struct Request {
    secret: String,
    #[serde(flatten)]
    command: Command,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub monitors: Vec<MonitorReport>,
    pub devices: Vec<DeviceReport>,
    pub pairing: Option<Pairing>,
    /// The address of the server that helps devices find this computer.
    pub server: Option<String>,
    pub sunshine_installed: bool,
}

/// What to type on the new device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pairing {
    pub code: String,
    /// None when the code only works on this network.
    pub server: Option<String>,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorReport {
    pub monitor: Monitor,
    pub video: SunshineStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceReport {
    pub id: String,
    pub name: String,
    /// None until it has connected once.
    pub role: Option<Role>,
    pub connected: bool,
    /// The delay to the device and back.
    pub rtt_ms: Option<f64>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Ok(Report),
    Error(String),
}

/// Readable by everyone who may use the window, unlike the rest of the folder.
pub fn access_file(data_dir: &Path) -> PathBuf {
    data_dir.join("ui").join("access.json")
}

pub async fn serve(data_dir: &Path, parts: Parts) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let access = Access { port: listener.local_addr()?.port(), secret: random_hex::<32>() };
    let file = access_file(data_dir);
    std::fs::create_dir_all(file.parent().expect("has a folder"))?;
    write_atomic(&file, &serde_json::to_vec(&access)?)?;
    let secret: Arc<str> = access.secret.into();
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let (parts, secret) = (parts.clone(), secret.clone());
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            let mut read = tokio::io::BufReader::new(read.take(MAX_REQUEST));
            tokio::time::timeout(Duration::from_secs(5), read.read_line(&mut line)).await??;
            let Ok(request) = serde_json::from_str::<Request>(&line) else { return Ok(()) };
            if request.secret != *secret {
                return Ok(());
            }
            let answer = match parts.perform(request.command).await {
                Ok(()) => Answer::Ok(parts.report()),
                Err(e) => Answer::Error(format!("{e:#}")),
            };
            write.write_all(format!("{}\n", serde_json::to_string(&answer)?).as_bytes()).await?;
            anyhow::Ok(())
        });
    }
}

impl Parts {
    async fn perform(&self, command: Command) -> Result<()> {
        match command {
            Command::Status => {}
            Command::StartSteamvr => {
                let outcome = self.steamvr.start().await;
                let (problem, message) = (outcome.problem.unwrap_or_default(), outcome.message.unwrap_or_default());
                ensure!(outcome.state == SteamvrState::Ready, "{problem}: {message}");
            }
            Command::StartPairing => drop(self.net.open_pairing().await?),
            Command::CancelPairing => self.net.close_pairing().await,
            Command::RemoveDevice { id } => {
                let peer =
                    self.hub.with_store(|s| s.devices().iter().find(|d| d.id == id).and_then(|d| d.peer.clone()));
                if let Some(peer) = peer {
                    self.net.remove(&peer)?;
                }
                self.hub.remove_device(&id)?;
            }
            Command::SetServer { code } => {
                let address = self.net.set_server(code.as_deref()).await?;
                self.hub.with_store(|s| s.set_server(address))?;
            }
        }
        Ok(())
    }

    fn report(&self) -> Report {
        let pairing = self.net.code().map(|c| Pairing { code: c.code, server: c.server, problem: c.problem });
        let connected = self.hub.connected_devices();
        let video = self.sunshine.status();
        let (devices, server) = self.hub.with_store(|s| (s.devices().to_vec(), s.server().map(String::from)));
        Report {
            monitors: self
                .hub
                .monitors()
                .into_iter()
                .map(|monitor| MonitorReport {
                    video: video.get(&monitor.id).cloned().unwrap_or(SunshineStatus::Starting),
                    monitor,
                })
                .collect(),
            devices: devices
                .into_iter()
                .map(|d| DeviceReport {
                    connected: connected.contains(&d.id),
                    rtt_ms: d.peer.as_deref().and_then(|peer| self.net.rtt_ms(peer)),
                    id: d.id,
                    name: d.name,
                    role: d.role,
                })
                .collect(),
            pairing,
            server,
            sunshine_installed: self.has_sunshine,
        }
    }
}

/// Asks the running host to do something.
pub fn request(data_dirs: &[PathBuf], command: Command) -> Result<Report> {
    let mut last = anyhow!("the host is not running");
    for dir in data_dirs {
        let Ok(json) = std::fs::read(access_file(dir)) else { continue };
        match ask(&json, &command) {
            Ok(answer) => return answer,
            Err(e) => last = e.context("the host is not running"),
        }
    }
    Err(last)
}

fn ask(access: &[u8], command: &Command) -> Result<Result<Report>> {
    let access: Access = serde_json::from_slice(access)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, access.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
    stream.set_read_timeout(Some(if *command == Command::StartSteamvr { STEAMVR_TIME } else { ANSWER_TIME }))?;
    let request = Request { secret: access.secret, command: command.clone() };
    stream.write_all(format!("{}\n", serde_json::to_string(&request)?).as_bytes())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    Ok(match serde_json::from_str(&line).context("the host did not answer")? {
        Answer::Ok(report) => Ok(report),
        Answer::Error(e) => Err(anyhow!(e)),
    })
}
