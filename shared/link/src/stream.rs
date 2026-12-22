//! One local TCP connection, carried in a way that survives losing the network.
//!
//! Each side keeps what it has sent until the other side has confirmed it. When the devices find
//! each other again over a new connection, both say how much they have received, and continue
//! from there. The program at each end never notices.

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Mutex,
    },
};

use anyhow::{bail, ensure, Result};
use bytes::Bytes;
use iroh::endpoint::{RecvStream, SendStream};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{
        tcp::{OwnedReadHalf, OwnedWriteHalf},
        TcpStream,
    },
    sync::{mpsc, Notify},
    task::JoinHandle,
};

const CHUNK: usize = 16 * 1024;
/// Sent but not yet confirmed. When it is full, the program has to wait, as with any TCP.
const WINDOW: usize = 2 * 1024 * 1024;

const DATA: u8 = 0;
const END: u8 = 1;
const CONFIRM: u8 = 2;

#[derive(Default)]
struct Out {
    /// Position of the first byte in `bytes`. The end of the stream counts as one more byte.
    start: u64,
    bytes: VecDeque<u8>,
    ended: bool,
    end_confirmed: bool,
}

pub struct Pipe {
    out: Mutex<Out>,
    out_changed: Notify,
    room: Notify,
    received: AtomicU64,
    received_changed: Notify,
    to_app: mpsc::Sender<Bytes>,
    peer_ended: AtomicU64,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl Pipe {
    pub fn new(tcp: TcpStream) -> std::sync::Arc<Self> {
        tcp.set_nodelay(true).ok();
        let (from_app, app) = tcp.into_split();
        let (to_app, queue) = mpsc::channel(64);
        let pipe = std::sync::Arc::new(Self {
            out: Default::default(),
            out_changed: Notify::new(),
            room: Notify::new(),
            received: AtomicU64::new(0),
            received_changed: Notify::new(),
            to_app,
            peer_ended: AtomicU64::new(0),
            tasks: Default::default(),
        });
        let reader = tokio::spawn(read_app(std::sync::Arc::downgrade(&pipe), from_app));
        let writer = tokio::spawn(write_app(queue, app));
        *pipe.tasks.lock().unwrap() = vec![reader, writer];
        pipe
    }

    pub fn received(&self) -> u64 {
        self.received.load(SeqCst)
    }

    fn done(&self) -> bool {
        self.peer_ended.load(SeqCst) == 1 && self.out.lock().unwrap().end_confirmed
    }

    /// Forgets what the other side has received.
    fn confirm(&self, position: u64) -> Result<()> {
        let mut out = self.out.lock().unwrap();
        let end = out.start + out.bytes.len() as u64;
        ensure!(position <= end + out.ended as u64, "the other side confirmed too much");
        if position < out.start {
            return Ok(());
        }
        out.end_confirmed |= position > end;
        let count = (position.min(end) - out.start) as usize;
        out.bytes.drain(..count);
        out.start += count as u64;
        drop(out);
        self.room.notify_one();
        self.out_changed.notify_one();
        Ok(())
    }

    /// Carries data over one QUIC stream. Ok when both directions are finished. After an error,
    /// or after being dropped, it can be called again with a new stream.
    pub async fn carry(&self, tx: &mut SendStream, rx: &mut RecvStream, peer_received: u64) -> Result<()> {
        self.confirm(peer_received)?;
        tokio::try_join!(self.send(tx, peer_received), self.receive(rx))?;
        Ok(())
    }

    async fn send(&self, tx: &mut SendStream, mut position: u64) -> Result<()> {
        let mut confirmed = u64::MAX;
        loop {
            let received = self.received();
            if received != confirmed {
                confirmed = received;
                tx.write_all(&header(CONFIRM, received)).await?;
            }
            enum Next {
                Data(Vec<u8>),
                End,
                Wait,
            }
            let next = {
                let out = self.out.lock().unwrap();
                let end = out.start + out.bytes.len() as u64;
                ensure!(position >= out.start, "lost data");
                if position < end {
                    let from = (position - out.start) as usize;
                    Next::Data(out.bytes.range(from..(from + CHUNK).min(out.bytes.len())).copied().collect())
                } else if out.ended && position == end {
                    Next::End
                } else {
                    Next::Wait
                }
            };
            match next {
                Next::Data(data) => {
                    let mut frame = header(DATA, data.len() as u64).to_vec();
                    frame.extend_from_slice(&data);
                    tx.write_all(&frame).await?;
                    position += data.len() as u64;
                }
                Next::End => {
                    tx.write_all(&header(END, 0)).await?;
                    position += 1;
                }
                Next::Wait if self.done() && self.received() == confirmed => {
                    tx.finish()?;
                    // Wait until the last confirmation has arrived.
                    tx.stopped().await?;
                    return Ok(());
                }
                Next::Wait => tokio::select! {
                    _ = self.out_changed.notified() => {}
                    _ = self.received_changed.notified() => {}
                },
            }
        }
    }

    async fn receive(&self, rx: &mut RecvStream) -> Result<()> {
        loop {
            let mut head = [0; 9];
            match rx.read_exact(&mut head).await {
                Ok(()) => {}
                Err(_) if self.done() => return Ok(()),
                Err(e) => return Err(e.into()),
            }
            let value = u64::from_be_bytes(head[1..].try_into().expect("8 bytes"));
            match head[0] {
                DATA => {
                    ensure!(value as usize <= CHUNK, "too much data at once");
                    let mut data = vec![0; value as usize];
                    rx.read_exact(&mut data).await?;
                    // Counted in the same step as it is handed over, so nothing is lost or
                    // repeated if this stream ends here.
                    // A program that has closed gets nothing more, but the stream still ends well.
                    if let Ok(place) = self.to_app.reserve().await {
                        place.send(data.into());
                    }
                    self.received.fetch_add(value, SeqCst);
                    self.received_changed.notify_one();
                }
                END => {
                    if let Ok(place) = self.to_app.reserve().await {
                        place.send(Bytes::new());
                    }
                    self.peer_ended.store(1, SeqCst);
                    self.received.fetch_add(1, SeqCst);
                    self.received_changed.notify_one();
                }
                CONFIRM => self.confirm(value)?,
                _ => bail!("unknown message"),
            }
        }
    }

    pub fn close(&self) {
        self.tasks.lock().unwrap().drain(..).for_each(|t| t.abort());
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // The reader ends here. The writer ends by itself when the queue is empty and closed.
        if let Some(reader) = self.tasks.get_mut().ok().and_then(|t| (!t.is_empty()).then(|| t.remove(0))) {
            reader.abort();
        }
    }
}

fn header(kind: u8, value: u64) -> [u8; 9] {
    let mut out = [kind; 9];
    out[1..].copy_from_slice(&value.to_be_bytes());
    out
}

async fn read_app(pipe: std::sync::Weak<Pipe>, mut app: OwnedReadHalf) {
    let mut buf = vec![0; CHUNK];
    loop {
        let n = app.read(&mut buf).await.unwrap_or(0);
        let Some(pipe) = pipe.upgrade() else { return };
        {
            let mut out = pipe.out.lock().unwrap();
            if n == 0 {
                out.ended = true;
            } else {
                out.bytes.extend(&buf[..n]);
            }
        }
        pipe.out_changed.notify_one();
        if n == 0 {
            return;
        }
        while pipe.out.lock().unwrap().bytes.len() >= WINDOW {
            pipe.room.notified().await;
        }
    }
}

async fn write_app(mut queue: mpsc::Receiver<Bytes>, mut app: OwnedWriteHalf) {
    while let Some(data) = queue.recv().await {
        if data.is_empty() || app.write_all(&data).await.is_err() {
            break;
        }
    }
    app.shutdown().await.ok();
}
