//! The VR Computer use server.
//!
//! It has two jobs. The *relay* lets two devices behind different routers find each other, helps
//! them open a direct connection, and carries their encrypted traffic while that is impossible.
//! It cannot read the traffic. The *control port* keeps the list of devices that may use the
//! relay, and hands out short pairing codes. The relay protocol comes from the iroh library.
//!
//! A control request is one line of JSON over TLS, answered by one line of JSON.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use iroh_base::EndpointId;
use iroh_relay::server::{
    Access, AccessControl, CertConfig, ClientRequest, QuicConfig, RelayConfig, Server, ServerConfig, TlsConfig,
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};

mod book;
mod identity;

use book::Book;
pub use identity::Setup;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REQUEST: u64 = 64 * 1024;
const MAX_OPEN_REQUESTS: usize = 256;

#[derive(Clone, Debug)]
pub struct Config {
    /// Domain name or IP address that devices use to reach this server.
    pub address: String,
    pub bind: IpAddr,
    /// TCP port for the relay.
    pub relay_port: u16,
    /// UDP port that tells a device which address it has on the internet.
    pub discovery_port: u16,
    /// TCP port for pairing codes and the device list.
    pub control_port: u16,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    /// The host's complete list of paired devices. Replaces the previous list.
    Sync { secret: String, host: EndpointId, devices: Vec<EndpointId> },
    /// Opens a pairing window and returns its number.
    Open { secret: String, host: EndpointId },
    Close { secret: String, host: EndpointId },
    /// A new device asks which host has this number.
    Join { slot: String, device: EndpointId },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Answer {
    Ok { ok: bool },
    Opened { slot: String },
    Joined { host: EndpointId, relay_url: String, ca_pem: String },
    Error { error: &'static str },
}

struct Shared {
    book: Arc<Mutex<Book>>,
    setup: Setup,
}

#[derive(Debug)]
struct PairedOnly(Arc<Mutex<Book>>);

impl AccessControl for PairedOnly {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        // The relay has already verified that the device holds the key behind this id.
        if self.0.lock().unwrap().may_connect(request.endpoint_id()) {
            Access::Allow
        } else {
            Access::Deny { reason: Some("not paired with a host on this server".into()) }
        }
    }
}

pub struct Running {
    relay: Server,
    control: JoinHandle<()>,
    pub setup: Setup,
}

impl Running {
    pub async fn start(data: &Path, config: Config) -> Result<Self> {
        let identity = identity::load(data, &config.address)?;
        let book = Arc::new(Mutex::new(Book::open(data)?));

        let https = std::net::TcpListener::bind(SocketAddr::new(config.bind, config.relay_port))
            .with_context(|| format!("cannot use TCP port {}", config.relay_port))?;
        let relay_port = https.local_addr()?.port();
        let relay_url = format!("https://{}:{relay_port}", identity::host_in_url(&config.address));
        let cert = CertConfig::Manual { server_config: identity.tls.clone() };
        // Only used for a "captive portal" check, so it is not opened to the network.
        let mut relay = RelayConfig::new(([127, 0, 0, 1], 0));
        relay.tls = Some(TlsConfig::from_https_listener(https, cert)?);
        relay.access = Arc::new(PairedOnly(book.clone()));
        let mut server = ServerConfig::default();
        server.relay = Some(relay);
        server.quic = Some(QuicConfig::new((config.bind, config.discovery_port)));
        let relay = Server::spawn(server).await.context("cannot start the relay")?;
        let discovery_port = relay.quic_addr().context("no discovery port")?.port();

        let listener = TcpListener::bind((config.bind, config.control_port))
            .await
            .with_context(|| format!("cannot use TCP port {}", config.control_port))?;
        let setup = Setup {
            address: config.address,
            control_port: listener.local_addr()?.port(),
            relay_url,
            discovery_port,
            secret: identity.secret,
            ca_pem: identity.ca_pem,
        };
        let shared = Arc::new(Shared { book, setup: setup.clone() });
        let control = tokio::spawn(control_loop(listener, TlsAcceptor::from(Arc::new(identity.tls)), shared));
        Ok(Self { relay, control, setup })
    }

    pub async fn stop(self) {
        self.control.abort();
        if let Err(e) = self.relay.shutdown().await {
            warn!("relay: {e}");
        }
    }
}

async fn control_loop(listener: TcpListener, tls: TlsAcceptor, shared: Arc<Shared>) {
    let room = Arc::new(tokio::sync::Semaphore::new(MAX_OPEN_REQUESTS));
    loop {
        let Ok((tcp, from)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(permit) = room.clone().try_acquire_owned() else { continue };
        let (tls, shared) = (tls.clone(), shared.clone());
        tokio::spawn(async move {
            match tokio::time::timeout(REQUEST_TIMEOUT, serve(tcp, from.ip(), tls, &shared)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => debug!("control request from {from}: {e:#}"),
                Err(_) => debug!("control request from {from} timed out"),
            }
            drop(permit);
        });
    }
}

async fn serve(tcp: TcpStream, from: IpAddr, tls: TlsAcceptor, shared: &Shared) -> Result<()> {
    let mut stream = BufReader::new(tls.accept(tcp).await?);
    let mut line = String::new();
    (&mut stream).take(MAX_REQUEST).read_line(&mut line).await?;
    let answer = match serde_json::from_str(&line) {
        Ok(request) => shared.handle(request, from),
        Err(_) => Answer::Error { error: "bad_request" },
    };
    let mut out = serde_json::to_vec(&answer)?;
    out.push(b'\n');
    stream.write_all(&out).await?;
    stream.shutdown().await?;
    Ok(())
}

impl Shared {
    fn handle(&self, request: Request, from: IpAddr) -> Answer {
        const DENIED: Answer = Answer::Error { error: "wrong_secret" };
        let mut book = self.book.lock().unwrap();
        if !book.allow_request(from) {
            return Answer::Error { error: "too_many_requests" };
        }
        let trusted = |secret: &str| identity::same_secret(secret, &self.setup.secret);
        match request {
            Request::Sync { secret, host, devices } => {
                if !trusted(&secret) {
                    return DENIED;
                }
                match book.set_devices(host, devices) {
                    Ok(()) => Answer::Ok { ok: true },
                    Err(e) => {
                        warn!("cannot save the device list: {e:#}");
                        Answer::Error { error: "cannot_save" }
                    }
                }
            }
            Request::Open { secret, host } => {
                if !trusted(&secret) {
                    return DENIED;
                }
                match book.open_window(host) {
                    Some(slot) => Answer::Opened { slot },
                    None => Answer::Error { error: "no_free_code" },
                }
            }
            Request::Close { secret, host } => {
                if !trusted(&secret) {
                    return DENIED;
                }
                book.close(host);
                Answer::Ok { ok: true }
            }
            Request::Join { slot, device } => match book.join(&slot, device) {
                Some(host) => {
                    info!("a new device is pairing");
                    Answer::Joined {
                        host,
                        relay_url: self.setup.relay_url.clone(),
                        ca_pem: self.setup.ca_pem.clone(),
                    }
                }
                None => {
                    book.punish(from);
                    Answer::Error { error: "unknown_code" }
                }
            },
        }
    }
}

type Hosts = HashMap<EndpointId, Vec<EndpointId>>;
