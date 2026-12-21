//! The encrypted control channel to the host app.

use crate::protocol::{FromHost, Role, ToHost};
use anyhow::{bail, Context, Result};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{aws_lc_rs, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

pub const PROTOCOL_VERSION: u32 = 0;
const STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// The host answered with an error message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: String,
    pub message: String,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code.as_str() {
            "auth_failed" => {
                f.write_str("datorn känner inte igen den här klienten, parkoppla igen")
            }
            "bad_pin" => f.write_str("fel kod"),
            "pin_expired" => f.write_str("koden har gått ut, ta fram en ny på datorn"),
            "too_many_attempts" => f.write_str("för många försök, ta fram en ny kod på datorn"),
            "version" => {
                f.write_str("klienten och datorns app har olika versioner, uppdatera båda")
            }
            code => write!(f, "datorn svarade med felet {code}: {}", self.message),
        }
    }
}

impl std::error::Error for Refused {}

type Socket = WebSocketStream<TlsStream<TcpStream>>;

pub struct Control {
    pub sender: Sender,
    pub receiver: Receiver,
    cert_sha256: String,
}

/// Can be used at the same time as the receiver, so a slow network never blocks reading.
pub struct Sender(SplitSink<Socket, Message>);

pub struct Receiver(SplitStream<Socket>);

impl Control {
    /// Connects. With `pinned`, any other certificate than that one is refused.
    pub async fn connect(stream: TcpStream, pinned: Option<&str>) -> Result<Self> {
        // Small messages must leave at once.
        stream.set_nodelay(true)?;
        // Little room in the kernel's queue: on a slow network, waiting mouse movements should
        // stay with us, where they are joined, and not line up as delay.
        socket2::SockRef::from(&stream).set_send_buffer_size(16 * 1024)?;
        let provider = Arc::new(aws_lc_rs::default_provider());
        let verifier = Arc::new(Pin {
            expected: pinned.map(str::to_ascii_lowercase),
            seen: Mutex::new(None),
            provider: provider.clone(),
        });
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(verifier.clone())
            .with_no_client_auth();
        let name = ServerName::try_from("vrcu-host").expect("valid name");
        let tls = timeout(
            STEP_TIMEOUT,
            TlsConnector::from(Arc::new(config)).connect(name, stream),
        )
        .await
        .context("datorn svarar inte")?
        .context("säker anslutning misslyckades")?;
        let (socket, _) = timeout(
            STEP_TIMEOUT,
            tokio_tungstenite::client_async("wss://vrcu-host/", tls),
        )
        .await
        .context("värdappen svarar inte")?
        .context("värdappen svarar inte som väntat")?;
        let cert_sha256 = verifier
            .seen
            .lock()
            .unwrap()
            .clone()
            .context("datorn visade inget certifikat")?;
        let (sender, receiver) = socket.split();
        Ok(Self {
            sender: Sender(sender),
            receiver: Receiver(receiver),
            cert_sha256,
        })
    }

    /// Trades the code shown on the host for a token. Returns the token and certificate print.
    pub async fn pair(mut self, pin: &str, name: &str) -> Result<(String, String)> {
        self.sender
            .send([ToHost::Pair {
                pin: pin.into(),
                name: name.into(),
                role: Role::Client,
            }])
            .await?;
        let answer = async {
            loop {
                match self.receiver.next().await? {
                    FromHost::Paired { token, cert_sha256 } => return Ok((token, cert_sha256)),
                    FromHost::Error { code, message } => bail!(Refused { code, message }),
                    _ => {}
                }
            }
        };
        let (token, claimed) = timeout(STEP_TIMEOUT, answer)
            .await
            .context("datorn svarar inte")??;
        if !claimed.eq_ignore_ascii_case(&self.cert_sha256) {
            bail!(
                "datorns certifikat stämmer inte, någon kan sitta mellan er. Parkopplingen avbröts"
            );
        }
        Ok((token, self.cert_sha256))
    }

    pub async fn hello(&mut self, token: &str) -> Result<()> {
        self.sender
            .send([ToHost::Hello {
                token: token.into(),
                role: Role::Client,
                version: PROTOCOL_VERSION,
            }])
            .await
    }
}

impl Sender {
    pub async fn send(&mut self, messages: impl IntoIterator<Item = ToHost>) -> Result<()> {
        for message in messages {
            self.0
                .feed(Message::text(serde_json::to_string(&message)?))
                .await?;
        }
        self.0.flush().await?;
        Ok(())
    }

    pub async fn close(mut self) {
        let _ = timeout(Duration::from_secs(1), self.0.close()).await;
    }
}

impl Receiver {
    /// The next message. Safe to cancel.
    pub async fn next(&mut self) -> Result<FromHost> {
        loop {
            match self.0.next().await {
                Some(Ok(Message::Text(text))) => {
                    return serde_json::from_str(&text).context("oläsligt meddelande från datorn")
                }
                Some(Ok(Message::Close(_))) | None => bail!("datorn stängde anslutningen"),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e).context("anslutningen bröts"),
            }
        }
    }
}

/// Accepts exactly one self-signed certificate, or any during pairing, and remembers it.
#[derive(Debug)]
struct Pin {
    expected: Option<String>,
    seen: Mutex<Option<String>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let print: String = Sha256::digest(certificate)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if self
            .expected
            .as_ref()
            .is_some_and(|expected| *expected != print)
        {
            return Err(CertificateError::ApplicationVerificationFailure.into());
        }
        *self.seen.lock().unwrap() = Some(print);
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
