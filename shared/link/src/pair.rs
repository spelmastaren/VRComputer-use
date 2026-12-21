//! First contact between two devices, protected by a 6-digit PIN shown on the host.
//!
//! SPAKE2 turns the PIN into a strong shared key and binds it to both devices' keys. Someone in
//! the middle, or someone pretending to be the host, gets one guess per attempt and learns
//! nothing they can test offline. The host allows 5 attempts per PIN.

use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use hmac::{Hmac, Mac};
use iroh::{
    endpoint::{Connection, RecvStream, SendStream},
    EndpointId,
};
use rand::Rng;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};

use crate::server::Server;

pub const ALPN: &[u8] = b"vrcu-pair/1";
const VALID_FOR: Duration = Duration::from_secs(120);
const MAX_ATTEMPTS: u8 = 5;
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MESSAGE: usize = 32 * 1024;

/// An open pairing window on the host.
pub struct Window {
    pin: String,
    expires: Instant,
    attempts_left: u8,
    /// Handed to the new device over the encrypted connection, for example a control channel token.
    extra: serde_json::Value,
}

impl Window {
    pub fn open(extra: serde_json::Value) -> Self {
        Self {
            pin: format!("{:06}", rand::rng().random_range(0..1_000_000)),
            expires: Instant::now() + VALID_FOR,
            attempts_left: MAX_ATTEMPTS,
            extra,
        }
    }

    pub fn pin(&self) -> &str {
        &self.pin
    }

    pub fn is_open(&self) -> bool {
        self.attempts_left > 0 && Instant::now() <= self.expires
    }

    /// Uses up one attempt before anything is sent, so parallel guesses cannot exceed the limit.
    pub fn take_attempt(slot: &mut Option<Window>) -> Option<(String, serde_json::Value)> {
        let window = slot.as_mut()?;
        if !window.is_open() {
            *slot = None;
            return None;
        }
        window.attempts_left -= 1;
        Some((window.pin.clone(), window.extra.clone()))
    }
}

#[derive(Serialize, Deserialize)]
struct Hello {
    name: String,
    spake: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Answer {
    spake: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Confirm {
    mac: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Welcome {
    mac: Vec<u8>,
    name: String,
    server: Option<Server>,
    extra: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Paired {
    pub id: EndpointId,
    pub name: String,
    #[serde(skip)]
    pub server: Option<Server>,
    pub extra: serde_json::Value,
}

fn start(pin: &str, device: EndpointId, host: EndpointId, is_host: bool) -> (Spake2<Ed25519Group>, Vec<u8>) {
    let (pw, a, b) = (
        Password::new(pin.as_bytes()),
        Identity::new(device.as_bytes()),
        Identity::new(host.as_bytes()),
    );
    if is_host {
        Spake2::<Ed25519Group>::start_b(&pw, &a, &b)
    } else {
        Spake2::<Ed25519Group>::start_a(&pw, &a, &b)
    }
}

fn mac(key: &[u8], side: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any key length works");
    mac.update(ALPN);
    mac.update(side);
    mac
}

pub async fn join(conn: &Connection, me: EndpointId, name: &str, pin: &str) -> Result<Paired> {
    let host = conn.remote_id();
    let (mut tx, mut rx) = conn.open_bi().await?;
    let (spake, ours) = start(pin.trim(), me, host, false);
    send(&mut tx, &Hello { name: name.into(), spake: ours }).await?;
    let answer: Answer = recv(&mut rx).await.context("the host is not in pairing mode")?;
    let key = spake.finish(&answer.spake).ok().context("bad answer from the host")?;
    send(&mut tx, &Confirm { mac: mac(&key, b"device").finalize().into_bytes().to_vec() }).await?;
    let welcome: Welcome = recv(&mut rx).await.context("wrong PIN")?;
    mac(&key, b"host").verify_slice(&welcome.mac).ok().context("wrong PIN")?;
    // Tells the host that the pairing is stored on this side too.
    tx.finish().ok();
    Ok(Paired { id: host, name: welcome.name, server: welcome.server, extra: welcome.extra })
}

/// Host side. Returns the name of the new device when it proved that it knows the PIN.
pub async fn welcome(
    conn: &Connection,
    me: EndpointId,
    name: &str,
    server: Option<Server>,
    (pin, extra): (String, serde_json::Value),
) -> Result<String> {
    let (mut tx, mut rx) = timeout(async { Ok(conn.accept_bi().await?) }).await?;
    let hello: Hello = recv(&mut rx).await?;
    let (spake, ours) = start(&pin, conn.remote_id(), me, true);
    send(&mut tx, &Answer { spake: ours }).await?;
    let key = spake.finish(&hello.spake).ok().context("bad pairing message")?;
    let confirm: Confirm = recv(&mut rx).await?;
    if mac(&key, b"device").verify_slice(&confirm.mac).is_err() {
        bail!("wrong PIN");
    }
    let mac = mac(&key, b"host").finalize().into_bytes().to_vec();
    send(&mut tx, &Welcome { mac, name: name.into(), server, extra }).await?;
    tx.finish().ok();
    timeout(async { Ok(rx.read_to_end(0).await?) }).await?;
    Ok(hello.name.chars().filter(|c| !c.is_control()).take(64).collect())
}

async fn timeout<T>(f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(STEP_TIMEOUT, f).await.context("no answer in time")?
}

async fn send(tx: &mut SendStream, message: &impl Serialize) -> Result<()> {
    let body = serde_json::to_vec(message)?;
    tx.write_all(&(body.len() as u32).to_be_bytes()).await?;
    tx.write_all(&body).await?;
    Ok(())
}

async fn recv<T: DeserializeOwned>(rx: &mut RecvStream) -> Result<T> {
    timeout(async {
        let mut len = [0; 4];
        rx.read_exact(&mut len).await?;
        let len = u32::from_be_bytes(len) as usize;
        ensure!(len <= MAX_MESSAGE, "message too large");
        let mut body = vec![0; len];
        rx.read_exact(&mut body).await?;
        Ok(serde_json::from_slice(&body)?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_allows_five_attempts() {
        let mut slot = Some(Window::open(serde_json::Value::Null));
        for _ in 0..5 {
            assert!(Window::take_attempt(&mut slot).is_some());
        }
        assert!(Window::take_attempt(&mut slot).is_none());
        assert!(slot.is_none());
    }

    #[test]
    fn an_expired_window_is_closed() {
        let mut window = Window::open(serde_json::Value::Null);
        window.expires = Instant::now() - Duration::from_secs(1);
        assert!(Window::take_attempt(&mut Some(window)).is_none());
    }
}
