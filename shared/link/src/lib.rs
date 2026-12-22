//! Connects the host, the Quest app and the desktop client to each other from any network.
//!
//! Every device has a permanent key, and that key is its address. IP addresses may change at any
//! time, also in the middle of a session. A small server tells two devices where the other one is,
//! and has them send to each other at the same moment, which opens a direct path through both
//! routers. After that the server is not used, until they have to find each other again. No
//! screens, sound or input ever pass through it.
//!
//! Host: [`Link::start`], [`Link::expose`], [`Link::open_pairing`].
//! Headset and client: [`discover`], [`pair`], then [`Link::start`] and [`Link::forward`].

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use futures_lite::StreamExt;
use iroh::{
    address_lookup::UserData,
    endpoint::{presets, Connection, ConnectionError, QuicTransportConfig},
    Endpoint, EndpointAddr, EndpointId, RelayMode, TransportAddr, Watcher,
};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use serde::Serialize;
use tokio::{sync::Notify, task::JoinHandle};
use tracing::{debug, info};

pub mod ffi;
mod pair;
mod server;
mod state;
mod stream;
mod tunnel;

pub use iroh;
pub use pair::Paired;
pub use server::{Server, Setup};
pub use state::{Peer, State};
use server::{Line, Refusal};
pub use tunnel::{sunshine_ports, Forward, Proto};
use tunnel::{Exposed, Tunnel};

const ALPN: &[u8] = b"vrcu-link/1";
/// The host's half of opening the routers. The connection itself is not used.
const KNOCK: &[u8] = b"vrcu-knock/1";
/// Closes a connection from a device that is not paired.
const NOT_PAIRED: u32 = 3;
const SERVICE: &str = "vrcu";
/// UDP. A fixed port on the host makes it possible to open it in a difficult router by hand.
pub const HOST_PORT: u16 = 47801;
const MAX_SILENCE: Duration = Duration::from_secs(30);
const NO_DIRECT_PATH: &str = "the host is on, but the two networks do not allow a direct connection";
const UDP_BLOCKED: &str = "this network blocks the kind of traffic (UDP) that a direct connection needs";
const FIRST_TIMEOUT: Duration = Duration::from_secs(3);
const SECOND_TIMEOUT: Duration = Duration::from_secs(3);
/// Longest wait between attempts. Together with [`SECOND_TIMEOUT`] and [`SLOW_ANSWER`] it limits
/// how long "offline" is shown after the server has stopped answering, to about 7 seconds.
const MAX_PAUSE: Duration = Duration::from_secs(2);
const SLOW_ANSWER: Duration = Duration::from_millis(1500);
/// With no sign of life for this long, look for the other device again.
const SILENT: Duration = Duration::from_millis(1000);
/// The same, when this device has just got a new address.
const SILENT_AFTER_CHANGE: Duration = Duration::from_millis(450);
/// Then the host ends the connection.
const LOST: Duration = Duration::from_secs(5);
/// Queued video beyond this is old news. Dropping it keeps the delay down.
const DATAGRAM_QUEUE: usize = 768 * 1024;

/// Whether the other device is on.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    /// Connected, or in contact with our server right now.
    Online,
    /// Our server answers that the device is not in contact with it, and the device is not on
    /// the local network either. It can still be on, with its internet connection down or
    /// without its app running.
    Offline,
    /// Not known yet, or this device cannot reach the server. Never treat this as off.
    Unknown,
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub id: EndpointId,
    pub name: String,
    /// Use this, and not a connection attempt to a forwarded port, to decide whether the host is
    /// on. A device that loses power counts as online for another 10 to 15 seconds.
    pub presence: Presence,
    /// True when forwarded ports work.
    pub connected: bool,
    /// Why there is no connection: `no_direct_path` (the device is on, but the two networks do
    /// not allow a direct connection), `udp_blocked` (this device's network only lets web traffic
    /// through), `not_paired` (the host has removed this device) or `no_server` (this device
    /// cannot reach the server).
    pub problem: Option<&'static str>,
    /// The other device's address right now.
    pub address: Option<SocketAddr>,
    pub rtt_ms: Option<f64>,
}

/// What the last attempt to connect showed.
#[derive(Clone, Copy)]
struct Seen {
    presence: Presence,
    problem: Option<&'static str>,
}

const NOT_SEEN: Seen = Seen { presence: Presence::Unknown, problem: None };

