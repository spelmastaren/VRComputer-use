//! Carries local TCP and UDP ports over one peer-to-peer connection.
//!
//! The two ends keep their sockets on 127.0.0.1, so a program such as Moonlight never sees that
//! the network underneath changed. TCP connections continue over a new connection, see
//! `stream.rs`. UDP becomes QUIC datagrams: a late video packet is dropped, never resent, just as
//! on a normal network.

use std::{
    collections::{HashMap, HashSet},
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use bytes::{BufMut, Bytes, BytesMut};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use tokio::{
    net::{TcpListener, TcpStream, UdpSocket},
    sync::watch,
    task::JoinSet,
};
use tracing::debug;

use crate::stream::Pipe;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp,
    Udp,
}

/// Opens `listen` on this device and connects it to `port` on the other device's 127.0.0.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Forward {
    pub proto: Proto,
    pub listen: SocketAddr,
    pub port: u16,
}

impl Forward {
    /// The same port number on 127.0.0.1, which is what Moonlight and the control channel need.
    pub fn same(proto: Proto, port: u16) -> Self {
        Self { proto, listen: (Ipv4Addr::LOCALHOST, port).into(), port }
    }
}

/// The ports one Sunshine instance uses, given its base port (47989 by default).
pub fn sunshine_ports(base: u16) -> [(Proto, u16); 6] {
    [
        (Proto::Tcp, base - 5),
        (Proto::Tcp, base),
        (Proto::Tcp, base + 21),
        (Proto::Udp, base + 9),
        (Proto::Udp, base + 10),
        (Proto::Udp, base + 11),
    ]
}

/// Ports on this device that a paired device may reach. Everything else is refused.
pub type Exposed = Arc<Mutex<HashSet<(Proto, u16)>>>;

const HEADER: usize = 11;
const TO_EXPOSED: u8 = 0;
const TO_FORWARD: u8 = 1;
/// Sent all the time, so that both sides notice quickly when the path is gone.
const HEARTBEAT: &[u8] = b"hb";
const HEARTBEAT_EVERY: Duration = Duration::from_millis(200);
/// How long a TCP connection waits for the devices to find each other again.
pub const RESUME_WITHIN: Duration = Duration::from_secs(60);
const ACCEPTED: u8 = 0;
const REFUSED: u8 = 1;
const FLOW_IDLE: Duration = Duration::from_secs(120);
const MAX_FLOWS: usize = 256;
const SOCKET_BUFFER: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct FlowId {
    to: u8,
    port: u16,
    flow: u32,
}

fn encode(id: FlowId, msg: u16, index: u8, count: u8, payload: &[u8]) -> Bytes {
    let mut out = BytesMut::with_capacity(HEADER + payload.len());
    out.put_u8(id.to);
    out.put_u16(id.port);
    out.put_u32(id.flow);
    out.put_u16(msg);
    out.put_u8(index);
    out.put_u8(count);
    out.put_slice(payload);
    out.freeze()
}

struct Part {
    id: FlowId,
    msg: u16,
    index: u8,
    count: u8,
    payload: Bytes,
}

fn decode(mut data: Bytes) -> Option<Part> {
    if data.len() < HEADER {
        return None;
    }
    let h = data.split_to(HEADER);
    let part = Part {
        id: FlowId {
            to: h[0],
            port: u16::from_be_bytes([h[1], h[2]]),
            flow: u32::from_be_bytes([h[3], h[4], h[5], h[6]]),
        },
        msg: u16::from_be_bytes([h[7], h[8]]),
        index: h[9],
        count: h[10],
        payload: data,
    };
    (part.id.to <= TO_FORWARD && part.index < part.count).then_some(part)
}

/// Puts packets that were too large for one datagram back together. Only the newest message per
/// flow is kept: if a part is lost, the packet is lost, as with ordinary UDP.
#[derive(Default)]
struct Joiner(HashMap<FlowId, (u16, Vec<Option<Bytes>>)>);

