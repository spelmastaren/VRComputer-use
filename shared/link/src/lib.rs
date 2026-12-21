//! Connects the host, the Quest app and the desktop client to each other from any network.
//!
//! Every device has a permanent key, and that key is its address. IP addresses may change at any
//! time, also in the middle of a session. A small server helps two devices find each other and
//! open a direct connection, and carries the (end-to-end encrypted) traffic only while no direct
//! connection is possible.
//!
//! Host: [`Link::start`], [`Link::expose`], [`Link::open_pairing`].
//! Headset and client: [`discover`], [`pair`], then [`Link::start`] and [`Link::forward`].

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use futures_lite::StreamExt;
use iroh::{
    address_lookup::UserData,
    endpoint::{presets, Connection, QuicTransportConfig},
    tls::CaTlsConfig,
    Endpoint, EndpointAddr, EndpointId, RelayConfig, RelayMap, RelayMode, TransportAddr, Watcher,
};
use iroh_relay::RelayQuicConfig;
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use rustls_pki_types::{pem::PemObject, CertificateDer};
use serde::Serialize;
use tokio::{sync::Notify, task::JoinHandle};
use tracing::{debug, info};

pub mod ffi;
mod pair;
mod server;
mod state;
mod tunnel;

pub use iroh;
pub use pair::Paired;
pub use server::Setup;
pub use state::{Peer, Relay, State};
pub use tunnel::{sunshine_ports, Forward, Proto};
use tunnel::{Exposed, Tunnel};

const ALPN: &[u8] = b"vrcu-link/1";
const SERVICE: &str = "vrcu";
/// How long a session survives with no network at all before it has to reconnect.
pub const MAX_SILENCE: Duration = Duration::from_secs(30);
const DIAL_TIMEOUT: Duration = Duration::from_secs(5);
/// Unanswered attempts, with the server reachable the whole time, before a device counts as off.
const MISSES_UNTIL_OFFLINE: u32 = 2;
/// And for at least this long, so that a restart of the host app does not look like a PC that is
/// off.
const SILENCE_UNTIL_OFFLINE: Duration = Duration::from_secs(8);
/// Queued video beyond this is old news. Dropping it keeps the delay down.
const DATAGRAM_QUEUE: usize = 768 * 1024;

/// Whether the other device is on.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    /// Connected right now.
    Online,
    /// Our server answers, and through it the device has been silent for a while. The device can
    /// still be on, with its internet connection down or without its app running.
    Offline,
    /// Not known yet, or this device cannot reach the server. Never treat this as off.
    Unknown,
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub id: EndpointId,
    pub name: String,
    /// Use this, and not a connection attempt to a forwarded port, to decide whether the host is
    /// on. A device that loses power still counts as online for up to [`MAX_SILENCE`].
    pub presence: Presence,
    /// `direct`, or `relay` while the traffic goes through the server.
    pub path: Option<&'static str>,
    pub rtt_ms: Option<f64>,
}

/// What the host shows while a pairing window is open.
#[derive(Clone, Debug, Serialize)]
pub struct PairingCode {
    pub code: String,
    /// The address to type on the new device, once. None if only the local network works.
    pub server: Option<String>,
    /// Why the server could not be used.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Nearby {
    pub id: EndpointId,
    pub name: String,
}

/// A paired device, and the task that keeps calling it when this side is the one that connects.
type Tunnels = HashMap<EndpointId, (Arc<Tunnel>, Option<JoinHandle<()>>)>;

struct Inner {
    name: String,
    endpoint: Endpoint,
    state: Mutex<State>,
    exposed: Exposed,
    window: Mutex<Option<pair::Window>>,
    tunnels: Mutex<Tunnels>,
    /// Unanswered attempts in a row while the server was reachable, and when the first one ended.
    misses: Mutex<HashMap<EndpointId, (u32, Instant)>>,
    forwards: Mutex<HashMap<(EndpointId, Forward), JoinHandle<()>>>,
    retry: Notify,
    devices_changed: Notify,
}

/// A running connection service. Dropping it without [`Link::stop`] also ends it.
pub struct Link {
    inner: Arc<Inner>,
    accept: JoinHandle<()>,
    sync: JoinHandle<()>,
}

