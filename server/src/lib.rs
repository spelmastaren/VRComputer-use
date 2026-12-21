//! The VR Computer use server.
//!
//! It answers one question: where is the other device right now? When a headset wants to reach a
//! host, the server gives each of them the other's addresses, and both send to each other at the
//! same moment. That opens a direct path through both routers. From then on the server is not
//! involved, until somebody needs to connect again.
//!
//! The server has no way to pass on screens, sound or input. It has no such request.
//!
//! Requests are one JSON message per QUIC stream, on UDP. QUIC proves which device is asking, by
//! its key. A TCP port with the same number tells new devices which key this server has.

use std::{
    collections::HashMap,
    fs,
    io::Write,
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use iroh::{
    endpoint::{presets, Connection, QuicTransportConfig, RecvStream, SendStream},
    Endpoint, EndpointId, RelayMode, SecretKey, TransportAddr,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::AsyncWriteExt,
    net::{lookup_host, TcpListener},
    task::JoinHandle,
};
use tracing::{debug, info};

mod book;
use book::{Book, Host, Refusal};

pub const ALPN: &[u8] = b"vrcu-server/1";
const MAX_REQUEST: usize = 64 * 1024;
const MAX_ADDRS: usize = 32;
/// A host that loses power counts as gone after this long.
const HOST_SILENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct Config {
    /// Domain name or IP address that devices use to reach this server.
    pub address: String,
    pub bind: IpAddr,
    /// The same number for UDP and TCP.
    pub port: u16,
}

/// Everything the host app needs, pasted into it once. Contains the secret.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setup {
    pub address: String,
    pub port: u16,
    pub id: EndpointId,
    pub secret: String,
}

