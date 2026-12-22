//! Puts the parts together.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use vrcu_protocol::Monitor;

use crate::admin;
use crate::hub::Hub;
use crate::net::Net;
use crate::platform::{Display, Input, Platform, PAUSE};
use crate::server::{self, Identity};
use crate::steamvr::Steamvr;
use crate::store::Store;
use crate::sunshine::Sunshine;

const CURSOR_INTERVAL: Duration = Duration::from_millis(8);
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_INTERVAL: Duration = Duration::from_millis(33);
const DISPLAY_INTERVAL: Duration = Duration::from_secs(1);

pub struct Options {
    pub data_dir: PathBuf,
    pub listen: SocketAddr,
    pub sunshine: Option<PathBuf>,
}

#[derive(Clone)]
pub struct Parts {
    pub hub: Arc<Hub>,
    pub net: Arc<Net>,
    pub sunshine: Arc<Sunshine>,
    pub steamvr: Arc<Steamvr>,
    pub has_sunshine: bool,
}

/// Where the installed service keeps its data, then where a host that was
/// started by hand does.
pub fn data_dirs() -> [PathBuf; 2] {
    let dir = |variable: &str, fallback: &str| {
        std::env::var_os(variable).map_or_else(|| PathBuf::from(fallback), PathBuf::from).join("VRComputerUse")
    };
    if cfg!(windows) {
        [dir("ProgramData", r"C:\ProgramData"), dir("LOCALAPPDATA", ".")]
    } else {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
        [PathBuf::from("/var/lib/vrcu-host"), home.join(".local/share/vrcu-host")]
    }
}

/// Runs the host until it fails.
pub async fn run(options: Options, platform: Arc<dyn Platform>) -> Result<()> {
    let store = Store::open(&options.data_dir)?;
    let identity = Identity::open(&options.data_dir)?;
    let listener = TcpListener::bind(options.listen)
        .await
        .with_context(|| format!("port {} is in use; is the host already running?", options.listen.port()))?;
    let (input, inputs) = mpsc::channel();
    let hub = Arc::new(Hub::new(store, input));
    let has_sunshine = options.sunshine.is_some();
    let sunshine = Sunshine::new(options.sunshine, options.listen.ip().is_loopback(), hub.clone())?;
    let control_port = listener.local_addr()?.port();
    let net = Net::start(&options.data_dir, hub.clone(), identity.cert_sha256.clone(), control_port).await?;

    let steamvr = Steamvr::new(platform.clone());

    // Input and screens belong to a Windows desktop, which is set per thread.
    {
        let platform = platform.clone();
        thread::Builder::new().name("input".into()).spawn(move || {
            let mut inject = platform.injector();
            perform(&inputs, &mut *inject);
        })?;
    }
    {
        let (hub, net, sunshine) = (hub.clone(), net.clone(), sunshine.clone());
        thread::Builder::new().name("watch".into()).spawn(move || watch(&*platform, &hub, &net, &sunshine))?;
    }
    tokio::spawn(sunshine.clone().run());
    tracing::info!(address = %listener.local_addr()?, "ready");
    let parts = Parts { hub, net, sunshine, steamvr, has_sunshine };
    tokio::select! {
        _ = server::serve(listener, identity, parts.clone()) => Ok(()),
        result = admin::serve(&options.data_dir, parts) => result,
    }
}

/// Performs input as it arrives, and repeats the key that is held. A real
/// keyboard does that itself, so Windows does not do it for sent keys.
fn perform(inputs: &mpsc::Receiver<Input>, inject: &mut dyn FnMut(Input)) {
    let mut repeating: Option<(u16, Instant)> = None;
    loop {
        let input = match repeating {
            None => inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some((_, at)) => inputs.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        match input {
            Ok(input) => {
                match input {
                    Input::Key { scancode, down: true } if repeats(scancode) => {
                        repeating = Some((scancode, Instant::now() + REPEAT_DELAY));
                    }
                    Input::Key { scancode, down: false } if repeating.is_some_and(|(key, _)| key == scancode) => {
                        repeating = None;
                    }
                    _ => {}
                }
                inject(input);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // Also checked after input, since steady mouse movement prevents timeouts.
        if let Some((scancode, at)) = &mut repeating {
            if *at <= Instant::now() {
                inject(Input::Key { scancode: *scancode, down: true });
                *at = Instant::now() + REPEAT_INTERVAL;
            }
        }
    }
}

/// False for modifiers, lock keys and Pause.
fn repeats(scancode: u16) -> bool {
    !matches!(scancode, 0x1D | 0x2A | 0x36 | 0x38 | 0x3A | 0x45 | 0x46 | 0xE01D | 0xE038 | 0xE05B | 0xE05C | PAUSE)
}

fn watch(platform: &dyn Platform, hub: &Hub, net: &Net, sunshine: &Sunshine) {
    let mut displays = Vec::new();
    let mut checked: Option<Instant> = None;
    loop {
        if checked.is_none_or(|at| at.elapsed() >= DISPLAY_INTERVAL) {
            checked = Some(Instant::now());
            let current = platform.displays();
            // Windows briefly has no monitors while they are switched around.
            if !current.is_empty() && current != displays {
                match layout(hub, &current) {
                    Ok(monitors) => {
                        net.set_monitors(&monitors);
                        hub.set_monitors(monitors);
                        sunshine.set_displays(current.clone());
                        displays = current;
                    }
                    Err(e) => tracing::error!("updating the monitors: {e:#}"),
                }
            }
        }
        if let Some(cursor) = platform.cursor() {
            hub.set_cursor(cursor);
        }
        thread::sleep(CURSOR_INTERVAL);
    }
}

fn layout(hub: &Hub, displays: &[Display]) -> Result<Vec<Monitor>> {
    displays
        .iter()
        .map(|d| {
            Ok(Monitor {
                id: d.id.clone(),
                name: d.name.clone(),
                x: d.x,
                y: d.y,
                width: d.width,
                height: d.height,
                refresh_hz: d.refresh_hz,
                scale: d.scale,
                primary: d.primary,
                sunshine_port: hub.with_store(|s| s.sunshine_port(&d.id))?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_key_repeats_even_while_the_mouse_moves() {
        let (send, inputs) = mpsc::channel();
        let key = |scancode, down| Input::Key { scancode, down };
        let sender = thread::spawn(move || {
            send.send(key(0x2A, true)).unwrap();
            send.send(key(0x1E, true)).unwrap();
            for _ in 0..120 {
                send.send(Input::Move { dx: 1.0, dy: 0.0 }).unwrap();
                thread::sleep(Duration::from_millis(5));
            }
            send.send(key(0x1E, false)).unwrap();
            thread::sleep(REPEAT_DELAY + REPEAT_INTERVAL * 2);
        });
        let mut done = Vec::new();
        perform(&inputs, &mut |input| done.push(input));
        sender.join().unwrap();
        let count = |wanted| done.iter().filter(|i| **i == wanted).count();
        assert!((3..=9).contains(&count(key(0x1E, true))), "{}", count(key(0x1E, true)));
        assert_eq!(count(key(0x2A, true)), 1, "shift must not repeat");
        assert_eq!(done.last(), Some(&key(0x1E, false)), "nothing may follow the release");
    }
}