async fn bind(state: &State, name: &str, advertise: bool) -> Result<(Endpoint, Option<MdnsAddressLookup>)> {
    let transport = QuicTransportConfig::builder()
        .max_idle_timeout(Some(MAX_SILENCE.try_into()?))
        .datagram_send_buffer_size(DATAGRAM_QUEUE)
        .datagram_receive_buffer_size(Some(4 * 1024 * 1024))
        .build();
    let mut builder = Endpoint::builder(presets::Minimal)
        .secret_key(state.secret()?)
        .alpns(vec![ALPN.to_vec(), pair::ALPN.to_vec()])
        .transport_config(transport)
        .relay_mode(RelayMode::Disabled);
    if let Some(relay) = &state.relay {
        let url = relay.url.parse().context("the server address is not valid")?;
        let config = RelayConfig::new(url, Some(RelayQuicConfig::new(relay.discovery_port)));
        builder = builder.relay_mode(RelayMode::Custom(RelayMap::from_iter([config])));
        if let Some(pem) = &relay.ca_pem {
            let roots = CertificateDer::pem_slice_iter(pem.as_bytes())
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .filter(|roots| !roots.is_empty())
                .context("the server certificate is not valid")?;
            builder = builder.ca_tls_config(CaTlsConfig::custom_roots(roots));
        }
    }
    if advertise {
        let short: String = name.chars().take(40).collect();
        if let Ok(data) = UserData::try_from(short) {
            builder = builder.user_data_for_address_lookup(data);
        }
    }
    let endpoint = builder.bind().await?;
    // Finds the host at home, also when the internet is down. Some networks block it.
    let mdns = MdnsAddressLookup::builder().advertise(advertise).service_name(SERVICE).build(endpoint.id());
    let mdns = match mdns {
        Ok(mdns) => {
            endpoint.address_lookup()?.add(mdns.clone());
            Some(mdns)
        }
        Err(e) => {
            debug!("local discovery is unavailable: {e:#}");
            None
        }
    };
    Ok((endpoint, mdns))
}

fn address(state: &State, id: EndpointId) -> EndpointAddr {
    let mut addr = EndpointAddr::new(id);
    if let Some(url) = state.relay.as_ref().and_then(|r| r.url.parse().ok()) {
        addr = addr.with_relay_url(url);
    }
    for ip in state.peers.iter().find(|p| p.id == id).into_iter().flat_map(|p| &p.last_addrs) {
        addr = addr.with_ip_addr(*ip);
    }
    addr
}

/// Lists hosts on the local network, for the first pairing at home.
pub async fn discover(dir: &Path, wait: Duration) -> Result<Vec<Nearby>> {
    let mut state = State::open(dir)?;
    state.relay = None;
    let (endpoint, mdns) = bind(&state, "", false).await?;
    let mut found: Vec<Nearby> = vec![];
    if let Some(mdns) = mdns {
        let mut events = mdns.subscribe().await;
        let _ = tokio::time::timeout(wait, async {
            while let Some(event) = events.next().await {
                if let DiscoveryEvent::Discovered { endpoint_info, .. } = event {
                    let id = endpoint_info.endpoint_id;
                    let name = endpoint_info.user_data().map(|d| d.to_string()).unwrap_or_default();
                    found.retain(|n| n.id != id);
                    found.push(Nearby { id, name });
                }
            }
        })
        .await;
    }
    endpoint.close().await;
    Ok(found)
}