impl Joiner {
    fn add(&mut self, part: Part) -> Option<(FlowId, Bytes)> {
        if part.count == 1 {
            return Some((part.id, part.payload));
        }
        if self.0.len() >= MAX_FLOWS && !self.0.contains_key(&part.id) {
            self.0.clear();
        }
        let slot = self.0.entry(part.id).or_default();
        if slot.0 != part.msg || slot.1.len() != part.count as usize {
            *slot = (part.msg, vec![None; part.count as usize]);
        }
        slot.1[part.index as usize] = Some(part.payload);
        if slot.1.iter().any(Option::is_none) {
            return None;
        }
        let (_, parts) = self.0.remove(&part.id)?;
        Some((part.id, parts.into_iter().flatten().flatten().collect()))
    }
}

struct Listener {
    socket: Arc<UdpSocket>,
    /// Local program address <-> flow number.
    flows: Mutex<HashMap<u32, (SocketAddr, Instant)>>,
}

/// One paired device. Sockets and flows live here and not on the connection, so they survive a
/// reconnect.
pub struct Tunnel {
    conn: watch::Sender<Option<Connection>>,
    exposed: Exposed,
    listeners: Mutex<HashMap<u16, Arc<Listener>>>,
    targets: Mutex<HashMap<FlowId, (Arc<UdpSocket>, Instant)>>,
    next_msg: std::sync::atomic::AtomicU16,
    next_flow: std::sync::atomic::AtomicU32,
    /// TCP connections that the other device opened to a program here.
    pipes: Mutex<HashMap<u64, Arc<Served>>>,
    last_heard: Mutex<Instant>,
}

struct Served {
    pipe: Arc<Pipe>,
    port: u16,
    /// Raised by each new carrier. The previous one then stops and gives up its turn.
    generation: watch::Sender<u64>,
    turn: tokio::sync::Mutex<()>,
    lost: Mutex<Option<Instant>>,
}

impl Tunnel {
    pub fn new(exposed: Exposed) -> Arc<Self> {
        Arc::new(Self {
            conn: watch::Sender::new(None),
            exposed,
            listeners: Default::default(),
            targets: Default::default(),
            next_msg: Default::default(),
            // A restarted app must not reuse the flow numbers of its previous run.
            next_flow: rand::random::<u32>().into(),
            pipes: Default::default(),
            last_heard: Mutex::new(Instant::now()),
        })
    }

    pub fn connection(&self) -> Option<Connection> {
        self.conn.borrow().clone().filter(|c| c.close_reason().is_none())
    }

    /// Time since anything arrived from the other device.
    pub fn silence(&self) -> Duration {
        self.last_heard.lock().unwrap().elapsed()
    }

    pub fn watch(&self) -> watch::Receiver<Option<Connection>> {
        self.conn.subscribe()
    }

    fn allowed(&self, proto: Proto, port: u16) -> bool {
        self.exposed.lock().unwrap().contains(&(proto, port))
    }

