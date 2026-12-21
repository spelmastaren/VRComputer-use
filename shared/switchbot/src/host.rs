//! Finds out whether the host PC is on, without touching the power button.

use crate::secrets::Secrets;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Port of the host app's control channel.
pub const CONTROL_PORT: u16 = 47800;
/// Ports that only tell us that the PC is running: the host app's first Sunshine instance,
/// Sunshine's own default, and Windows file sharing.
pub const SIGN_OF_LIFE_PORTS: &[u16] = &[48100, 47989, 445];
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostState {
    /// The host app answers.
    Ready,
    /// The PC is on, but the host app does not answer. Pressing could shut the PC down.
    OnWithoutApp,
    /// The PC is off, as far as can be told from here.
    Off,
    /// Cannot tell: this device has no network, or the host may have got a new address.
    Unknown(String),
}

/// How to reach a host. Addresses change, so an address alone can never prove that a PC is off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// `name`, `name:port` or an IP address, given by hand.
    Address(String),
}

impl Link {
    pub fn check(&self) -> HostState {
        match self {
            Link::Address(address) => {
                let (name, port) = split_host(address);
                check_ports(&name, port, SIGN_OF_LIFE_PORTS, CHECK_TIMEOUT)
            }
        }
    }
}

const PAIRED_HOST: &str = "host";

/// The host this device is paired with. Holds the login token, so it is stored as a secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedHost {
    pub link: Link,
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
        secrets
            .set(PAIRED_HOST, &serde_json::to_string(self)?)
            .map(|_| ())
    }

    pub fn forget(secrets: &Secrets) -> Result<()> {
        secrets.delete(PAIRED_HOST)
    }
}

#[derive(Debug)]
enum Probe {
    Open,
    Refused,
    Silent,
    LocalFault(String),
}

/// Splits `host`, `host:port`, `[v6]:port` or a bare IPv6 address into name and control port.
pub fn split_host(input: &str) -> (String, u16) {
    let input = input.trim();
    if let Some(rest) = input.strip_prefix('[') {
        if let Some((name, tail)) = rest.split_once(']') {
            let port = tail.strip_prefix(':').and_then(|p| p.parse().ok());
            return (name.to_string(), port.unwrap_or(CONTROL_PORT));
        }
    }
    if input.matches(':').count() == 1 {
        if let Some((name, port)) = input.split_once(':') {
            if let Ok(port) = port.parse() {
                return (name.to_string(), port);
            }
        }
    }
    (input.to_string(), CONTROL_PORT)
}

fn check_ports(host: &str, control: u16, others: &[u16], timeout: Duration) -> HostState {
    let addresses: Vec<SocketAddr> = match (host, control).to_socket_addrs() {
        Ok(found) => found.collect(),
        Err(e) => return HostState::Unknown(format!("hittar inte adressen {host}: {e}")),
    };
    if addresses.is_empty() {
        return HostState::Unknown(format!("hittar inte adressen {host}"));
    }

    let (tx, rx) = mpsc::channel();
    for address in addresses {
        for port in std::iter::once(control).chain(others.iter().copied()) {
            let tx = tx.clone();
            let mut address = address;
            address.set_port(port);
            thread::spawn(move || {
                let _ = tx.send((port, probe(&address, timeout)));
            });
        }
    }
    drop(tx);

    let deadline = Instant::now() + timeout + Duration::from_millis(500);
    let mut results = Vec::new();
    while let Ok((port, result)) =
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        if port == control && matches!(result, Probe::Open) {
            return HostState::Ready;
        }
        results.push(result);
    }
    judge(host, results)
}

/// Decides what the probes say when the host app itself did not answer.
fn judge(host: &str, results: Vec<Probe>) -> HostState {
    if results
        .iter()
        .any(|r| matches!(r, Probe::Open | Probe::Refused))
    {
        return HostState::OnWithoutApp;
    }
    let fault = results.into_iter().find_map(|r| match r {
        Probe::LocalFault(e) => Some(e),
        _ => None,
    });
    HostState::Unknown(fault.unwrap_or_else(|| {
        format!("{host} svarar inte. Datorn kan vara av, ha fått en ny adress eller sakna nätverk")
    }))
}

fn probe(address: &SocketAddr, timeout: Duration) -> Probe {
    match TcpStream::connect_timeout(address, timeout) {
        Ok(_) => Probe::Open,
        Err(e) => match e.kind() {
            // Only a running machine sends a reset.
            ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset => Probe::Refused,
            ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::HostUnreachable => {
                Probe::Silent
            }
            _ => Probe::LocalFault(e.to_string()),
        },
    }
}

/// Waits until the host app answers. Calls `tick` with the elapsed time before each attempt.
pub fn wait_until_ready(link: &Link, limit: Duration, mut tick: impl FnMut(Duration)) -> bool {
    let start = Instant::now();
    loop {
        tick(start.elapsed());
        if link.check() == HostState::Ready {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const T: Duration = Duration::from_millis(400);

    fn closed_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[test]
    fn answering_app_is_ready() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(check_ports("127.0.0.1", port, &[], T), HostState::Ready);
    }

    #[test]
    fn refused_connection_means_the_pc_is_on() {
        assert_eq!(
            check_ports("127.0.0.1", closed_port(), &[], T),
            HostState::OnWithoutApp
        );
    }

    #[test]
    fn other_open_port_means_the_pc_is_on() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = l.local_addr().unwrap().port();
        assert_eq!(
            check_ports("127.0.0.1", closed_port(), &[other], T),
            HostState::OnWithoutApp
        );
    }

    #[test]
    fn bad_name_is_unknown_not_off() {
        assert!(matches!(
            check_ports("finns-inte.invalid", 47800, &[], T),
            HostState::Unknown(_)
        ));
    }

    #[test]
    fn silent_address_is_never_taken_for_off() {
        assert!(matches!(
            judge("h", vec![Probe::Silent, Probe::Silent]),
            HostState::Unknown(_)
        ));
        assert!(matches!(judge("h", vec![]), HostState::Unknown(_)));
        let mixed = vec![Probe::Silent, Probe::Refused, Probe::LocalFault("x".into())];
        assert_eq!(judge("h", mixed), HostState::OnWithoutApp);
    }

    #[test]
    fn splits_addresses() {
        assert_eq!(split_host("dator"), ("dator".into(), CONTROL_PORT));
        assert_eq!(split_host("10.0.0.2:5000"), ("10.0.0.2".into(), 5000));
        assert_eq!(split_host("[fd7a::1]:5000"), ("fd7a::1".into(), 5000));
        assert_eq!(split_host("fd7a::1"), ("fd7a::1".into(), CONTROL_PORT));
    }
}