/// Pairs this device with a host. Call it before [`Link::start`]. Afterwards the host is
/// remembered for good.
///
/// `place` is the server's address, with the 10-digit `code` that the host shows. The two devices
/// can be anywhere. At home it can instead be a host id from [`discover`], and then the last 6
/// digits are enough.
pub async fn pair(dir: &Path, name: &str, place: &str, code: &str) -> Result<Paired> {
    let digits: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    ensure!(digits.chars().all(|c| c.is_ascii_digit()), "the pairing code has digits only");
    ensure!(matches!(digits.len(), 6 | 10), "the pairing code has 10 digits");
    let (slot, pin) = digits.split_at(digits.len() - 6);

    let mut state = State::open(dir)?;
    let host = match place.trim().parse::<EndpointId>() {
        Ok(id) => id,
        Err(_) => {
            ensure!(!slot.is_empty(), "the pairing code has 10 digits");
            let joined = server::join(place, slot, state.secret()?.public()).await?;
            state.relay = Some(joined.relay);
            joined.host
        }
    };
    let (endpoint, _mdns) = bind(&state, name, false).await?;
    let result = async {
        let connect = endpoint.connect(address(&state, host), pair::ALPN);
        let conn = tokio::time::timeout(Duration::from_secs(20), connect)
            .await
            .context("the host does not answer")?
            .context("cannot reach the host")?;
        let paired = pair::join(&conn, endpoint.id(), name, pin).await?;
        // From the host itself, over a connection that the PIN has proven.
        state.relay = paired.relay.clone();
        state.put_peer(Peer { id: paired.id, name: paired.name.clone(), dial: true, last_addrs: vec![] });
        state.save()?;
        // Let the last message through before the endpoint goes away.
        tokio::time::timeout(Duration::from_secs(2), conn.closed()).await.ok();
        Ok(paired)
    }
    .await;
    endpoint.close().await;
    result
}

impl Link {
    /// Starts the service. Devices this one was paired with are connected, and reconnected,
    /// without further calls. `host` makes the device visible for pairing on the local network.
    pub async fn start(dir: &Path, name: &str, host: bool) -> Result<Self> {
        let state = State::open(dir)?;
        let (endpoint, _) = bind(&state, name, host).await?;
        let peers = state.peers.clone();
        let inner = Arc::new(Inner {
            name: name.into(),
            endpoint,
            state: Mutex::new(state),
            exposed: Default::default(),
            window: Default::default(),
            tunnels: Default::default(),
            misses: Default::default(),
            forwards: Default::default(),
            retry: Notify::new(),
            devices_changed: Notify::new(),
        });
        for peer in &peers {
            inner.add_tunnel(peer);
        }
        let accept = tokio::spawn(inner.clone().accept_loop());
        let sync = tokio::spawn(inner.clone().sync_loop());
        Ok(Self { inner, accept, sync })
    }

    pub fn id(&self) -> EndpointId {
        self.inner.endpoint.id()
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.inner.state.lock().unwrap().peers.clone()
    }

    /// Lets paired devices reach `port` on this device. The program must listen on 127.0.0.1.
    pub fn expose(&self, proto: Proto, port: u16) {
        self.inner.exposed.lock().unwrap().insert((proto, port));
    }

    pub fn unexpose(&self, proto: Proto, port: u16) {
        self.inner.exposed.lock().unwrap().remove(&(proto, port));
    }

    /// Opens a local port that leads to the same or another port on a paired device.
    pub async fn forward(&self, peer: EndpointId, forward: Forward) -> Result<()> {
        if self.inner.forwards.lock().unwrap().contains_key(&(peer, forward)) {
            return Ok(());
        }
        let tunnel = self.inner.tunnel(peer).context("not paired with that device")?;
        let task = tunnel.forward(forward).await?;
        self.inner.forwards.lock().unwrap().insert((peer, forward), task);
        Ok(())
    }

    pub fn unforward(&self, peer: EndpointId, forward: Forward) {
        if let Some(task) = self.inner.forwards.lock().unwrap().remove(&(peer, forward)) {
            task.abort();
        }
        if let Some(tunnel) = self.inner.tunnel(peer) {
            tunnel.stop_forward(forward);
        }
    }

