//! The control channel: WebSocket over TLS.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, Semaphore};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use vrcu_protocol::{ErrorCode, FromHost, Role, SteamvrState, ToHost, PROTOCOL_VERSION};

use crate::app::Parts;
use crate::hub::Event;
use crate::store::{sha256_hex, write_atomic};

const LOGIN_TIME: Duration = Duration::from_secs(10);
/// Devices ping every second. A lost wifi connection is not reported, and must
/// not leave a key held.
const SILENCE: Duration = Duration::from_secs(5);
const MAX_LOGINS_AT_ONCE: usize = 16;
const MAX_MESSAGE: usize = 16 * 1024;

pub struct Identity {
    acceptor: TlsAcceptor,
    pub cert_sha256: String,
}

impl Identity {
    /// Loads the certificate that devices recognise this host by, or makes one.
    pub fn open(dir: &Path) -> Result<Self> {
        let (cert_path, key_path) = (dir.join("host-cert.der"), dir.join("host-key.der"));
        if !cert_path.exists() || !key_path.exists() {
            let made = rcgen::generate_simple_self_signed(vec!["vrcu-host".into()])?;
            write_atomic(&key_path, &made.key_pair.serialize_der())?;
            write_atomic(&cert_path, made.cert.der())?;
        }
        let cert = std::fs::read(&cert_path).context("reading the certificate")?;
        let key = std::fs::read(&key_path).context("reading the certificate key")?;
        let cert_sha256 = sha256_hex(&cert);
        // Deprecated for lacking post-quantum key exchange. Its replacement,
        // aws-lc-rs, needs more tools to build for Windows.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert)], PrivatePkcs8KeyDer::from(key).into())?;
        Ok(Self { acceptor: TlsAcceptor::from(Arc::new(config)), cert_sha256 })
    }
}

