//! An open way to the host: through the peer-to-peer connection, or straight to an address.
//!
//! The rest of the client and `vrcu-power` do not know which of the two is used.

use crate::host::{check_ports, split_host, HostState, Link, CHECK_TIMEOUT, SIGN_OF_LIFE_PORTS};
use anyhow::{Context, Result};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::runtime::Handle;
use tokio::time::timeout;
use vrcu_link::iroh::EndpointId;
use vrcu_link::{sunshine_ports, Forward, Presence, Proto, Status};

/// A PC that lost power counts as on for about 20 s, so wait a little longer for an answer.
const PRESENCE_TIMEOUT: Duration = Duration::from_secs(25);
/// A network that has just come up may fail once, so do not trust the first failure.
const SETTLE: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const NOT_PAIRED: &str = "not_paired";

/// Where this device keeps its permanent key and the hosts it is paired with.
pub fn link_dir() -> Result<PathBuf> {
    let config = dirs::config_dir().context("hittar ingen konfigurationsmapp")?;
    Ok(config.join("vrcu").join("link"))
}

enum Way {
    Address {
        name: String,
        port: u16,
    },
    Peer {
        service: vrcu_link::Link,
        id: EndpointId,
        control: Forward,
    },
}

pub struct Route {
    way: Way,
    runtime: Handle,
}

impl Route {
    /// Opens the way. `dir` is [`link_dir`], except in tests. Blocks for [`Link::Peer`].
    pub fn open(link: &Link, dir: &Path, name: &str, runtime: &Handle) -> Result<Self> {
        let way = match link {
            Link::Address(address) => {
                let (name, port) = split_host(address);
                Way::Address { name, port }
            }
            Link::Peer(id) => {
                let id: EndpointId = id.parse().context("den sparade datorn är trasig")?;
                runtime.block_on(async {
                    let service = vrcu_link::Link::start(dir, name, false).await?;
                    // Any free local port will do for the control channel. Moonlight is pickier.
                    let free = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
                    let listen = free.local_addr()?;
                    drop(free);
                    let port = crate::host::CONTROL_PORT;
                    let control = Forward {
                        proto: Proto::Tcp,
                        listen,
                        port,
                    };
                    service
                        .forward(id, control)
                        .await
                        .context("parkoppla igen")?;
                    anyhow::Ok(Way::Peer {
                        service,
                        id,
                        control,
                    })
                })?
            }
        };
        Ok(Self {
            way,
            runtime: runtime.clone(),
        })
    }

    /// Finds out whether the host is on. Blocks.
    pub fn check(&self) -> HostState {
        match &self.way {
            Way::Address { name, port } => {
                check_ports(name, *port, SIGN_OF_LIFE_PORTS, CHECK_TIMEOUT)
            }
            Way::Peer { .. } => {
                let start = Instant::now();
                loop {
                    let state = self.status().and_then(|s| judge(&s, start.elapsed()));
                    match state {
                        Some(state) => return state,
                        None => thread::sleep(Duration::from_millis(100)),
                    }
                }
            }
        }
    }

