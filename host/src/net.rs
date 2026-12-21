//! Reaches paired devices on any network, through `shared/link`.
//!
//! Devices never see the computer's network ports. They get exactly the ports
//! that are opened here, and only once they are paired.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use vrcu_link::iroh::EndpointId;
use vrcu_link::{sunshine_ports, Forward, Link, PairingCode, Peer, Proto, Setup};
use vrcu_protocol::Monitor;

use crate::hub::Hub;

/// SteamVR's streaming app listens on these in the headset, and the computer
/// connects to it. The address keeps them apart from the same ports here.
const HEADSET_PORTS: [u16; 2] = [9943, 9944];
const HEADSET_ADDRESS: [u8; 4] = [127, 0, 0, 2];

/// How a connected device is reached right now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    /// False while the traffic goes through our server.
    pub direct: bool,
    pub rtt_ms: Option<f64>,
}

#[derive(Default)]
struct State {
    /// None only while it restarts.
    link: Option<Arc<Link>>,
    open: BTreeSet<(bool, u16)>,
    headset: Option<EndpointId>,
    code: Option<PairingCode>,
}

pub struct Net {
    dir: PathBuf,
    name: String,
    hub: Arc<Hub>,
    cert_sha256: String,
    control_port: u16,
    state: Mutex<State>,
    /// Held while the link restarts, so that two restarts can't overlap.
    restarting: tokio::sync::Mutex<()>,
}

fn computer_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|n| !n.is_empty()))
        .unwrap_or_else(|| "Speldatorn".into())
}

fn expose(link: &Link, (tcp, port): (bool, u16), open: bool) {
    let proto = if tcp { Proto::Tcp } else { Proto::Udp };
    if open {
        link.expose(proto, port);
    } else {
        link.unexpose(proto, port);
    }
}

impl Net {
    pub async fn start(dir: &Path, hub: Arc<Hub>, cert_sha256: String, control_port: u16) -> Result<Arc<Self>> {
        let dir = dir.join("link");
        let name = computer_name();
        let link = Arc::new(Link::start(&dir, &name, true).await?);
        let open = BTreeSet::from([(true, control_port)]);
        open.iter().for_each(|port| expose(&link, *port, true));
        let state = Mutex::new(State { link: Some(link), open, ..State::default() });
        Ok(Arc::new(Self { dir, name, hub, cert_sha256, control_port, state, restarting: Default::default() }))
    }

    fn link(&self) -> Option<Arc<Link>> {
        self.state.lock().unwrap().link.clone()
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.link().map(|l| l.peers()).unwrap_or_default()
    }

    /// Opens the ports that the current monitors are streamed through.
    pub fn set_monitors(&self, monitors: &[Monitor]) {
        let wanted: BTreeSet<_> = monitors
            .iter()
            .flat_map(|m| sunshine_ports(m.sunshine_port))
            .map(|(proto, port)| (matches!(proto, Proto::Tcp), port))
            .chain([(true, self.control_port)])
            .collect();
        let mut state = self.state.lock().unwrap();
        if let Some(link) = &state.link {
            state.open.difference(&wanted).for_each(|port| expose(link, *port, false));
            wanted.difference(&state.open).for_each(|port| expose(link, *port, true));
        }
        state.open = wanted;
    }

    /// Lets SteamVR on this computer reach the headset that is in use.
    pub async fn use_headset(&self, peer: &str) -> Result<()> {
        let peer: EndpointId = peer.parse()?;
        let (link, last) = {
            let mut state = self.state.lock().unwrap();
            let Some(link) = state.link.clone() else { return Ok(()) };
            (link, state.headset.replace(peer))
        };
        for port in HEADSET_PORTS {
            let forward = Forward { proto: Proto::Tcp, listen: (HEADSET_ADDRESS, port).into(), port };
            if let Some(last) = last.filter(|last| *last != peer) {
                link.unforward(last, forward);
            }
            link.forward(peer, forward).await?;
        }
        Ok(())
    }

    /// Opens pairing for two minutes. The code works from any network when a
    /// server is set up, and otherwise only on this one.
    pub async fn open_pairing(&self) -> Result<PairingCode> {
        self.claim();
        let link = self.link().ok_or_else(|| anyhow::anyhow!("the connection service is restarting"))?;
        let token = self.hub.new_token()?;
        let code = link.open_pairing(json!({ "token": token, "cert_sha256": self.cert_sha256 })).await;
        // The same last digits also work on a direct connection.
        self.hub.open_pairing(&code.code[code.code.len() - 6..]);
        self.state.lock().unwrap().code = Some(code.clone());
        Ok(code)
    }

    pub async fn close_pairing(&self) {
        self.hub.cancel_pairing();
        if let Some(link) = self.link() {
            link.close_pairing().await;
        }
    }

    /// The code to show, while it can be used.
    pub fn code(&self) -> Option<PairingCode> {
        self.claim();
        self.state.lock().unwrap().code.clone().filter(|_| self.hub.is_pairing())
    }

    /// Adds a device that has paired since the last time.
    pub fn claim(&self) {
        self.hub.claim_paired(&self.peers());
    }

    pub fn route(&self, peer: &str) -> Option<Route> {
        let status = self.link()?.status().into_iter().find(|s| s.id.to_string() == peer)?;
        status.path.map(|path| Route { direct: path == "direct", rtt_ms: status.rtt_ms })
    }

    /// Shuts the device out at once.
    pub fn remove(&self, peer: &str) -> Result<()> {
        if let Some(link) = self.link() {
            link.remove_peer(peer.parse()?)?;
        }
        Ok(())
    }

    /// Uses the server that this setup code belongs to, or none. Returns the
    /// server's address. Connected devices reconnect by themselves.
    pub async fn set_server(&self, code: Option<&str>) -> Result<Option<String>> {
        let address = code.map(|c| Setup::parse(c).map(|s| s.address)).transpose()?;
        let _restarting = self.restarting.lock().await;
        self.close_pairing().await;
        let Some(link) = self.state.lock().unwrap().link.take() else {
            anyhow::bail!("the connection service is not running; restart the host");
        };
        let changed = link.set_server(code);
        // Waits for the network to be let go, unless someone is still asking it something.
        if let Ok(link) = Arc::try_unwrap(link) {
            link.stop().await;
        }
        let link = Arc::new(Link::start(&self.dir, &self.name, true).await?);
        let mut state = self.state.lock().unwrap();
        state.open.iter().for_each(|port| expose(&link, *port, true));
        state.headset = None;
        state.link = Some(link);
        changed.map(|()| address)
    }
}
