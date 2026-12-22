//! Who is where right now, and which pairing numbers are open. Kept in memory only: hosts
//! register again by themselves when the server restarts.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use iroh::{endpoint::Connection, EndpointId};
use rand::Rng;

/// A little longer than the host's own two minutes, which is the limit that counts.
const WINDOW: Duration = Duration::from_secs(150);
const JOINS_PER_WINDOW: u8 = 10;
const PER_MINUTE: u32 = 60;
/// A wrong pairing number costs this many requests, so nobody can try all 10 000.
const WRONG_CODE_COST: u32 = 5;

#[derive(Debug)]
pub struct Host<C = Connection> {
    /// The line that calls to this host are sent on.
    pub line: C,
    pub addrs: Vec<SocketAddr>,
    pub devices: Vec<EndpointId>,
}

#[derive(Debug)]
struct Window {
    host: EndpointId,
    expires: Instant,
    joins_left: u8,
}

#[derive(Debug)]
pub struct Book<C = Connection> {
    hosts: HashMap<EndpointId, Host<C>>,
    windows: HashMap<String, Window>,
    requests: HashMap<IpAddr, (Instant, u32)>,
}

impl<C> Default for Book<C> {
    fn default() -> Self {
        Self { hosts: HashMap::new(), windows: HashMap::new(), requests: HashMap::new() }
    }
}

/// Why a device got no address.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Refusal {
    Offline,
    NotPaired,
    UnknownCode,
}

impl<C> Book<C> {
    pub fn register(&mut self, id: EndpointId, host: Host<C>) {
        self.hosts.insert(id, host);
    }

    pub fn has_line(&self, id: EndpointId, is_line: impl FnOnce(&C) -> bool) -> bool {
        self.hosts.get(&id).is_some_and(|h| is_line(&h.line))
    }

    /// Forgets the host if `is_line` says that its current line is the one that ended.
    pub fn gone(&mut self, id: EndpointId, is_line: impl FnOnce(&C) -> bool) {
        if self.hosts.get(&id).is_some_and(|h| is_line(&h.line)) {
            self.hosts.remove(&id);
        }
    }

    pub fn call(&self, host: EndpointId, device: EndpointId) -> Result<&Host<C>, Refusal> {
        let host = self.hosts.get(&host).ok_or(Refusal::Offline)?;
        host.devices.contains(&device).then_some(host).ok_or(Refusal::NotPaired)
    }

    /// One window per host. Opening a new one closes the old one.
    pub fn open_window(&mut self, host: EndpointId) -> Option<String> {
        if !self.hosts.contains_key(&host) {
            return None;
        }
        let now = Instant::now();
        self.windows.retain(|_, w| w.expires > now && w.host != host);
        (0..100).find_map(|_| {
            let slot = format!("{:04}", rand::rng().random_range(0..10_000));
            if self.windows.contains_key(&slot) {
                return None;
            }
            let window = Window { host, expires: now + WINDOW, joins_left: JOINS_PER_WINDOW };
            self.windows.insert(slot.clone(), window);
            Some(slot)
        })
    }

    pub fn close_window(&mut self, host: EndpointId) {
        self.windows.retain(|_, w| w.host != host);
    }

    pub fn join(&mut self, slot: &str) -> Result<(EndpointId, &Host<C>), Refusal> {
        let now = Instant::now();
        self.windows.retain(|_, w| w.expires > now && w.joins_left > 0);
        let window = self.windows.get_mut(slot).ok_or(Refusal::UnknownCode)?;
        window.joins_left -= 1;
        let id = window.host;
        Ok((id, self.hosts.get(&id).ok_or(Refusal::Offline)?))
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
    use iroh::SecretKey;

    fn id() -> EndpointId {
        SecretKey::generate().public()
    }

    fn host(line: u8, devices: Vec<EndpointId>) -> Host<u8> {
        Host { line, addrs: vec![], devices }
    }

    #[test]
    fn only_paired_devices_learn_where_a_host_is() {
        let (h, device) = (id(), id());
        let mut book = Book::default();
        assert_eq!(book.call(h, device).unwrap_err(), Refusal::Offline);
        book.register(h, host(1, vec![device]));
        assert!(book.call(h, device).is_ok());
        assert_eq!(book.call(h, id()).unwrap_err(), Refusal::NotPaired);
        book.register(h, host(2, vec![]));
        assert_eq!(book.call(h, device).unwrap_err(), Refusal::NotPaired, "removed");
    }

    #[test]
    fn an_old_line_that_ends_does_not_hide_a_host_that_came_back() {
        let (h, device) = (id(), id());
        let mut book = Book::default();
        book.register(h, host(1, vec![device]));
        book.register(h, host(2, vec![device]));
        book.gone(h, |line| *line == 1);
        assert!(book.call(h, device).is_ok());
        book.gone(h, |line| *line == 2);
        assert_eq!(book.call(h, device).unwrap_err(), Refusal::Offline);
    }

    #[test]
    fn a_pairing_number_works_until_it_is_closed_or_used_up() {
        let h = id();
        let mut book = Book::default();
        assert!(book.open_window(h).is_none(), "the host is not here");
        book.register(h, host(1, vec![]));
        let slot = book.open_window(h).unwrap();
        assert_eq!(slot.len(), 4);
        for _ in 0..JOINS_PER_WINDOW {
            assert_eq!(book.join(&slot).unwrap().0, h);
        }
        assert_eq!(book.join(&slot).unwrap_err(), Refusal::UnknownCode, "used up");

        let old = book.open_window(h).unwrap();
        let new = book.open_window(h).unwrap();
        assert!(old == new || book.join(&old).is_err(), "the old number still works");
        book.close_window(h);
        assert!(book.join(&new).is_err(), "closed");
    }

    #[test]
    fn guessing_numbers_is_stopped() {
        let mut book = Book::<u8>::default();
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