    /// Opens a pairing window for 2 minutes and returns the code to show. `extra` is given to
    /// the device that pairs.
    ///
    /// The code has 10 digits and works from any network. The last 6 are the PIN, which the
    /// server never sees. If the server cannot be reached, only the PIN is returned, and the
    /// device must be on the same network.
    pub async fn open_pairing(&self, extra: serde_json::Value) -> PairingCode {
        let window = pair::Window::open(extra);
        let pin = window.pin().to_owned();
        *self.inner.window.lock().unwrap() = Some(window);
        let setup = self.inner.state.lock().unwrap().setup.clone();
        let slot = match &setup {
            Some(setup) => setup.open(self.id()).await,
            None => Err(anyhow::anyhow!("no server is set up")),
        };
        match (slot, setup) {
            (Ok(slot), Some(setup)) => {
                let server = match setup.control_port {
                    server::DEFAULT_CONTROL_PORT => setup.address,
                    port => format!("{}:{port}", setup.address),
                };
                PairingCode { code: format!("{slot}{pin}"), server: Some(server), problem: None }
            }
            (Err(e), _) => PairingCode { code: pin, server: None, problem: Some(format!("{e:#}")) },
            (Ok(_), None) => unreachable!("a slot comes from a server"),
        }
    }

    pub async fn close_pairing(&self) {
        *self.inner.window.lock().unwrap() = None;
        let setup = self.inner.state.lock().unwrap().setup.clone();
        if let Some(setup) = setup {
            setup.close(self.id()).await.ok();
        }
    }

    /// Forgets a device and disconnects it at once.
    pub fn remove_peer(&self, id: EndpointId) -> Result<()> {
        let mut state = self.inner.state.lock().unwrap();
        state.peers.retain(|p| p.id != id);
        state.save()?;
        drop(state);
        self.inner.devices_changed.notify_one();
        self.inner.forwards.lock().unwrap().retain(|(peer, _), task| {
            if *peer == id {
                task.abort();
            }
            *peer != id
        });
        if let Some((tunnel, dial)) = self.inner.tunnels.lock().unwrap().remove(&id) {
            if let Some(dial) = dial {
                dial.abort();
            }
            if let Some(conn) = tunnel.connection() {
                conn.close(2u32.into(), b"removed");
            }
        }
        Ok(())
    }

    pub fn status(&self) -> Vec<Status> {
        self.peers()
            .into_iter()
            .map(|peer| {
                let conn = self.inner.tunnel(peer.id).and_then(|t| t.connection());
                let paths = conn.as_ref().map(|c| c.paths());
                let path = paths.as_ref().and_then(|p| p.iter().find(|p| p.is_selected()));
                Status {
                    id: peer.id,
                    name: peer.name,
                    presence: self.inner.presence(peer.id, conn.is_some()),
                    path: path.as_ref().map(|p| if p.is_relay() { "relay" } else { "direct" }),
                    rtt_ms: path.as_ref().map(|p| p.rtt().as_secs_f64() * 1000.0),
                }
            })
            .collect()
    }

    /// Waits until the device is connected. False if it did not happen in time.
    pub async fn wait_connected(&self, peer: EndpointId, wait: Duration) -> bool {
        let Some(tunnel) = self.inner.tunnel(peer) else { return false };
        let mut watch = tunnel.watch();
        let connected = tokio::time::timeout(wait, watch.wait_for(|c| c.is_some())).await;
        matches!(connected, Ok(Ok(_)))
    }

    /// Resolves when the device is no longer connected. The service reconnects by itself, and
    /// forwarded ports stay open. Local TCP connections end only if the session was lost.
    pub async fn wait_disconnected(&self, peer: EndpointId) {
        if let Some(tunnel) = self.inner.tunnel(peer) {
            let _ = tunnel.watch().wait_for(|c| c.is_none()).await;
        }
    }

    /// Tells the service that the network changed. Needed on Android, where native code cannot
    /// see it. Windows and Linux notice by themselves.
    pub async fn network_changed(&self) {
        self.inner.endpoint.network_change().await;
        self.inner.retry.notify_waiters();
    }

    pub async fn stop(self) {
        self.accept.abort();
        self.sync.abort();
        for (_, task) in self.inner.forwards.lock().unwrap().drain() {
            task.abort();
        }
        for (_, (_, dial)) in self.inner.tunnels.lock().unwrap().drain() {
            if let Some(dial) = dial {
                dial.abort();
            }
        }
        self.inner.endpoint.close().await;
    }

