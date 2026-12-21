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
use vrcu_link::{sunshine_ports, Forward, Presence, Proto};

/// A host that is off is known as such after about 15 s, since silence must be told from delay.
const PRESENCE_TIMEOUT: Duration = Duration::from_secs(25);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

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
                    match self.presence() {
                        Presence::Online => return HostState::Ready,
                        Presence::Offline => return HostState::Off,
                        Presence::Unknown if start.elapsed() > PRESENCE_TIMEOUT => {
                            return HostState::Unknown(
                                "varken datorn eller anslutningsservern svarar, kontrollera nätverket"
                                    .into(),
                            )
                        }
                        Presence::Unknown => thread::sleep(Duration::from_millis(100)),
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
                Way::Peer { .. } => self.presence() == Presence::Online,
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

    fn presence(&self) -> Presence {
        let Way::Peer { service, id, .. } = &self.way else {
            return Presence::Unknown;
        };
        let status = service.status().into_iter().find(|s| s.id == *id);
        status.map_or(Presence::Unknown, |s| s.presence)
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
            anyhow::ensure!(connected, "datorn svarar inte");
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