    /// Runs one connection until it ends. A newer connection from the same device replaces it.
    pub async fn run(self: &Arc<Self>, conn: Connection) {
        if let Some(old) = self.conn.send_replace(Some(conn.clone())) {
            old.close(1u32.into(), b"replaced");
        }
        *self.last_heard.lock().unwrap() = Instant::now();
        let mut streams = JoinSet::new();
        let mut joiner = Joiner::default();
        let mut heartbeat = tokio::time::interval(HEARTBEAT_EVERY);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    conn.send_datagram(Bytes::from_static(HEARTBEAT)).ok();
                    self.drop_lost_pipes();
                }
                datagram = conn.read_datagram() => match datagram {
                    Ok(data) => {
                        *self.last_heard.lock().unwrap() = Instant::now();
                        if let Some((id, payload)) = decode(data).and_then(|p| joiner.add(p)) {
                            self.deliver(id, &payload).await;
                        }
                    }
                    Err(_) => break,
                },
                stream = conn.accept_bi() => match stream {
                    Ok((tx, rx)) => {
                        let this = self.clone();
                        streams.spawn(async move {
                            if let Err(e) = this.serve_stream(tx, rx).await {
                                debug!("stream ended: {e:#}");
                            }
                        });
                    }
                    Err(_) => break,
                },
                Some(_) = streams.join_next() => {}
            }
        }
        self.conn.send_if_modified(|current| {
            let ours = current.as_ref().is_some_and(|c| c.stable_id() == conn.stable_id());
            if ours {
                *current = None;
            }
            ours
        });
    }

    /// Ends connections that nobody came back for, and those to a port that was closed.
    fn drop_lost_pipes(&self) {
        self.pipes.lock().unwrap().retain(|_, served| {
            let lost = served.lost.lock().unwrap().is_some_and(|since| since.elapsed() > RESUME_WITHIN);
            let keep = !lost && self.allowed(Proto::Tcp, served.port);
            if !keep {
                served.pipe.close();
            }
            keep
        });
    }

    async fn serve_stream(&self, mut tx: SendStream, mut rx: RecvStream) -> Result<()> {
        let mut head = [0; 18];
        tokio::time::timeout(Duration::from_secs(5), rx.read_exact(&mut head)).await??;
        let port = u16::from_be_bytes([head[0], head[1]]);
        let id = u64::from_be_bytes(head[2..10].try_into().expect("8 bytes"));
        let peer_received = u64::from_be_bytes(head[10..].try_into().expect("8 bytes"));

        let known = self.pipes.lock().unwrap().get(&id).cloned();
        let served = async {
            ensure!(self.allowed(Proto::Tcp, port), "port {port} is not exposed");
            if let Some(served) = known {
                return Ok(served);
            }
            ensure!(peer_received == 0, "that connection is gone");
            let tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
            let served = Arc::new(Served {
                pipe: Pipe::new(tcp),
                port,
                generation: watch::Sender::new(0),
                turn: Default::default(),
                lost: Default::default(),
            });
            self.pipes.lock().unwrap().insert(id, served.clone());
            Ok(served)
        };
        let served = match served.await {
            Ok(served) => served,
            Err(e) => {
                tx.write_all(&answer(REFUSED, 0)).await?;
                tx.finish()?;
                tx.stopped().await.ok();
                return Err(e);
            }
        };
        served.generation.send_modify(|g| *g += 1);
        let mut newer = served.generation.subscribe();
        let _turn = served.turn.lock().await;
        *served.lost.lock().unwrap() = None;
        let carry = async {
            tx.write_all(&answer(ACCEPTED, served.pipe.received())).await?;
            served.pipe.carry(&mut tx, &mut rx, peer_received).await
        };
        tokio::select! {
            result = carry => {
                match result {
                    Ok(()) => drop(self.pipes.lock().unwrap().remove(&id)),
                    Err(_) => *served.lost.lock().unwrap() = Some(Instant::now()),
                }
                result
            }
            _ = newer.changed() => Ok(()),
        }
    }

    /// Carries one local connection to `port` on the other device, over as many connections
    /// between the devices as it takes.
    async fn carry_local(self: Arc<Self>, tcp: TcpStream, port: u16) -> Result<()> {
        let pipe = Pipe::new(tcp);
        let id: u64 = rand::random();
        let mut conns = self.conn.subscribe();
        let mut accepted = false;
        let mut carried = Instant::now();
        loop {
            // A program that has not got through yet should soon know that it cannot.
            let patience = if accepted { RESUME_WITHIN } else { Duration::from_secs(5) };
            if carried.elapsed() > patience {
                pipe.close();
                return Ok(());
            }
            let wait = conns.wait_for(|c| c.as_ref().is_some_and(|c| c.close_reason().is_none()));
            let conn = match tokio::time::timeout(patience.saturating_sub(carried.elapsed()), wait).await {
                Ok(Ok(conn)) => conn.clone().expect("checked above"),
                _ => {
                    pipe.close();
                    return Ok(());
                }
            };
            let attempt = async {
                let (mut tx, mut rx) = conn.open_bi().await?;
                let mut head = [0; 18];
                head[..2].copy_from_slice(&port.to_be_bytes());
                head[2..10].copy_from_slice(&id.to_be_bytes());
                head[10..].copy_from_slice(&pipe.received().to_be_bytes());
                tx.write_all(&head).await?;
                let mut answer = [0; 9];
                rx.read_exact(&mut answer).await?;
                if answer[0] != ACCEPTED {
                    return Ok(());
                }
                accepted = true;
                let peer_received = u64::from_be_bytes(answer[1..].try_into().expect("8 bytes"));
                let result = pipe.carry(&mut tx, &mut rx, peer_received).await;
                carried = Instant::now();
                result
            };
            match attempt.await {
                Ok(()) => return Ok(()),
                Err(e) => debug!("connection to port {port} pauses: {e:#}"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn send(&self, id: FlowId, payload: &[u8]) {
        let Some(conn) = self.connection() else { return };
        let Some(max) = conn.max_datagram_size() else { return };
        let room = max.saturating_sub(HEADER).max(1);
        let count = payload.len().div_ceil(room).max(1);
        if count > u8::MAX as usize {
            return;
        }
        let msg = self.next_msg.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if payload.is_empty() {
            conn.send_datagram(encode(id, msg, 0, 1, payload)).ok();
        }
        for (i, chunk) in payload.chunks(room).enumerate() {
            // When the network cannot keep up, the oldest queued datagram is dropped.
            conn.send_datagram(encode(id, msg, i as u8, count as u8, chunk)).ok();
        }
    }

    async fn deliver(self: &Arc<Self>, id: FlowId, payload: &[u8]) {
        if id.to == TO_FORWARD {
            let Some(listener) = self.listeners.lock().unwrap().get(&id.port).cloned() else { return };
            let to = listener.flows.lock().unwrap().get(&id.flow).map(|f| f.0);
            if let Some(to) = to {
                listener.socket.send_to(payload, to).await.ok();
            }
            return;
        }
        if !self.allowed(Proto::Udp, id.port) {
            return;
        }
        let known = self.targets.lock().unwrap().get_mut(&id).map(|t| {
            t.1 = Instant::now();
            t.0.clone()
        });
        let socket = match known {
            Some(socket) => socket,
            None => match self.open_target(id).await {
                Ok(socket) => socket,
                Err(e) => return debug!("cannot reach local UDP port {}: {e:#}", id.port),
            },
        };
        socket.send(payload).await.ok();
    }

    async fn open_target(self: &Arc<Self>, id: FlowId) -> Result<Arc<UdpSocket>> {
        let socket = Arc::new(bind_udp((Ipv4Addr::LOCALHOST, 0).into())?);
        socket.connect((Ipv4Addr::LOCALHOST, id.port)).await?;
        {
            let mut targets = self.targets.lock().unwrap();
            targets.retain(|_, t| t.1.elapsed() < FLOW_IDLE);
            ensure!(targets.len() < MAX_FLOWS, "too many flows");
            targets.insert(id, (socket.clone(), Instant::now()));
        }
        let (this, reader) = (Arc::downgrade(self), socket.clone());
        tokio::spawn(async move {
            let mut buf = vec![0; 65536];
            loop {
                let read = tokio::time::timeout(FLOW_IDLE, reader.recv(&mut buf)).await;
                let Some(this) = this.upgrade() else { return };
                match read {
                    Ok(Ok(n)) => {
                        if let Some(t) = this.targets.lock().unwrap().get_mut(&id) {
                            t.1 = Instant::now();
                        }
                        this.send(FlowId { to: TO_FORWARD, ..id }, &buf[..n]);
                    }
                    // The program is not listening yet, or not any more.
                    Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(20)).await,
                    Err(_) => {}
                }
                let mut targets = this.targets.lock().unwrap();
                match targets.get(&id) {
                    Some(t) if t.1.elapsed() < FLOW_IDLE => {}
                    _ => {
                        targets.remove(&id);
                        return;
                    }
                }
            }
        });
        Ok(socket)
    }

    /// Binds the local socket right away, so a port that is taken is reported to the caller. The
    /// returned task ends when it is aborted.
    pub async fn forward(self: &Arc<Self>, f: Forward) -> Result<tokio::task::JoinHandle<()>> {
        ensure!(f.listen.ip().is_loopback(), "only loopback addresses may be opened");
        let taken = || format!("local port {} is already in use", f.listen);
        match f.proto {
            Proto::Tcp => {
                let listener = TcpListener::bind(f.listen).await.with_context(taken)?;
                let this = self.clone();
                Ok(tokio::spawn(async move {
                    let mut streams = JoinSet::new();
                    loop {
                        tokio::select! {
                            tcp = listener.accept() => {
                                let Ok((tcp, _)) = tcp else {
                                    tokio::time::sleep(Duration::from_millis(50)).await;
                                    continue;
                                };
                                // Without a connection the program sees a closed socket at once.
                                if this.connection().is_some() {
                                    streams.spawn(this.clone().carry_local(tcp, f.port));
                                }
                            }
                            Some(_) = streams.join_next() => {}
                        }
                    }
                }))
            }
            Proto::Udp => {
                let listener = Arc::new(Listener {
                    socket: Arc::new(bind_udp(f.listen).with_context(taken)?),
                    flows: Default::default(),
                });
                self.listeners.lock().unwrap().insert(f.port, listener.clone());
                let this = self.clone();
                Ok(tokio::spawn(async move {
                    let mut by_addr = HashMap::<SocketAddr, u32>::new();
                    let mut buf = vec![0; 65536];
                    loop {
                        // Windows reports an earlier unreachable receiver here. It is harmless.
                        let Ok((n, from)) = listener.socket.recv_from(&mut buf).await else {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                            continue;
                        };
                        let flow = *by_addr.entry(from).or_insert_with(|| {
                            this.next_flow.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        });
                        {
                            let mut flows = listener.flows.lock().unwrap();
                            flows.insert(flow, (from, Instant::now()));
                            if flows.len() > MAX_FLOWS {
                                flows.retain(|_, f| f.1.elapsed() < FLOW_IDLE);
                                by_addr.retain(|_, id| flows.contains_key(id));
                            }
                        }
                        this.send(FlowId { to: TO_EXPOSED, port: f.port, flow }, &buf[..n]);
                    }
                }))
            }
        }
    }

    pub fn stop_forward(&self, f: Forward) {
        if f.proto == Proto::Udp {
            self.listeners.lock().unwrap().remove(&f.port);
        }
    }
}

/// Video frames arrive in bursts, so the default socket buffers are too small.
fn bind_udp(addr: SocketAddr) -> Result<UdpSocket> {
    let socket = socket2::Socket::new(socket2::Domain::for_address(addr), socket2::Type::DGRAM, None)?;
    socket.set_recv_buffer_size(SOCKET_BUFFER).ok();
    socket.set_send_buffer_size(SOCKET_BUFFER).ok();
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    Ok(UdpSocket::from_std(socket.into())?)
}

fn answer(status: u8, received: u64) -> [u8; 9] {
    let mut out = [status; 9];
    out[1..].copy_from_slice(&received.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: FlowId = FlowId { to: TO_FORWARD, port: 47998, flow: 7 };

    #[test]
    fn large_packets_are_put_back_together_in_any_order() {
        let data: Vec<u8> = (0..2500u32).map(|i| i as u8).collect();
        let parts: Vec<_> = data.chunks(1000).enumerate().map(|(i, c)| encode(ID, 1, i as u8, 3, c)).collect();
        let mut joiner = Joiner::default();
        assert!(joiner.add(decode(parts[2].clone()).unwrap()).is_none());
        assert!(joiner.add(decode(parts[0].clone()).unwrap()).is_none());
        let (id, joined) = joiner.add(decode(parts[1].clone()).unwrap()).unwrap();
        assert_eq!((id, joined.to_vec()), (ID, data));
    }

    #[test]
    fn a_lost_part_does_not_mix_two_packets() {
        let mut joiner = Joiner::default();
        assert!(joiner.add(decode(encode(ID, 1, 0, 2, b"old")).unwrap()).is_none());
        assert!(joiner.add(decode(encode(ID, 2, 1, 2, b"new")).unwrap()).is_none());
        let (_, joined) = joiner.add(decode(encode(ID, 2, 0, 2, b"a ")).unwrap()).unwrap();
        assert_eq!(&joined[..], b"a new");
    }

    #[test]
    fn garbage_is_ignored() {
        assert!(decode(Bytes::from_static(b"short")).is_none());
        assert!(decode(encode(ID, 1, 3, 3, b"index past the end")).is_none());
        assert!(decode(encode(ID, 1, 0, 0, b"no parts")).is_none());
    }

    #[test]
    fn sunshine_default_ports() {
        let ports = sunshine_ports(47989);
        assert!(ports.contains(&(Proto::Tcp, 47984)) && ports.contains(&(Proto::Tcp, 48010)));
        assert!(ports.contains(&(Proto::Udp, 47998)) && ports.contains(&(Proto::Udp, 48000)));
    }
}