fn ip_of(addr: &TransportAddr) -> Option<SocketAddr> {
    match addr {
        TransportAddr::Ip(ip) => Some(*ip),
        _ => None,
    }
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
    seen: Mutex<HashMap<EndpointId, Seen>>,
    /// The host's open line to the server.
    line: tokio::sync::watch::Sender<Option<Arc<Line>>>,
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

async fn bind(state: &State, name: &str, host: bool) -> Result<(Endpoint, Option<MdnsAddressLookup>)> {
    let transport = QuicTransportConfig::builder()
        .max_idle_timeout(Some(MAX_SILENCE.try_into()?))
        .datagram_send_buffer_size(DATAGRAM_QUEUE)
        .datagram_receive_buffer_size(Some(4 * 1024 * 1024))
        .build();
    let secret = state.secret()?;
    let on_port = |port| {
        let mut builder = Endpoint::builder(presets::Minimal)
            .bind_addr(SocketAddr::from(([0, 0, 0, 0], port)))?
            .secret_key(secret.clone())
            .alpns(vec![ALPN.to_vec(), pair::ALPN.to_vec(), KNOCK.to_vec()])
            .transport_config(transport.clone())
            .relay_mode(RelayMode::Disabled);
        if host {
            let short: String = name.chars().take(40).collect();
            if let Ok(data) = UserData::try_from(short) {
                builder = builder.user_data_for_address_lookup(data);
            }
        }
        anyhow::Ok(builder)
    };
    let endpoint = match on_port(if host { HOST_PORT } else { 0 })?.bind().await {
        Err(e) if host => {
            info!("UDP port {HOST_PORT} is taken, using another one: {e:#}");
            on_port(0)?.bind().await?
        }
        bound => bound?,
    };
    // Finds the host at home, also when the internet is down. Some networks block it.
    let mdns = MdnsAddressLookup::builder().advertise(host).service_name(SERVICE).build(endpoint.id());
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

/// Connects to where the server saw the host. If that fails, also tries the port that may have
/// been opened in its router by hand, and where it was last time. Those are guesses, and another
/// device that now has such an address would turn the whole attempt down, so they come second.
async fn connect(endpoint: &Endpoint, peer: EndpointId, found: &[SocketAddr], last: &[SocketAddr], alpn: &[u8]) -> Result<Connection> {
    let to = |addrs: &mut dyn Iterator<Item = SocketAddr>| addrs.fold(EndpointAddr::new(peer), |a, ip| a.with_ip_addr(ip));
    if !found.is_empty() {
        let first = endpoint.connect(to(&mut found.iter().copied()), alpn);
        match tokio::time::timeout(FIRST_TIMEOUT, first).await {
            Ok(Ok(conn)) => return Ok(conn),
            Ok(Err(e)) => debug!("first attempt: {e:#}"),
            Err(_) => debug!("first attempt: no answer"),
        }
    }
    let opened = found.iter().filter(|a| a.is_ipv4()).map(|a| SocketAddr::new(a.ip(), HOST_PORT));
    let all = to(&mut found.iter().copied().chain(opened).chain(last.iter().copied()));
    let second = tokio::time::timeout(SECOND_TIMEOUT, endpoint.connect(all, alpn));
    Ok(second.await.context("no answer")??)
}

fn own_addresses(endpoint: &Endpoint) -> Vec<SocketAddr> {
    endpoint.addr().ip_addrs().copied().collect()
}

/// Why the server did not answer. Its TCP port answers also where UDP is blocked.
async fn no_server(server: Option<&Server>) -> &'static str {
    match server {
        Some(server) if server.answers_tcp().await => "udp_blocked",
        _ => "no_server",
    }
}

/// Ends a connection that has lost its way. While it exists, iroh sends everything for that
/// device to the address where it was, also the attempts to reach it at a new one.
async fn give_up(old: &Connection) {
    old.close(6u32.into(), b"looking for a new path");
    tokio::time::sleep(Duration::from_millis(20)).await;
}

/// Sends to the other device, so that this side's router lets its packets in.
fn knock(endpoint: &Endpoint, device: EndpointId, addrs: Vec<SocketAddr>) {
    let endpoint = endpoint.clone();
    tokio::spawn(async move {
        let addr = addrs.into_iter().fold(EndpointAddr::new(device), |a, ip| a.with_ip_addr(ip));
        if let Ok(Ok(conn)) = tokio::time::timeout(FIRST_TIMEOUT + SECOND_TIMEOUT, endpoint.connect(addr, KNOCK)).await {
            conn.close(0u32.into(), b"open");
        }
    });
}

/// Lists hosts on the local network, for the first pairing at home.
pub async fn discover(dir: &Path, wait: Duration) -> Result<Vec<Nearby>> {
    let state = State::open(dir)?;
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
    let nearby = place.trim().parse::<EndpointId>().ok();
    ensure!(nearby.is_some() || !slot.is_empty(), "the pairing code has 10 digits");
    let (endpoint, _mdns) = bind(&state, name, false).await?;
    let result = async {
        let (host, addrs) = match nearby {
            Some(id) => (id, vec![]),
            None => {
                let server = Server::look_up(place).await?;
                let line = server.connect(&endpoint).await.context(UDP_BLOCKED)?;
                let found = line.join(slot, &own_addresses(&endpoint)).await?;
                line.hang_up();
                (found.host, found.addrs)
            }
        };
        let mut conn = connect(&endpoint, host, &addrs, &[], pair::ALPN).await;
        if conn.is_err() {
            // Finding a host on the local network can take a moment.
            conn = connect(&endpoint, host, &addrs, &[], pair::ALPN).await;
        }
        let conn = conn.context(NO_DIRECT_PATH)?;
        let paired = pair::join(&conn, endpoint.id(), name, pin).await?;
        // From the host itself, over a connection that the PIN has proven.
        state.server = paired.server.clone();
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
            seen: Default::default(),
            line: Default::default(),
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
            Some(setup) => match self.inner.line().await {
                Some(line) => setup.open(&line).await,
                None => Err(anyhow::anyhow!("cannot reach the server")),
            },
            None => Err(anyhow::anyhow!("no server is set up")),
        };
        match (slot, setup) {
            (Ok(slot), Some(setup)) => {
                let server = match setup.server.port {
                    server::DEFAULT_PORT => setup.server.address,
                    port => format!("{}:{port}", setup.server.address),
                };
                PairingCode { code: format!("{slot}{pin}"), server: Some(server), problem: None }
            }
            (Err(e), _) => PairingCode { code: pin, server: None, problem: Some(format!("{e:#}")) },
            (Ok(_), None) => unreachable!("a slot comes from a server"),
        }
    }

    /// False when the window has been used, has timed out, or was closed after five wrong codes.
    pub fn pairing_open(&self) -> bool {
        self.inner.window.lock().unwrap().as_ref().is_some_and(|w| w.is_open())
    }

    pub async fn close_pairing(&self) {
        *self.inner.window.lock().unwrap() = None;
        let setup = self.inner.state.lock().unwrap().setup.clone();
        if let (Some(setup), Some(line)) = (setup, self.inner.line().await) {
            setup.close(&line).await.ok();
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
                // A connection that has gone silent is being replaced.
                let live = |t: &Arc<Tunnel>| t.silence() < SILENT;
                let conn = self.inner.tunnel(peer.id).filter(live).and_then(|t| t.connection());
                let seen = self.inner.seen.lock().unwrap().get(&peer.id).copied().unwrap_or(NOT_SEEN);
                let paths = conn.as_ref().map(|c| c.paths());
                let path = paths.as_ref().and_then(|p| p.iter().find(|p| p.is_selected()));
                Status {
                    id: peer.id,
                    name: peer.name,
                    presence: if conn.is_some() { Presence::Online } else { seen.presence },
                    connected: conn.is_some(),
                    problem: seen.problem.filter(|_| conn.is_none()),
                    address: path.as_ref().and_then(|p| ip_of(p.remote_addr())),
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
    /// forwarded ports stay open. Local TCP connections continue if that takes less than a minute.
    pub async fn wait_disconnected(&self, peer: EndpointId) {
        if let Some(tunnel) = self.inner.tunnel(peer) {
            let _ = tunnel.watch().wait_for(|c| c.is_none()).await;
        }
    }

    /// For tests: loses the connection to a device, as a broken network would.
    #[doc(hidden)]
    pub fn drop_connection(&self, peer: EndpointId) {
        if let Some(conn) = self.inner.tunnel(peer).and_then(|t| t.connection()) {
            conn.close(9u32.into(), b"test");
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

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Inner {
    fn tunnel(&self, id: EndpointId) -> Option<Arc<Tunnel>> {
        self.tunnels.lock().unwrap().get(&id).map(|t| t.0.clone())
    }

    /// The host's line to the server, waiting a moment if it is being opened.
    async fn line(&self) -> Option<Arc<Line>> {
        let mut line = self.line.subscribe();
        let open = line.wait_for(|l| l.as_ref().is_some_and(|l| l.is_open()));
        let line = tokio::time::timeout(Duration::from_secs(3), open).await.ok()?.ok()?.clone();
        line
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

    /// Keeps this device connected to a host.
    async fn dial_loop(self: Arc<Self>, id: EndpointId, tunnel: Arc<Tunnel>) {
        let mut pause = Duration::from_millis(250);
        let mut addresses = self.endpoint.watch_addr();
        // Kept so that the task ends with this loop, or when a newer connection takes over.
        let mut _running: Option<AbortOnDrop> = None;
        let mut failures = 0;
        let mut limit = SILENT;
        let mut changed = tokio::time::Instant::now();
        loop {
            if tunnel.connection().is_none() || tunnel.silence() > limit {
                let Some((conn, mut seen)) = self.dial(id, &tunnel, limit).await else { continue };
                // Right after a power cut the server still believes that the host is on.
                failures = if seen.problem == Some("no_direct_path") { failures + 1 } else { 0 };
                if (1..3).contains(&failures) {
                    seen.problem = None;
                }
                self.seen.lock().unwrap().insert(id, seen);
                match conn {
                    Some(conn) => {
                        info!("connected to {}", id.fmt_short());
                        pause = Duration::from_millis(250);
                        let (this, tunnel) = (self.clone(), tunnel.clone());
                        // Replaces the old connection first, so ending its task loses nothing.
                        let mut watch = tunnel.watch();
                        let new = conn.stable_id();
                        let refused = conn.clone();
                        let task = tokio::spawn(async move {
                            tokio::select! {
                                _ = tunnel.run(conn.clone()) => {}
                                _ = this.after_connecting(id, conn) => {}
                            }
                        });
                        let _ = watch.wait_for(|c| c.as_ref().is_some_and(|c| c.stable_id() == new)).await;
                        _running = Some(AbortOnDrop(task));
                        // A host that has removed this device answers, and hangs up at once.
                        let closed = tokio::time::timeout(Duration::from_millis(300), refused.closed()).await;
                        if let Ok(ConnectionError::ApplicationClosed(reason)) = closed {
                            if reason.error_code == NOT_PAIRED.into() {
                                let seen = Seen { presence: Presence::Online, problem: Some("not_paired") };
                                self.seen.lock().unwrap().insert(id, seen);
                                tokio::time::sleep(Duration::from_secs(3)).await;
                            }
                        }
                    }
                    None => {
                        tokio::select! {
                            _ = tokio::time::sleep(pause) => pause = (pause * 2).min(MAX_PAUSE),
                            _ = self.retry.notified() => pause = Duration::from_millis(250),
                        }
                    }
                }
                continue;
            }
            if changed.elapsed() > Duration::from_secs(5) {
                limit = SILENT;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                _ = addresses.updated() => {
                    limit = SILENT_AFTER_CHANGE;
                    changed = tokio::time::Instant::now();
                }
            }
        }
    }

    /// An earlier "offline" no longer counts, because the server does not answer now. The apps
    /// offer to press the power button on "offline", so it must not outlive its reason.
    fn not_offline(&self, id: EndpointId) {
        if let Some(seen) = self.seen.lock().unwrap().get_mut(&id) {
            if seen.presence == Presence::Offline {
                seen.presence = Presence::Unknown;
            }
        }
    }

    /// One attempt: ask the server, then connect directly. None if the old connection came back.
    async fn dial(&self, id: EndpointId, tunnel: &Tunnel, limit: Duration) -> Option<(Option<Connection>, Seen)> {
        let server = self.state.lock().unwrap().server.clone();
        let mut tries = 0;
        let asked = loop {
            let ask = async { match &server {
                Some(server) => async {
                    let line = server.connect(&self.endpoint).await?;
                    let found = line.call(id, &own_addresses(&self.endpoint)).await;
                    line.hang_up();
                    found
                }
                .await
                .map_err(Some),
                None => Err(None),
            } };
            tokio::pin!(ask);
            let asked = match tokio::time::timeout(SLOW_ANSWER, &mut ask).await {
                Ok(asked) => asked,
                Err(_) => {
                    self.not_offline(id);
                    ask.await
                }
            };
            // A host that has just changed address is gone from the server for a moment.
            let offline = matches!(&asked, Err(Some(e)) if e.downcast_ref() == Some(&Refusal::Offline));
            tries += 1;
            if !offline || tries > 5 || tunnel.silence() > Duration::from_secs(4) {
                break asked;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        let (addrs, seen) = match &asked {
            Ok(found) => {
                (found.addrs.clone(), Seen { presence: Presence::Online, problem: Some("no_direct_path") })
            }
            Err(Some(e)) => (vec![], match e.downcast_ref::<Refusal>() {
                Some(Refusal::Offline) => Seen { presence: Presence::Offline, problem: None },
                Some(Refusal::NotPaired) => Seen { presence: Presence::Online, problem: Some("not_paired") },
                None => Seen { presence: Presence::Unknown, problem: Some(no_server(server.as_ref()).await) },
            }),
            Err(None) => (vec![], NOT_SEEN),
        };
        if let Err(Some(e)) = &asked {
            debug!("asking the server about {}: {e:#}", id.fmt_short());
            if e.downcast_ref::<Refusal>().is_none() {
                self.not_offline(id);
            }
        }
        // Without the server's help the host can still be on the same network.
        if let Some(old) = tunnel.connection() {
            if tunnel.silence() < limit {
                return None;
            }
            give_up(&old).await;
        }
        let last = {
            let state = self.state.lock().unwrap();
            state.peers.iter().find(|p| p.id == id).map(|p| p.last_addrs.clone()).unwrap_or_default()
        };
        match connect(&self.endpoint, id, &addrs, &last, ALPN).await {
            Ok(conn) => return Some((Some(conn), Seen { presence: Presence::Online, problem: None })),
            Err(e) => debug!("cannot connect to {}: {e:#}", id.fmt_short()),
        }
        Some((None, seen))
    }

    async fn after_connecting(&self, id: EndpointId, conn: Connection) {
        if let Err(e) = self.learn_server(&conn).await {
            debug!("no server address: {e:#}");
        }
        self.remember_addresses(id, conn).await
    }

    /// Saves where the device was last reached, so that two devices can find each other again
    /// even when the server is down. Never returns.
    async fn remember_addresses(&self, id: EndpointId, conn: Connection) {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let mut addrs: Vec<_> = conn
                .paths()
                .iter()
                .filter_map(|p| ip_of(p.remote_addr()))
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

    /// Host only: tells the server where this host is, and knocks when a device wants to connect.
    async fn sync_loop(self: Arc<Self>) {
        loop {
            let Some(setup) = self.state.lock().unwrap().setup.clone() else { return };
            let ended = self.stay_registered(&setup).await;
            self.line.send_replace(None);
            let pause = match ended {
                Ok(()) => 50,
                Err(e) => {
                    debug!("server: {e:#}");
                    1000
                }
            };
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
    }

    async fn stay_registered(&self, setup: &Setup) -> Result<()> {
        let line = Arc::new(setup.server.connect(&self.endpoint).await?);
        let mut addresses = self.endpoint.watch_addr();
        loop {
            let devices: Vec<_> = self.state.lock().unwrap().peers.iter().map(|p| p.id).collect();
            setup.register(&line, &own_addresses(&self.endpoint), &devices).await?;
            self.line.send_replace(Some(line.clone()));
            loop {
                tokio::select! {
                    call = line.next_call() => {
                        let call = call?;
                        // The device only asks when it has lost the connection.
                        if let Some(old) = self.tunnel(call.device).and_then(|t| t.connection()) {
                            give_up(&old).await;
                        }
                        knock(&self.endpoint, call.device, call.addrs);
                    }
                    _ = self.devices_changed.notified() => break,
                    // The server must see the new address, so start over with a new line.
                    changed = addresses.updated() => {
                        changed?;
                        line.hang_up();
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Host side: tells a device how to reach the server, in case that has changed.
    async fn announce_server(&self, conn: &Connection) -> Result<()> {
        let server = self.state.lock().unwrap().server.clone();
        let mut tx = conn.open_uni().await?;
        tx.write_all(&serde_json::to_vec(&server)?).await?;
        tx.finish()?;
        Ok(())
    }

    /// Device side.
    async fn learn_server(&self, conn: &Connection) -> Result<()> {
        let mut rx = conn.accept_uni().await?;
        let server: Option<Server> = serde_json::from_slice(&rx.read_to_end(16 * 1024).await?)?;
        let mut state = self.state.lock().unwrap();
        if state.server != server {
            state.server = server;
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
                                conn.close(NOT_PAIRED.into(), b"not paired");
                                bail!("{} is not paired", conn.remote_id().fmt_short());
                            };
                            if let Err(e) = this.announce_server(&conn).await {
                                debug!("cannot send the server address: {e:#}");
                            }
                            // The device finds its way back by itself, once this side lets go.
                            let let_go = async {
                                while tunnel.silence() < LOST {
                                    tokio::time::sleep(Duration::from_millis(500)).await;
                                }
                                give_up(&conn).await;
                                std::future::pending::<()>().await;
                            };
                            tokio::select! {
                                _ = tunnel.run(conn.clone()) => {}
                                _ = let_go => {}
                            }
                            Ok(())
                        }
                        pair::ALPN => this.welcome(conn).await,
                        KNOCK => Ok(()),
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
        let server = self.state.lock().unwrap().server.clone();
        let name = pair::welcome(&conn, self.endpoint.id(), &self.name, server, attempt).await;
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
