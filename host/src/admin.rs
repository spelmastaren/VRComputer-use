//! How the window and the command line talk to the running host.
//!
//! One JSON line each way over 127.0.0.1. The secret is in a file, which keeps
//! web pages and other accounts on the computer out.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use vrcu_protocol::{Monitor, Role};

use crate::hub::Hub;
use crate::store::{random_hex, write_atomic};
use crate::sunshine::{Status as SunshineStatus, Sunshine};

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
    RemoveDevice { id: String },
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
    pub pairing: bool,
    /// Set in the answer to `StartPairing`.
    pub pin: Option<String>,
    pub sunshine_installed: bool,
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
    pub role: Role,
    pub connected: bool,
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

pub async fn serve(data_dir: &Path, hub: Arc<Hub>, sunshine: Arc<Sunshine>, has_sunshine: bool) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let access = Access { port: listener.local_addr()?.port(), secret: random_hex::<32>() };
    let file = access_file(data_dir);
    std::fs::create_dir_all(file.parent().expect("has a folder"))?;
    write_atomic(&file, &serde_json::to_vec(&access)?)?;
    let secret: Arc<str> = access.secret.into();
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let (hub, sunshine, secret) = (hub.clone(), sunshine.clone(), secret.clone());
        tokio::spawn(tokio::time::timeout(Duration::from_secs(5), async move {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            tokio::io::BufReader::new(read.take(4096)).read_line(&mut line).await?;
            let Ok(request) = serde_json::from_str::<Request>(&line) else { return Ok(()) };
            if request.secret != *secret {
                return Ok(());
            }
            let answer = match perform(request.command, &hub, &sunshine, has_sunshine) {
                Ok(report) => Answer::Ok(report),
                Err(e) => Answer::Error(format!("{e:#}")),
            };
            write.write_all(format!("{}\n", serde_json::to_string(&answer)?).as_bytes()).await?;
            anyhow::Ok(())
        }));
    }
}

fn perform(command: Command, hub: &Hub, sunshine: &Sunshine, sunshine_installed: bool) -> Result<Report> {
    let mut pin = None;
    match command {
        Command::Status => {}
        Command::StartPairing => pin = Some(hub.start_pairing().0),
        Command::CancelPairing => hub.cancel_pairing(),
        Command::RemoveDevice { id } => hub.remove_device(&id)?,
    }
    let connected = hub.connected_devices();
    let video = sunshine.status();
    let devices = hub.with_store(|s| s.devices().to_vec());
    Ok(Report {
        monitors: hub
            .monitors()
            .into_iter()
            .map(|monitor| MonitorReport {
                video: video.get(&monitor.id).cloned().unwrap_or(SunshineStatus::Starting),
                monitor,
            })
            .collect(),
        devices: devices
            .into_iter()
            .map(|d| DeviceReport { connected: connected.contains(&d.id), id: d.id, name: d.name, role: d.role })
            .collect(),
        pairing: hub.is_pairing(),
        pin,
        sunshine_installed,
    })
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
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let request = Request { secret: access.secret, command: command.clone() };
    stream.write_all(format!("{}\n", serde_json::to_string(&request)?).as_bytes())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    Ok(match serde_json::from_str(&line).context("the host did not answer")? {
        Answer::Ok(report) => Ok(report),
        Answer::Error(e) => Err(anyhow!(e)),
    })
}
