//! Who may use the server, and which pairing numbers are open right now.

use std::{
    collections::HashMap,
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use iroh_base::EndpointId;
use rand::Rng;

use crate::Hosts;

/// A little longer than the host's own two minutes, which is the limit that counts.
const WINDOW: Duration = Duration::from_secs(150);
/// Time for a new device to finish pairing before the host's list must include it.
const GUEST_PASS: Duration = Duration::from_secs(300);
const JOINS_PER_WINDOW: u8 = 10;
const PER_MINUTE: u32 = 60;
/// A wrong pairing number costs this many requests, so nobody can try all 10 000.
const WRONG_CODE_COST: u32 = 5;

#[derive(Debug)]
struct Window {
    host: EndpointId,
    expires: Instant,
    joins_left: u8,
}

#[derive(Debug)]
pub struct Book {
    file: PathBuf,
    hosts: Hosts,
    windows: HashMap<String, Window>,
    guests: HashMap<EndpointId, Instant>,
    requests: HashMap<IpAddr, (Instant, u32)>,
}

impl Book {
    pub fn open(data: &Path) -> Result<Self> {
        let file = data.join("devices.json");
        let hosts = match fs::read(&file) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).with_context(|| format!("{} is damaged", file.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Hosts::new(),
            Err(e) => return Err(e).context("cannot read the device list"),
        };
        Ok(Self {
            file,
            hosts,
            windows: Default::default(),
            guests: Default::default(),
            requests: Default::default(),
        })
    }

    pub fn may_connect(&mut self, id: EndpointId) -> bool {
        let now = Instant::now();
        self.guests.retain(|_, until| *until > now);
        self.hosts.contains_key(&id)
            || self.guests.contains_key(&id)
            || self.hosts.values().any(|devices| devices.contains(&id))
    }

    pub fn set_devices(&mut self, host: EndpointId, devices: Vec<EndpointId>) -> Result<()> {
        if self.hosts.get(&host) == Some(&devices) {
            return Ok(());
        }
        let mut hosts = self.hosts.clone();
        hosts.insert(host, devices);
        let tmp = self.file.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&hosts)?)?;
        fs::rename(&tmp, &self.file)?;
        self.hosts = hosts;
        Ok(())
    }

    /// One window per host. Opening a new one closes the old one.
    pub fn open_window(&mut self, host: EndpointId) -> Option<String> {
        let now = Instant::now();
        self.windows.retain(|_, w| w.expires > now && w.host != host);
        for _ in 0..100 {
            let slot = format!("{:04}", rand::rng().random_range(0..10_000));
            if !self.windows.contains_key(&slot) {
                let window = Window { host, expires: now + WINDOW, joins_left: JOINS_PER_WINDOW };
                self.windows.insert(slot.clone(), window);
                return Some(slot);
            }
        }
        None
    }

    pub fn close(&mut self, host: EndpointId) {
        self.windows.retain(|_, w| w.host != host);
    }

    pub fn join(&mut self, slot: &str, device: EndpointId) -> Option<EndpointId> {
        let now = Instant::now();
        self.windows.retain(|_, w| w.expires > now && w.joins_left > 0);
        let window = self.windows.get_mut(slot)?;
        window.joins_left -= 1;
        self.guests.insert(device, now + GUEST_PASS);
        Some(window.host)
    }

    pub fn allow_request(&mut self, from: IpAddr) -> bool {
        let now = Instant::now();
        self.requests.retain(|_, (since, _)| now - *since < Duration::from_secs(60));
        let (_, count) = self.requests.entry(network(from)).or_insert((now, 0));
        *count += 1;
        *count <= PER_MINUTE
    }

    pub fn punish(&mut self, from: IpAddr) {
        if let Some((_, count)) = self.requests.get_mut(&network(from)) {
            *count += WRONG_CODE_COST - 1;
        }
    }
}

/// One home has a whole /64 of IPv6 addresses, so those count as one.
fn network(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6([s[0], s[1], s[2], s[3], 0, 0, 0, 0].into())
        }
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh_base::SecretKey;

    fn id() -> EndpointId {
        SecretKey::generate().public()
    }

    #[test]
    fn only_listed_devices_may_connect_and_the_list_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (host, device) = (id(), id());
        let mut book = Book::open(dir.path()).unwrap();
        assert!(!book.may_connect(host));
        book.set_devices(host, vec![device]).unwrap();
        let mut book = Book::open(dir.path()).unwrap();
        assert!(book.may_connect(host) && book.may_connect(device) && !book.may_connect(id()));
        book.set_devices(host, vec![]).unwrap();
        assert!(book.may_connect(host) && !book.may_connect(device));
    }

    #[test]
    fn a_pairing_number_works_until_it_is_closed_or_used_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut book = Book::open(dir.path()).unwrap();
        let (host, device) = (id(), id());
        let slot = book.open_window(host).unwrap();
        assert_eq!(slot.len(), 4);
        assert!(!book.may_connect(device));
        assert_eq!(book.join(&slot, device), Some(host));
        assert!(book.may_connect(device));
        for _ in 1..JOINS_PER_WINDOW {
            assert!(book.join(&slot, id()).is_some());
        }
        assert!(book.join(&slot, id()).is_none(), "used up");

        let old = book.open_window(host).unwrap();
        let new = book.open_window(host).unwrap();
        assert!(old == new || book.join(&old, id()).is_none(), "the old number still works");
        book.close(host);
        assert!(book.join(&new, id()).is_none(), "closed");
    }

    #[test]
    fn guessing_numbers_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut book = Book::open(dir.path()).unwrap();
        let from: IpAddr = "2001:db8::1".parse().unwrap();
        let guesses = (0..100).take_while(|_| {
            let allowed = book.allow_request(from);
            book.punish(from);
            allowed
        });
        assert_eq!(guesses.count(), (PER_MINUTE / WRONG_CODE_COST) as usize);
        assert!(!book.allow_request("2001:db8::2".parse().unwrap()), "same home network");
        assert!(book.allow_request("192.0.2.1".parse().unwrap()));
    }
}
