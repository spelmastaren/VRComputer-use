//! The server's own certificate authority and secret, created at the first start.
//!
//! Devices trust exactly this authority, so no domain name or public certificate is needed.

use std::{fs, io::Write, net::IpAddr, path::Path};

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::Rng;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Everything the host app needs, pasted into it once. Contains the secret.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setup {
    pub address: String,
    pub control_port: u16,
    pub relay_url: String,
    pub discovery_port: u16,
    pub secret: String,
    pub ca_pem: String,
}

impl Setup {
    pub fn encode(&self) -> String {
        format!("vrcuserver1{}", URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).expect("plain data")))
    }
}

pub struct ServerIdentity {
    pub secret: String,
    pub ca_pem: String,
    pub tls: rustls::ServerConfig,
}

pub fn load(data: &Path, address: &str) -> Result<ServerIdentity> {
    rustls::pki_types::ServerName::try_from(address)
        .ok()
        .context("VRCU_ADDRESS must be a domain name or an IP address, without https:// or a port")?;
    fs::create_dir_all(data).with_context(|| format!("cannot create {}", data.display()))?;
    let secret = stored(data, "secret", || {
        Ok(URL_SAFE_NO_PAD.encode(rand::rng().random::<[u8; 32]>()))
    })?;
    let ca_key = KeyPair::from_pem(&stored(data, "ca-key.pem", || Ok(KeyPair::generate()?.serialize_pem()))?)?;
    let ca_pem = stored(data, "ca.pem", || Ok(ca_params()?.self_signed(&ca_key)?.pem()))?;

    // A new certificate at every start, so it always matches the address and never expires.
    let issuer = Issuer::from_ca_cert_pem(&ca_pem, ca_key).context("ca.pem is damaged")?;
    let mut params = CertificateParams::new(vec![address.to_owned()])?;
    params.distinguished_name.push(DnType::CommonName, "VR Computer use server");
    params.not_before = time::OffsetDateTime::now_utc() - time::Duration::days(1);
    params.not_after = time::OffsetDateTime::now_utc() + time::Duration::days(3650);
    let key = KeyPair::generate()?;
    let cert = params.signed_by(&key, &issuer)?;
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
    // The same cryptography as the relay library uses.
    let provider = iroh_relay::tls::default_provider();
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key)?;
    Ok(ServerIdentity { secret, ca_pem, tls })
}

fn ca_params() -> Result<CertificateParams> {
    let mut params = CertificateParams::new(vec![])?;
    params.distinguished_name.push(DnType::CommonName, "VR Computer use");
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    Ok(params)
}

/// Reads a file, or creates it so that only the owner can read it.
fn stored(data: &Path, name: &str, make: impl FnOnce() -> Result<String>) -> Result<String> {
    let path = data.join(name);
    match fs::read_to_string(&path) {
        Ok(text) => return Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
    let text = make()?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(text)
}

/// Compares digests, so the time it takes says nothing about the secret.
pub fn same_secret(a: &str, b: &str) -> bool {
    Sha256::digest(a) == Sha256::digest(b)
}

pub fn host_in_url(address: &str) -> String {
    match address.parse() {
        Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
        _ => address.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_and_authority_survive_a_restart_with_a_new_address() {
        let dir = tempfile::tempdir().unwrap();
        let first = load(dir.path(), "192.0.2.10").unwrap();
        let second = load(dir.path(), "vr.example.com").unwrap();
        assert_eq!((first.secret, first.ca_pem), (second.secret, second.ca_pem));
        assert!(load(dir.path(), "not a name").is_err());
    }
}
