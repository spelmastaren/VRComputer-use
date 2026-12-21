//! Requests to our own server's control port, see `server/src/lib.rs`: one line of JSON over TLS,
//! answered by one line of JSON.

use std::{sync::Arc, time::Duration};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use iroh::EndpointId;
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use rustls_pki_types::{pem::PemObject, CertificateDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};

use crate::state::Relay;

pub const DEFAULT_CONTROL_PORT: u16 = 8443;
const TIMEOUT: Duration = Duration::from_secs(8);

/// The setup code from the server's data folder. Only the host has it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setup {
    pub address: String,
    pub control_port: u16,
    relay_url: String,
    discovery_port: u16,
    secret: String,
    ca_pem: String,
}

#[derive(Deserialize)]
pub struct Joined {
    pub host: EndpointId,
    #[serde(flatten)]
    pub relay: Relay,
}

impl Setup {
    pub fn parse(code: &str) -> Result<Self> {
        let bad = "not a valid setup code from the server";
        let body = code.trim().strip_prefix("vrcuserver1").context(bad)?;
        let bytes = URL_SAFE_NO_PAD.decode(body).ok().context(bad)?;
        serde_json::from_slice(&bytes).ok().context(bad)
    }

    /// What paired devices need. Never includes the secret.
    pub fn relay(&self) -> Relay {
        Relay {
            url: self.relay_url.clone(),
            discovery_port: self.discovery_port,
            ca_pem: Some(self.ca_pem.clone()),
        }
    }

    async fn ask(&self, request: Value) -> Result<Value> {
        ask(&self.address, self.control_port, Some(&self.ca_pem), request).await
    }

    pub async fn sync(&self, host: EndpointId, devices: &[EndpointId]) -> Result<()> {
        self.ask(json!({ "op": "sync", "secret": self.secret, "host": host, "devices": devices })).await?;
        Ok(())
    }

    /// Opens a pairing window and returns its 4-digit number.
    pub async fn open(&self, host: EndpointId) -> Result<String> {
        let answer = self.ask(json!({ "op": "open", "secret": self.secret, "host": host })).await?;
        Ok(answer["slot"].as_str().context("unexpected answer from the server")?.to_owned())
    }

    pub async fn close(&self, host: EndpointId) -> Result<()> {
        self.ask(json!({ "op": "close", "secret": self.secret, "host": host })).await?;
        Ok(())
    }
}

/// Splits `name`, `name:port`, `1.2.3.4:port` or `[::1]:port`.
fn split_address(text: &str) -> Result<(String, u16)> {
    let text = text.trim();
    if let Ok(ip) = text.parse::<std::net::IpAddr>() {
        return Ok((ip.to_string(), DEFAULT_CONTROL_PORT));
    }
    if let Ok(addr) = text.parse::<std::net::SocketAddr>() {
        return Ok((addr.ip().to_string(), addr.port()));
    }
    match text.rsplit_once(':') {
        Some((name, port)) => Ok((name.to_owned(), port.parse().context("the server address is not valid")?)),
        None if text.is_empty() => bail!("the server address is missing"),
        None => Ok((text.to_owned(), DEFAULT_CONTROL_PORT)),
    }
}

/// Asks which host has this pairing number.
///
/// A new device has nothing to check the server's certificate against yet. That is safe: the PIN
/// exchange that follows fails unless the answer names the host that shows the PIN, and the host
/// then sends the real server details over the verified connection.
pub async fn join(address: &str, slot: &str, device: EndpointId) -> Result<Joined> {
    let (host, port) = split_address(address)?;
    let answer = ask(&host, port, None, json!({ "op": "join", "slot": slot, "device": device })).await?;
    serde_json::from_value(answer).context("unexpected answer from the server")
}

async fn ask(host: &str, port: u16, ca_pem: Option<&str>, request: Value) -> Result<Value> {
    let talk = async {
        let name = ServerName::try_from(host.to_owned()).context("the server address is not valid")?;
        let tcp = TcpStream::connect((host, port)).await.context("cannot reach the server")?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(tls_config(ca_pem)?));
        let mut stream = BufReader::new(tls.connect(name, tcp).await.context("the server is not the one we know")?);
        stream.write_all(format!("{request}\n").as_bytes()).await?;
        stream.flush().await?;
        let mut line = String::new();
        (&mut stream).take(64 * 1024).read_line(&mut line).await?;
        anyhow::Ok(serde_json::from_str::<Value>(&line)?)
    };
    let answer = tokio::time::timeout(TIMEOUT, talk).await.context("the server does not answer")??;
    match answer["error"].as_str() {
        None => Ok(answer),
        Some("unknown_code") => bail!("the pairing code is wrong or has expired"),
        Some("wrong_secret") => bail!("the server does not accept the setup code"),
        Some("too_many_requests") => bail!("too many attempts, wait a minute"),
        Some(other) => bail!("the server answered {other}"),
    }
}

fn tls_config(ca_pem: Option<&str>) -> Result<ClientConfig> {
    let provider = iroh_relay::tls::default_provider();
    let builder = ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions()?;
    Ok(match ca_pem {
        Some(pem) => {
            let mut roots = RootCertStore::empty();
            for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                roots.add(cert.ok().context("the server certificate is not valid")?)?;
            }
            builder.with_root_certificates(roots).with_no_client_auth()
        }
        None => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NotCheckedYet(provider)))
            .with_no_client_auth(),
    })
}

/// Used only by [`join`], which explains why.
#[derive(Debug)]
struct NotCheckedYet(Arc<CryptoProvider>);

impl ServerCertVerifier for NotCheckedYet {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_addresses() {
        let ok = |text, host: &str, port| assert_eq!(split_address(text).unwrap(), (host.into(), port));
        ok("vr.example.com", "vr.example.com", 8443);
        ok(" vr.example.com:9000 ", "vr.example.com", 9000);
        ok("192.0.2.1", "192.0.2.1", 8443);
        ok("2001:db8::1", "2001:db8::1", 8443);
        ok("[2001:db8::1]:9000", "2001:db8::1", 9000);
        assert!(split_address("vr.example.com:port").is_err());
        assert!(split_address("").is_err());
    }
}