impl Setup {
    pub fn encode(&self) -> String {
        format!("vrcuserver2{}", URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).expect("plain data")))
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    /// A host says where it is and which devices may ask for it. Holds while it stays connected.
    Register { secret: String, addrs: Vec<SocketAddr>, devices: Vec<EndpointId> },
    /// The host opens a pairing window and gets its number.
    Open { secret: String },
    Close { secret: String },
    /// A new device asks for the host with this pairing number.
    Join { slot: String, addrs: Vec<SocketAddr> },
    /// A paired device asks where its host is.
    Call { host: EndpointId, addrs: Vec<SocketAddr> },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Answer {
    Ok { ok: bool },
    Opened { slot: String },
    Found { host: EndpointId, addrs: Vec<SocketAddr> },
    Error { error: &'static str },
}

/// Sent to a host: this device is about to connect, so send to it now.
#[derive(Clone, Serialize)]
struct Call {
    device: EndpointId,
    addrs: Vec<SocketAddr>,
}

/// A call this recent is repeated when the host comes back on a new line. When the host changes
/// address, the device often asks before the host has told the server, and the first call is lost.
const REPEAT_WITHIN: Duration = Duration::from_secs(5);

struct Shared {
    calls: Mutex<HashMap<(EndpointId, EndpointId), (Instant, Call)>>,
    book: Mutex<Book>,
    secret: String,
    address: String,
}

pub struct Running {
    endpoint: Endpoint,
    tasks: [JoinHandle<()>; 2],
    pub setup: Setup,
}

impl Running {
    pub async fn start(data: &Path, config: Config) -> Result<Self> {
        anyhow::ensure!(
            !config.address.contains(['/', ' ']) && (config.address.parse::<IpAddr>().is_ok() || !config.address.contains(':')),
            "VRCU_ADDRESS must be a domain name or an IP address, without https:// or a port"
        );
        fs::create_dir_all(data).with_context(|| format!("cannot create {}", data.display()))?;
        let random = || URL_SAFE_NO_PAD.encode(rand::rng().random::<[u8; 32]>());
        let key = URL_SAFE_NO_PAD.decode(stored(data, "key", random)?).ok().and_then(|k| k.try_into().ok());
        let key = SecretKey::from_bytes(&key.context("the file \"key\" is damaged")?);
        let secret = stored(data, "secret", random)?;

        let tcp = TcpListener::bind((config.bind, config.port))
            .await
            .with_context(|| format!("cannot use TCP port {}", config.port))?;
        let port = tcp.local_addr()?.port();
        let transport = QuicTransportConfig::builder()
            .max_idle_timeout(Some(HOST_SILENCE.try_into()?))
            .keep_alive_interval(Duration::from_secs(3))
            .build();
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .transport_config(transport)
            .relay_mode(RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr(SocketAddr::new(config.bind, port))?
            .bind()
            .await
            .with_context(|| format!("cannot use UDP port {port}"))?;
        let setup = Setup { address: config.address.clone(), port, id: endpoint.id(), secret: secret.clone() };
        let shared = Arc::new(Shared { calls: Default::default(), book: Default::default(), secret, address: config.address });
        let tasks = [
            tokio::spawn(answer_id(tcp, endpoint.id())),
            tokio::spawn(accept_loop(endpoint.clone(), shared)),
        ];
        Ok(Self { endpoint, tasks, setup })
    }

    pub async fn stop(self) {
        self.tasks.iter().for_each(|t| t.abort());
        self.endpoint.close().await;
    }
}

/// Tells a new device which key to expect. If somebody else answers here, pairing fails: the PIN
/// exchange only works with the host that shows the PIN.
async fn answer_id(listener: TcpListener, id: EndpointId) {
    loop {
        match listener.accept().await {
            Ok((mut tcp, _)) => {
                tokio::spawn(async move {
                    let line = format!("{id}\n");
                    let _ = tokio::time::timeout(Duration::from_secs(5), async {
                        tcp.write_all(line.as_bytes()).await?;
                        tcp.shutdown().await
                    })
                    .await;
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

async fn accept_loop(endpoint: Endpoint, shared: Arc<Shared>) {
    while let Some(incoming) = endpoint.accept().await {
        let shared = shared.clone();
        tokio::spawn(async move {
            let Ok(Ok(conn)) = tokio::time::timeout(Duration::from_secs(5), incoming).await else { return };
            let id = conn.remote_id();
            while let Ok((tx, rx)) = conn.accept_bi().await {
                if let Err(e) = serve(&shared, &conn, tx, rx).await {
                    debug!("request from {}: {e:#}", id.fmt_short());
                }
            }
            shared.book.lock().unwrap().gone(id, |line| line.stable_id() == conn.stable_id());
        });
    }
}

/// The address that this device has as seen from here, which is what its router shows outside.
fn seen_from(conn: &Connection) -> Option<SocketAddr> {
    let paths = conn.paths();
    let path = paths.iter().find(|p| p.is_selected()).or_else(|| paths.iter().next())?;
    match path.remote_addr() {
        TransportAddr::Ip(addr) => Some(SocketAddr::new(addr.ip().to_canonical(), addr.port())),
        _ => None,
    }
}

async fn serve(shared: &Shared, conn: &Connection, mut tx: SendStream, mut rx: RecvStream) -> Result<()> {
    let body = tokio::time::timeout(Duration::from_secs(5), rx.read_to_end(MAX_REQUEST)).await??;
    let seen = seen_from(conn).context("no address")?;
    let answer = match serde_json::from_slice(&body) {
        Ok(request) => shared.handle(request, conn, seen).await,
        Err(_) => Answer::Error { error: "bad_request" },
    };
    tx.write_all(&serde_json::to_vec(&answer)?).await?;
    tx.finish()?;
    Ok(())
}

impl Shared {
    async fn handle(&self, request: Request, conn: &Connection, seen: SocketAddr) -> Answer {
        const DENIED: Answer = Answer::Error { error: "wrong_secret" };
        let id = conn.remote_id();
        if !self.book.lock().unwrap().allow_request(seen.ip()) {
            return Answer::Error { error: "too_many_requests" };
        }
        let found = match request {
            Request::Register { secret, addrs, devices } => {
                if !self.trusts(&secret) {
                    return DENIED;
                }
                let addrs = self.complete(addrs, seen).await;
                info!("host {} is at {seen}, {} devices", id.fmt_short(), devices.len());
                let mut missed = vec![];
                {
                    let mut book = self.book.lock().unwrap();
                    let mut calls = self.calls.lock().unwrap();
                    calls.retain(|_, (at, _)| at.elapsed() < REPEAT_WITHIN);
                    if !book.has_line(id, |line| line.stable_id() == conn.stable_id()) {
                        missed.extend(devices.iter().filter_map(|d| Some(calls.remove(&(id, *d))?.1)));
                    }
                    book.register(id, Host { line: conn.clone(), addrs, devices });
                }
                for call in missed {
                    ring(conn, &call).await.ok();
                }
                return Answer::Ok { ok: true };
            }
            Request::Open { secret } => {
                if !self.trusts(&secret) {
                    return DENIED;
                }
                return match self.book.lock().unwrap().open_window(id) {
                    Some(slot) => Answer::Opened { slot },
                    None => Answer::Error { error: "no_free_code" },
                };
            }
            Request::Close { secret } => {
                if !self.trusts(&secret) {
                    return DENIED;
                }
                self.book.lock().unwrap().close_window(id);
                return Answer::Ok { ok: true };
            }
            Request::Join { slot, addrs } => {
                let mut book = self.book.lock().unwrap();
                let found = book.join(&slot).map(|(host, h)| (host, h.line.clone(), h.addrs.clone(), addrs));
                if found.is_err() {
                    book.punish(seen.ip());
                }
                found
            }
            Request::Call { host, addrs } => {
                let book = self.book.lock().unwrap();
                book.call(host, id).map(|h| (host, h.line.clone(), h.addrs.clone(), addrs))
            }
        };
        match found {
            Ok((host, line, host_addrs, addrs)) => {
                let call = Call { device: id, addrs: self.complete(addrs, seen).await };
                self.calls.lock().unwrap().insert((host, id), (Instant::now(), call.clone()));
                match ring(&line, &call).await {
                    Ok(()) => Answer::Found { host, addrs: host_addrs },
                    Err(_) => Answer::Error { error: "offline" },
                }
            }
            Err(Refusal::Offline) => Answer::Error { error: "offline" },
            Err(Refusal::NotPaired) => Answer::Error { error: "not_paired" },
            Err(Refusal::UnknownCode) => Answer::Error { error: "unknown_code" },
        }
    }

    /// Compares digests, so the time it takes says nothing about the secret.
    fn trusts(&self, secret: &str) -> bool {
        Sha256::digest(secret) == Sha256::digest(&self.secret)
    }

    /// Adds the address that this server sees to the ones the device knows about itself.
    ///
    /// A device in the same home as the server shows a local address here. Its address on the
    /// internet is then the same as the server's own.
    async fn complete(&self, mut addrs: Vec<SocketAddr>, seen: SocketAddr) -> Vec<SocketAddr> {
        addrs.truncate(MAX_ADDRS);
        addrs.insert(0, seen);
        if let IpAddr::V4(ip) = seen.ip() {
            if ip.is_private() {
                let own = lookup_host((self.address.as_str(), seen.port())).await;
                addrs.extend(own.into_iter().flatten().filter(|a| a.is_ipv4()).take(1));
            }
        }
        let mut unique = std::collections::HashSet::new();
        addrs.retain(|a| unique.insert(*a));
        addrs
    }
}

async fn ring(line: &Connection, call: &Call) -> Result<()> {
    let send = async {
        let mut tx = line.open_uni().await?;
        tx.write_all(&serde_json::to_vec(call)?).await?;
        tx.finish()?;
        anyhow::Ok(())
    };
    tokio::time::timeout(Duration::from_secs(2), send).await?
}

/// Reads a file, or creates it so that only the owner can read it.
fn stored(data: &Path, name: &str, make: impl FnOnce() -> String) -> Result<String> {
    let path = data.join(name);
    match fs::read_to_string(&path) {
        Ok(text) => return Ok(text.trim().to_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
    let text = make();
    write_private(&path, &text)?;
    Ok(text)
}

pub fn write_private(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).with_context(|| format!("cannot create {}", path.display()))?;
    writeln!(file, "{text}")?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}