    /// Host only: the setup code from the server, or None to use no server. Takes effect at the
    /// next start. Devices that are already paired get the change when they next connect.
    pub fn set_server(&self, code: Option<&str>) -> Result<()> {
        let setup = code.map(Setup::parse).transpose()?;
        self.inner.state.lock().unwrap().use_server(setup)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.accept.abort();
        self.sync.abort();
        if let Ok(mut forwards) = self.inner.forwards.lock() {
            forwards.drain().for_each(|(_, task)| task.abort());
        }
        if let Ok(mut tunnels) = self.inner.tunnels.lock() {
            tunnels.drain().for_each(|(_, (_, dial))| {
                if let Some(dial) = dial {
                    dial.abort()
                }
            });
        }
    }
}

impl Inner {
    fn tunnel(&self, id: EndpointId) -> Option<Arc<Tunnel>> {
        self.tunnels.lock().unwrap().get(&id).map(|t| t.0.clone())
    }

    fn server_reachable(&self) -> bool {
        self.endpoint.home_relay_status().get().iter().any(|s| s.is_connected())
    }

    fn presence(&self, id: EndpointId, connected: bool) -> Presence {
        let silent = self.misses.lock().unwrap().get(&id).is_some_and(|(count, since)| {
            *count >= MISSES_UNTIL_OFFLINE && since.elapsed() >= SILENCE_UNTIL_OFFLINE
        });
        if connected {
            Presence::Online
        } else if silent && self.server_reachable() {
            Presence::Offline
        } else {
            Presence::Unknown
        }
    }

    fn add_tunnel(self: &Arc<Self>, peer: &Peer) {
        let mut tunnels = self.tunnels.lock().unwrap();
        if tunnels.contains_key(&peer.id) {
            return;
        }
        let tunnel = Tunnel::new(self.exposed.clone());
        let dial = peer.dial.then(|| tokio::spawn(self.clone().dial_loop(peer.id, tunnel.clone())));
        tunnels.insert(peer.id, (tunnel, dial));
    }

    async fn dial_loop(self: Arc<Self>, id: EndpointId, tunnel: Arc<Tunnel>) {
        let mut pause = Duration::from_millis(250);
        loop {
            let addr = address(&self.state.lock().unwrap(), id);
            let reachable = self.server_reachable();
            let attempt = tokio::time::timeout(DIAL_TIMEOUT, self.endpoint.connect(addr, ALPN)).await;
            let answered = matches!(attempt, Ok(Ok(_)));
            {
                let mut misses = self.misses.lock().unwrap();
                if !answered && reachable && self.server_reachable() {
                    misses.entry(id).or_insert((0, Instant::now())).0 += 1;
                } else {
                    misses.remove(&id);
                }
            }
            match attempt {
                Ok(Ok(conn)) => {
                    info!("connected to {}", id.fmt_short());
                    pause = Duration::from_millis(250);
                    let remember = async {
                        if let Err(e) = self.learn_server(&conn).await {
                            debug!("no server address: {e:#}");
                        }
                        self.remember_addresses(id, conn.clone()).await
                    };
                    tokio::select! {
                        _ = tunnel.run(conn.clone()) => {}
                        _ = remember => {}
                    }
                    info!("connection to {} ended", id.fmt_short());
                }
                Ok(Err(e)) => debug!("cannot connect to {}: {e:#}", id.fmt_short()),
                Err(_) => debug!("{} does not answer", id.fmt_short()),
            }
            tokio::select! {
                _ = tokio::time::sleep(pause) => pause = (pause * 2).min(Duration::from_secs(3)),
                _ = self.retry.notified() => pause = Duration::from_millis(250),
            }
        }
    }

