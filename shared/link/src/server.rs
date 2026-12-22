//! Questions to our own server, see `server/src/lib.rs`: where is the other device right now?
//!
//! The server also makes the host send to us at the same moment as we send to the host. That
//! opens both routers. Nothing else ever goes through the server.

use std::{net::SocketAddr, time::Duration};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use iroh::{endpoint::Connection, Endpoint, EndpointAddr, EndpointId};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{io::AsyncReadExt, net::TcpStream};

const ALPN: &[u8] = b"vrcu-server/1";
pub const DEFAULT_PORT: u16 = 7842;
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ANSWER: usize = 64 * 1024;

/// How to reach the server. The key makes sure that it is the right one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Server {
    pub address: String,
    pub port: u16,
    pub id: EndpointId,
}

/// The setup code from the server's data folder. Only the host has it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setup {
    #[serde(flatten)]
    pub server: Server,
    secret: String,
}

#[derive(Deserialize)]
pub struct Found {
    pub host: EndpointId,
    pub addrs: Vec<SocketAddr>,
}

/// The server asks the host to send to this device now.
#[derive(Deserialize)]
pub struct Call {
    pub device: EndpointId,
    pub addrs: Vec<SocketAddr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The host is not in contact with the server.
    Offline,
    NotPaired,
}

impl Setup {
    pub fn parse(code: &str) -> Result<Self> {
        let bad = "not a valid setup code from the server";
        let body = code.trim().strip_prefix("vrcuserver2").context(bad)?;
        let bytes = URL_SAFE_NO_PAD.decode(body).ok().context(bad)?;
        serde_json::from_slice(&bytes).ok().context(bad)
    }

    pub async fn register(&self, line: &Line, addrs: &[SocketAddr], devices: &[EndpointId]) -> Result<()> {
        let request = json!({ "op": "register", "secret": self.secret, "addrs": addrs, "devices": devices });
        line.ask::<Value>(request).await.map(drop)
    }

    /// Opens a pairing window and returns its 4-digit number.
    pub async fn open(&self, line: &Line) -> Result<String> {
        #[derive(Deserialize)]
        struct Opened {
            slot: String,
        }
        Ok(line.ask::<Opened>(json!({ "op": "open", "secret": self.secret })).await?.slot)
    }

    pub async fn close(&self, line: &Line) -> Result<()> {
        line.ask::<Value>(json!({ "op": "close", "secret": self.secret })).await.map(drop)
    }
}

/// `name`, `name:port`, `1.2.3.4:port` or `[::1]:port`.
fn split_address(text: &str) -> Result<(String, u16)> {
    let text = text.trim();
    if let Ok(ip) = text.parse::<std::net::IpAddr>() {
        return Ok((ip.to_string(), DEFAULT_PORT));
    }
    if let Ok(addr) = text.parse::<SocketAddr>() {
        return Ok((addr.ip().to_string(), addr.port()));
    }
    match text.rsplit_once(':') {
        Some((name, port)) => Ok((name.to_owned(), port.parse().context("the server address is not valid")?)),
        None if text.is_empty() => bail!("the server address is missing"),
        None => Ok((text.to_owned(), DEFAULT_PORT)),
    }
}

impl Server {
    /// For a new device, which only knows the address that the user typed.
    ///
    /// Nothing proves the key yet. That is safe: the PIN exchange that follows fails unless the
    /// server leads to the host that shows the PIN, and that host then sends the real key.
    pub async fn look_up(address: &str) -> Result<Self> {
        let (address, port) = split_address(address)?;
        Self::ask_id(address, port).await
    }

    pub async fn answers_tcp(&self) -> bool {
        Self::ask_id(self.address.clone(), self.port).await.is_ok_and(|s| s.id == self.id)
    }

    async fn ask_id(address: String, port: u16) -> Result<Self> {
        let ask = async {
            let tcp = TcpStream::connect((address.as_str(), port)).await?;
            let mut line = String::new();
            tcp.take(200).read_to_string(&mut line).await?;
            anyhow::Ok(line)
        };
        let line = tokio::time::timeout(TIMEOUT, ask).await;
        let line = line.context("the server does not answer")?.context("cannot reach the server")?;
        let id = line.trim().parse().ok().context("that address is not our server")?;
        Ok(Self { address, port, id })
    }

    /// Opens a line to the server. The name is looked up every time, so the server can move too.
    pub async fn connect(&self, endpoint: &Endpoint) -> Result<Line> {
        let connect = async {
            let mut addr = EndpointAddr::new(self.id);
            for ip in tokio::net::lookup_host((self.address.as_str(), self.port)).await? {
                addr = addr.with_ip_addr(ip);
            }
            Ok(Line(endpoint.connect(addr, ALPN).await?))
        };
        tokio::time::timeout(TIMEOUT, connect).await.context("the server does not answer")?
    }
}

pub struct Line(Connection);

impl Line {
    async fn ask<T: DeserializeOwned>(&self, request: Value) -> Result<T> {
        let talk = async {
            let (mut tx, mut rx) = self.0.open_bi().await?;
            tx.write_all(request.to_string().as_bytes()).await?;
            tx.finish()?;
            anyhow::Ok(serde_json::from_slice::<Value>(&rx.read_to_end(MAX_ANSWER).await?)?)
        };
        let answer = tokio::time::timeout(TIMEOUT, talk).await.context("the server does not answer")??;
        match answer["error"].as_str() {
            None => serde_json::from_value(answer).context("unexpected answer from the server"),
            Some("offline") => Err(Refusal::Offline.into()),
            Some("not_paired") => Err(Refusal::NotPaired.into()),
            Some("unknown_code") => bail!("the pairing code is wrong or has expired"),
            Some("wrong_secret") => bail!("the server does not accept the setup code"),
            Some("too_many_requests") => bail!("too many attempts, wait a minute"),
            Some(other) => bail!("the server answered {other}"),
        }
    }

    pub async fn join(&self, slot: &str, addrs: &[SocketAddr]) -> Result<Found> {
        self.ask(json!({ "op": "join", "slot": slot, "addrs": addrs })).await
    }

    /// Fails with a [`Refusal`] when the server answers that the host cannot be reached.
    pub async fn call(&self, host: EndpointId, addrs: &[SocketAddr]) -> Result<Found> {
        self.ask(json!({ "op": "call", "host": host, "addrs": addrs })).await
    }

    /// The next device that wants to reach this host. Fails when the line is lost.
    pub async fn next_call(&self) -> Result<Call> {
        let mut rx = self.0.accept_uni().await?;
        Ok(serde_json::from_slice(&rx.read_to_end(MAX_ANSWER).await?)?)
    }

    pub fn is_open(&self) -> bool {
        self.0.close_reason().is_none()
    }

    pub fn hang_up(&self) {
        self.0.close(0u32.into(), b"done");
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refusal::Offline => "the host is not in contact with the server",
            Refusal::NotPaired => "the host no longer knows this device",
        })
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_addresses() {
        let ok = |text, host: &str, port| assert_eq!(split_address(text).unwrap(), (host.into(), port));
        ok("vr.example.com", "vr.example.com", 7842);
        ok(" vr.example.com:9000 ", "vr.example.com", 9000);
        ok("192.0.2.1", "192.0.2.1", 7842);
        ok("2001:db8::1", "2001:db8::1", 7842);
        ok("[2001:db8::1]:9000", "2001:db8::1", 9000);
        assert!(split_address("vr.example.com:port").is_err());
        assert!(split_address("").is_err());
    }
}