    /// Waits until the host app answers. Calls `tick` with the time passed, about once a second.
    pub fn wait_until_ready(&self, limit: Duration, mut tick: impl FnMut(Duration)) -> bool {
        let start = Instant::now();
        loop {
            tick(start.elapsed());
            let ready = match &self.way {
                Way::Address { .. } => self.check() == HostState::Ready,
                Way::Peer { .. } => self.status().is_some_and(|s| s.connected),
            };
            if ready {
                return true;
            }
            if start.elapsed() >= limit {
                return false;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }

    fn status(&self) -> Option<Status> {
        let Way::Peer { service, id, .. } = &self.way else {
            return None;
        };
        // A host that is missing from the list has been forgotten on this side.
        let status = service.status().into_iter().find(|s| s.id == *id);
        Some(status.unwrap_or(Status {
            id: *id,
            name: String::new(),
            presence: Presence::Unknown,
            connected: false,
            problem: Some(NOT_PAIRED),
            address: None,
            rtt_ms: None,
        }))
    }

    /// The host has removed this device, so trying again is no use.
    pub fn not_paired(&self) -> bool {
        self.status()
            .is_some_and(|s| !s.connected && s.problem == Some(NOT_PAIRED))
    }

    /// Opens a stream to the control channel.
    pub async fn control(&self) -> Result<TcpStream> {
        let connect = async {
            match &self.way {
                Way::Address { name, port } => TcpStream::connect((name.as_str(), *port)).await,
                Way::Peer { control, .. } => TcpStream::connect(control.listen).await,
            }
        };
        if let Way::Peer { service, id, .. } = &self.way {
            // The local port always accepts, so wait for the host itself.
            let connected = service.wait_connected(*id, CONNECT_TIMEOUT).await;
            let problem = || {
                self.status()
                    .and_then(|s| s.problem)
                    .map_or("datorn svarar inte", explain)
            };
            anyhow::ensure!(connected, "{}", problem());
        }
        timeout(CONNECT_TIMEOUT, connect)
            .await
            .context("datorn svarar inte")?
            .context("kan inte ansluta till datorn")
    }

    /// Makes one Sunshine instance reachable for Moonlight, at [`Route::video_host`].
    pub async fn open_video(&self, base: u16) -> Result<()> {
        if let Way::Peer { service, id, .. } = &self.way {
            for (proto, port) in sunshine_ports(base) {
                service
                    .forward(*id, Forward::same(proto, port))
                    .await
                    .with_context(|| format!("port {port} är upptagen på den här datorn"))?;
            }
        }
        Ok(())
    }

    pub fn video_host(&self) -> String {
        match &self.way {
            Way::Address { name, .. } => name.clone(),
            Way::Peer { .. } => Ipv4Addr::LOCALHOST.to_string(),
        }
    }

    /// Tells the host that this device leaves, instead of letting it time out. Blocks.
    pub fn close(self) {
        if let Way::Peer { service, .. } = self.way {
            self.runtime.block_on(service.stop());
        }
    }
}

/// What the connection says about the host. None means: ask again.
fn judge(status: &Status, waited: Duration) -> Option<HostState> {
    if status.connected {
        return Some(HostState::Ready);
    }
    if status.problem == Some(NOT_PAIRED) {
        return Some(HostState::NotPaired);
    }
    let why = status.problem.map(|p| explain(p).to_string());
    match status.presence {
        Presence::Offline => Some(HostState::Off),
        Presence::Online if why.is_some() || waited > PRESENCE_TIMEOUT => {
            Some(HostState::OnButUnreachable(
                why.unwrap_or_else(|| "datorn är på men svarar inte".into()),
            ))
        }
        Presence::Unknown if why.is_some() && waited > SETTLE || waited > PRESENCE_TIMEOUT => Some(
            HostState::Unknown(why.unwrap_or_else(|| explain("no_server").into())),
        ),
        _ => None,
    }
}

/// The library's reasons, as text for the user.
fn explain(problem: &str) -> &str {
    match problem {
        "no_direct_path" => {
            "datorn är på, men nätverken släpper inte fram en direkt anslutning. \
             Slå på UPnP i routern hemma, eller öppna UDP-port 47801 till datorn"
        }
        "udp_blocked" => {
            "nätverket du är på blockerar den trafik som behövs, prova ett annat nätverk"
        }
        NOT_PAIRED => "datorn känner inte igen den här klienten, parkoppla igen",
        "no_server" => "anslutningsservern svarar inte, kontrollera nätverket",
        other => other,
    }
}

/// Why pairing failed, as text for the user. The library only gives the reasons in English.
pub fn explain_pairing(error: &anyhow::Error) -> String {
    for cause in error.chain().map(ToString::to_string) {
        let text = match cause.as_str() {
            "wrong PIN" | "the pairing code is wrong or has expired" => {
                "koden är fel eller har gått ut, ta fram en ny i datorns app"
            }
            "the pairing code has 10 digits" | "the pairing code has digits only" => {
                "koden ska ha tio siffror"
            }
            "the host is not in pairing mode" => "ta fram en ny kod i datorns app",
            "too many attempts, wait a minute" => "för många försök, vänta en minut",
            "that address is not our server" | "the server address is not valid" => {
                "det är inte adressen till anslutningsservern"
            }
            "the server does not answer" | "cannot reach the server" => explain("no_server"),
            text if text.starts_with("this network blocks") => explain("udp_blocked"),
            text if text.starts_with("the host is on, but") => explain("no_direct_path"),
            _ => continue,
        };
        return text.into();
    }
    format!("{error:#}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(presence: Presence, problem: Option<&'static str>) -> Status {
        let id = vrcu_link::iroh::SecretKey::from_bytes(&[1; 32]).public();
        let name = String::new();
        Status {
            id,
            name,
            presence,
            connected: false,
            problem,
            address: None,
            rtt_ms: None,
        }
    }

    #[test]
    fn only_silence_that_the_server_confirms_counts_as_off() {
        let late = PRESENCE_TIMEOUT * 2;
        for waited in [Duration::ZERO, late] {
            for presence in [Presence::Online, Presence::Unknown] {
                for problem in [
                    None,
                    Some("no_direct_path"),
                    Some("udp_blocked"),
                    Some("no_server"),
                    Some(NOT_PAIRED),
                ] {
                    assert_ne!(
                        judge(&status(presence, problem), waited),
                        Some(HostState::Off)
                    );
                }
            }
            assert_eq!(
                judge(&status(Presence::Offline, None), waited),
                Some(HostState::Off)
            );
        }
    }

    #[test]
    fn a_host_that_is_on_but_unreachable_is_not_ready() {
        let blocked = judge(
            &status(Presence::Online, Some("no_direct_path")),
            Duration::ZERO,
        );
        assert!(matches!(blocked, Some(HostState::OnButUnreachable(why)) if why.contains("47801")));
        assert_eq!(judge(&status(Presence::Online, None), Duration::ZERO), None);
        assert_eq!(
            judge(
                &status(Presence::Unknown, Some("no_server")),
                Duration::ZERO
            ),
            None
        );
        assert_eq!(
            judge(&status(Presence::Online, Some(NOT_PAIRED)), Duration::ZERO),
            Some(HostState::NotPaired)
        );
    }
}