    /// Saves where the device was last reached, so that two devices can find each other again
    /// even when the server is down. Never returns.
    async fn remember_addresses(&self, id: EndpointId, conn: Connection) {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let mut addrs: Vec<_> = conn
                .paths()
                .iter()
                .filter_map(|p| match p.remote_addr() {
                    TransportAddr::Ip(ip) => Some(*ip),
                    _ => None,
                })
                .collect();
            addrs.sort();
            addrs.dedup();
            let mut state = self.state.lock().unwrap();
            if let Some(peer) = state.peers.iter_mut().find(|p| p.id == id) {
                if !addrs.is_empty() && peer.last_addrs != addrs {
                    peer.last_addrs = addrs;
                    if let Err(e) = state.save() {
                        debug!("cannot save addresses: {e:#}");
                    }
                }
            }
        }
    }

    /// Keeps the server's list of devices equal to ours.
    async fn sync_loop(self: Arc<Self>) {
        loop {
            let (setup, devices) = {
                let state = self.state.lock().unwrap();
                (state.setup.clone(), state.peers.iter().map(|p| p.id).collect::<Vec<_>>())
            };
            let Some(setup) = setup else { return };
            match setup.sync(self.endpoint.id(), &devices).await {
                Ok(()) => {
                    // The relay may have turned us away before it knew us.
                    if !self.server_reachable() {
                        self.endpoint.network_change().await;
                    }
                    // Repeated now and then, in case the server lost its data.
                    let again = tokio::time::sleep(Duration::from_secs(600));
                    tokio::select! {
                        _ = self.devices_changed.notified() => {}
                        _ = again => {}
                    }
                }
                Err(e) => {
                    debug!("cannot update the server: {e:#}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }

    /// Host side: tells a device how to reach the server, in case that has changed.
    async fn announce_server(&self, conn: &Connection) -> Result<()> {
        let relay = self.state.lock().unwrap().relay.clone();
        let mut tx = conn.open_uni().await?;
        tx.write_all(&serde_json::to_vec(&relay)?).await?;
        tx.finish()?;
        Ok(())
    }

    /// Device side. Used from the next start.
    async fn learn_server(&self, conn: &Connection) -> Result<()> {
        let mut rx = conn.accept_uni().await?;
        let relay: Option<Relay> = serde_json::from_slice(&rx.read_to_end(16 * 1024).await?)?;
        let mut state = self.state.lock().unwrap();
        if state.relay != relay {
            state.relay = relay;
            state.save()?;
        }
        Ok(())
    }

    async fn accept_loop(self: Arc<Self>) {
        while let Some(incoming) = self.endpoint.accept().await {
            let this = self.clone();
            tokio::spawn(async move {
                let result = async {
                    let conn = tokio::time::timeout(Duration::from_secs(10), incoming).await??;
                    match conn.alpn() {
                        ALPN => {
                            // Only devices that were paired here have a tunnel.
                            let Some(tunnel) = this.tunnel(conn.remote_id()) else {
                                conn.close(3u32.into(), b"not paired");
                                bail!("{} is not paired", conn.remote_id().fmt_short());
                            };
                            if let Err(e) = this.announce_server(&conn).await {
                                debug!("cannot send the server address: {e:#}");
                            }
                            tunnel.run(conn).await;
                            Ok(())
                        }
                        pair::ALPN => this.welcome(conn).await,
                        _ => bail!("unknown protocol"),
                    }
                };
                if let Err(e) = result.await {
                    debug!("incoming connection: {e:#}");
                }
            });
        }
    }

    async fn welcome(self: &Arc<Self>, conn: Connection) -> Result<()> {
        let attempt = pair::Window::take_attempt(&mut self.window.lock().unwrap());
        let Some(attempt) = attempt else {
            conn.close(4u32.into(), b"not pairing");
            bail!("no pairing window is open");
        };
        let relay = self.state.lock().unwrap().relay.clone();
        let name = pair::welcome(&conn, self.endpoint.id(), &self.name, relay, attempt).await;
        let name = match name {
            Ok(name) => name,
            Err(e) => {
                conn.close(5u32.into(), b"pairing failed");
                return Err(e);
            }
        };
        let peer = Peer { id: conn.remote_id(), name, dial: false, last_addrs: vec![] };
        {
            let mut state = self.state.lock().unwrap();
            state.put_peer(peer.clone());
            state.save()?;
        }
        *self.window.lock().unwrap() = None;
        self.add_tunnel(&peer);
        self.devices_changed.notify_one();
        info!("paired with {}", peer.name);
        conn.close(0u32.into(), b"paired");
        Ok(())
    }
}