pub async fn serve(listener: TcpListener, identity: Identity, parts: Parts) {
    let identity = Arc::new(identity);
    let logins = Arc::new(Semaphore::new(MAX_LOGINS_AT_ONCE));
    loop {
        // Waiting here for a free login slot holds back a flood of strangers.
        let slot = logins.clone().acquire_owned().await.expect("never closed");
        let (stream, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                tracing::warn!("accepting a connection: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let (identity, parts) = (identity.clone(), parts.clone());
        tokio::spawn(async move {
            if let Err(e) = connection(stream, peer, slot, &identity, parts).await {
                tracing::info!(%peer, "connection ended: {e:#}");
            }
        });
    }
}

async fn send(sink: &mut (impl Sink<Message, Error = WsError> + Unpin), message: &FromHost) -> Result<()> {
    Ok(sink.send(Message::text(serde_json::to_string(message)?)).await?)
}

/// The next message, or None when the other side has closed the connection.
async fn receive(
    stream: &mut (impl Stream<Item = Result<Message, WsError>> + Unpin),
) -> Result<Option<serde_json::Result<ToHost>>> {
    while let Some(message) = stream.next().await {
        match message? {
            Message::Text(text) => return Ok(Some(serde_json::from_str(&text))),
            Message::Close(_) => return Ok(None),
            Message::Binary(_) => bail!("binary message"),
            _ => {}
        }
    }
    Ok(None)
}

fn error(code: ErrorCode, message: impl Into<String>) -> FromHost {
    FromHost::Error { code, message: message.into() }
}

async fn connection(
    stream: TcpStream,
    peer: SocketAddr,
    slot: tokio::sync::OwnedSemaphorePermit,
    identity: &Identity,
    parts: Parts,
) -> Result<()> {
    let Parts { hub, net, sunshine, steamvr, .. } = parts;
    // Mouse movement is many small messages that must not wait for each other.
    stream.set_nodelay(true)?;
    let login = async {
        let tls = identity.acceptor.accept(stream).await?;
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
        let ws = tokio_tungstenite::accept_async_with_config(tls, Some(config)).await?;
        let (mut sink, mut stream) = ws.split();
        let result = match receive(&mut stream).await? {
            None => return Ok(None),
            Some(Ok(ToHost::Pair { pin, name, role })) => match hub.pair(&pin, &name, role) {
                Ok((device, token)) => {
                    let cert_sha256 = identity.cert_sha256.clone();
                    send(&mut sink, &FromHost::Paired { token, cert_sha256 }).await?;
                    Ok((device, role))
                }
                Err(refusal) => Err(refusal),
            },
            Some(Ok(ToHost::Hello { version, .. })) if version != PROTOCOL_VERSION => {
                Err((ErrorCode::Version, "The host uses another protocol version"))
            }
            Some(Ok(ToHost::Hello { token, role, .. })) => {
                hub.authenticate(&token, &net.peers()).map(|device| (device, role))
            }
            Some(_) => Err((ErrorCode::AuthFailed, "Send pair or hello first")),
        };
        match result {
            Ok((device, role)) => Ok(Some((sink, stream, device, role))),
            Err((code, message)) => {
                send(&mut sink, &error(code, message)).await?;
                sink.close().await?;
                anyhow::Ok(None)
            }
        }
    };
    let Some((mut sink, mut stream, device, role)) =
        timeout(LOGIN_TIME, login).await.context("login took too long")??
    else {
        return Ok(());
    };
    drop(slot);

    let Some((id, mut events)) = hub.connect(device.clone(), role) else { return Ok(()) };
    let connected = Connected { hub: hub.clone(), id };
    tracing::info!(%peer, name = device.name, ?role, "connected");
    if let (Role::Vr, Some(headset)) = (role, &device.peer) {
        if let Err(e) = net.use_headset(headset).await {
            tracing::warn!("SteamVR will not reach the headset: {e:#}");
        }
    }

    let (reply, mut replies) = mpsc::channel::<FromHost>(32);
    // Writing happens separately, so a slow network never delays input.
    let write = async {
        for message in hub.snapshot() {
            send(&mut sink, &message).await?;
        }
        loop {
            tokio::select! {
                Some(message) = replies.recv() => send(&mut sink, &message).await?,
                event = events.recv() => match event {
                    Ok(Event::Send(message)) => send(&mut sink, &message).await?,
                    Ok(Event::Removed(removed)) if removed == device.id => {
                        send(&mut sink, &error(ErrorCode::AuthFailed, "The device was removed on the host")).await?;
                        sink.close().await?;
                        return anyhow::Ok(());
                    }
                    Ok(Event::Removed(_)) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        for message in hub.snapshot() {
                            send(&mut sink, &message).await?;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                },
            }
        }
    };
    let read = async {
        while let Some(message) = timeout(SILENCE, receive(&mut stream)).await.context("the device went silent")?? {
            let answer = match message {
                Ok(ToHost::Ping { t }) => FromHost::Pong { t },
                Ok(ToHost::SunshinePair { sunshine_port, pin, name }) => {
                    let (reply, sunshine, hub) = (reply.clone(), sunshine.clone(), hub.clone());
                    tokio::spawn(async move {
                        // Only our own instances, never another local service.
                        let ours = hub.monitors().iter().any(|m| m.sunshine_port == sunshine_port);
                        let result = if ours {
                            sunshine.approve_pairing(sunshine_port, &pin, &name, peer.ip()).await
                        } else {
                            Err(anyhow::anyhow!("no monitor uses that port"))
                        };
                        let (ok, message) = match result {
                            Ok(()) => (true, String::new()),
                            Err(e) => (false, format!("{e:#}")),
                        };
                        let _ = reply.send(FromHost::SunshinePaired { sunshine_port, ok, message }).await;
                    });
                    continue;
                }
                Ok(ToHost::SteamvrStart) => {
                    let (reply, steamvr) = (reply.clone(), steamvr.clone());
                    tokio::spawn(async move {
                        let starting =
                            FromHost::Steamvr { state: SteamvrState::Starting, problem: None, message: None };
                        let _ = reply.send(starting).await;
                        let _ = reply.send(steamvr.start().await.into()).await;
                    });
                    continue;
                }
                Ok(ToHost::Pair { .. } | ToHost::Hello { .. }) => error(ErrorCode::BadMessage, "Already logged in"),
                Ok(input) => {
                    hub.input(id, &input);
                    continue;
                }
                Err(e) => error(ErrorCode::BadMessage, e.to_string()),
            };
            // A device that does not read its answers loses them.
            let _ = reply.try_send(answer);
        }
        anyhow::Ok(())
    };
    let result = tokio::select! { r = write => r, r = read => r };
    drop(connected);
    tracing::info!(%peer, name = device.name, "disconnected");
    result
}

/// Releases held keys however the connection ends.
struct Connected {
    hub: Arc<crate::hub::Hub>,
    id: u64,
}

impl Drop for Connected {
    fn drop(&mut self) {
        self.hub.disconnect(self.id);
    }
}
