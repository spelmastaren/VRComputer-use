//! Shared state: who is connected, who controls the computer, and pairing.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;
use vrcu_protocol::{ErrorCode, FromHost, Monitor, MouseButton, Pointer, Role, ToHost};

use vrcu_link::Peer;

use crate::geometry;
use crate::platform::{Cursor, Input, PAUSE};
use crate::store::{Device, Store};

const PIN_LIFETIME: Duration = Duration::from_secs(120);
const PIN_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone)]
pub enum Event {
    Send(FromHost),
    /// The device was removed and must be disconnected.
    Removed(String),
}

struct Pin {
    digits: String,
    expires: Instant,
    attempts_left: u32,
}

struct Connection {
    device: Device,
    role: Role,
    held: HashSet<Held>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Held {
    Key(u16),
    Button(MouseButton),
}

impl Held {
    fn input(self, down: bool) -> Input {
        match self {
            Held::Key(scancode) => Input::Key { scancode, down },
            Held::Button(button) => Input::Button { button, down },
        }
    }
}

struct State {
    store: Store,
    pin: Option<Pin>,
    connections: HashMap<u64, Connection>,
    next_connection: u64,
    monitors: Vec<Monitor>,
    pointer: Pointer,
    owner: Role,
}

pub struct Hub {
    state: Mutex<State>,
    events: broadcast::Sender<Event>,
    input: Sender<Input>,
}

type Refusal = (ErrorCode, &'static str);

impl Hub {
    pub fn new(store: Store, input: Sender<Input>) -> Self {
        let state = State {
            store,
            pin: None,
            connections: HashMap::new(),
            next_connection: 0,
            monitors: Vec::new(),
            pointer: Pointer::default(),
            owner: Role::Vr,
        };
        Self { state: Mutex::new(state), events: broadcast::channel(256).0, input }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn send(&self, message: FromHost) {
        // An error only means that nobody is connected.
        let _ = self.events.send(Event::Send(message));
    }

    fn inject(&self, input: Input) {
        let _ = self.input.send(input);
    }

    pub fn with_store<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
        f(&mut self.state().store)
    }

    pub fn open_pairing(&self, digits: &str) {
        self.state().pin =
            Some(Pin { digits: digits.into(), expires: Instant::now() + PIN_LIFETIME, attempts_left: PIN_ATTEMPTS });
    }

    /// A token for the device that pairs next through the link.
    pub fn new_token(&self) -> anyhow::Result<String> {
        self.state().store.promise_token()
    }

    /// Adds the device that has paired through the link, if there is one.
    pub fn claim_paired(&self, peers: &[Peer]) {
        let mut state = self.state();
        let known = |id: &str| state.store.devices().iter().any(|d| d.peer.as_deref() == Some(id));
        // The newest is last.
        if let Some(peer) = peers.iter().rfind(|p| !known(&p.id.to_string())) {
            Self::keep_promise(&mut state, peer);
        }
    }

    fn keep_promise(state: &mut State, peer: &Peer) {
        match state.store.keep_promise(&peer.name, &peer.id.to_string()) {
            Ok(()) => state.pin = None,
            Err(e) => tracing::error!("saving the paired device: {e:#}"),
        }
    }

    pub fn cancel_pairing(&self) {
        self.state().pin = None;
    }

    pub fn is_pairing(&self) -> bool {
        self.state().pin.as_ref().is_some_and(|p| p.attempts_left > 0 && p.expires > Instant::now())
    }

    pub fn pair(&self, digits: &str, name: &str, role: Role) -> Result<(Device, String), Refusal> {
        let mut state = self.state();
        let Some(pin) = &mut state.pin else {
            return Err((ErrorCode::PinExpired, "Start pairing on the host first"));
        };
        if pin.attempts_left == 0 {
            return Err((ErrorCode::TooManyAttempts, "Start pairing again on the host"));
        }
        if pin.expires <= Instant::now() {
            return Err((ErrorCode::PinExpired, "Start pairing again on the host"));
        }
        if pin.digits != digits {
            pin.attempts_left -= 1;
            return Err((ErrorCode::BadPin, "Wrong PIN"));
        }
        state.pin = None;
        state.store.add_device(name, role).map_err(|e| {
            tracing::error!("saving the paired device: {e:#}");
            (ErrorCode::AuthFailed, "The host could not save the pairing")
        })
    }

    pub fn authenticate(&self, token: &str, peers: &[Peer]) -> Result<Device, Refusal> {
        self.claim_paired(peers);
        let mut state = self.state();
        // Only a device that has just paired knows a promised token. It was
        // not claimed above if it had been paired before, but it is the newest.
        if let Some(peer) = peers.last().filter(|_| state.store.is_promised(token)) {
            Self::keep_promise(&mut state, peer);
        }
        let device = state.store.find_device(token).cloned();
        device.ok_or((ErrorCode::AuthFailed, "This device is not paired with the host"))
    }

    pub fn remove_device(&self, id: &str) -> anyhow::Result<()> {
        self.state().store.remove_device(id)?;
        let _ = self.events.send(Event::Removed(id.into()));
        Ok(())
    }

    /// Returns None if the device was removed since it was authenticated.
    pub fn connect(&self, device: Device, role: Role) -> Option<(u64, broadcast::Receiver<Event>)> {
        let mut state = self.state();
        if !state.store.devices().iter().any(|d| d.id == device.id) {
            return None;
        }
        if let Err(e) = state.store.set_role(&device.id, role) {
            tracing::warn!("saving what a device connected as: {e:#}");
        }
        let id = state.next_connection;
        state.next_connection += 1;
        state.connections.insert(id, Connection { device, role, held: HashSet::new() });
        let events = self.events.subscribe();
        self.update_owner(&mut state);
        Some((id, events))
    }

    pub fn disconnect(&self, id: u64) {
        let mut state = self.state();
        if let Some(mut connection) = state.connections.remove(&id) {
            self.release(&mut connection);
        }
        self.update_owner(&mut state);
    }

    fn release(&self, connection: &mut Connection) {
        for held in connection.held.drain() {
            self.inject(held.input(false));
        }
    }

    /// A connected client computer takes over from the headset.
    fn update_owner(&self, state: &mut State) {
        let client = state.connections.values().any(|c| c.role == Role::Client);
        let owner = if client { Role::Client } else { Role::Vr };
        if owner == state.owner {
            return;
        }
        state.owner = owner;
        for connection in state.connections.values_mut().filter(|c| c.role != owner) {
            self.release(connection);
        }
        self.send(FromHost::InputOwner { role: owner });
    }

    /// Everything a device needs to know when it connects or has fallen behind.
    pub fn snapshot(&self) -> [FromHost; 3] {
        let state = self.state();
        [
            FromHost::Layout { monitors: state.monitors.clone() },
            FromHost::InputOwner { role: state.owner },
            FromHost::Pointer(state.pointer.clone()),
        ]
    }

    pub fn monitors(&self) -> Vec<Monitor> {
        self.state().monitors.clone()
    }

    pub fn set_monitors(&self, monitors: Vec<Monitor>) {
        let mut state = self.state();
        if state.monitors != monitors {
            state.monitors = monitors.clone();
            self.send(FromHost::Layout { monitors });
        }
    }

    pub fn set_cursor(&self, cursor: Cursor) {
        let mut state = self.state();
        let pointer = geometry::to_pointer(&state.monitors, cursor.x, cursor.y, cursor.locked, &state.pointer);
        if state.pointer != pointer {
            state.pointer = pointer.clone();
            self.send(FromHost::Pointer(pointer));
        }
    }

    pub fn connected_devices(&self) -> Vec<String> {
        self.state().connections.values().map(|c| c.device.id.clone()).collect()
    }

    /// Performs an input message. Input from a device that is not in control
    /// is ignored, since it may have been sent before the device was told.
    pub fn input(&self, connection: u64, message: &ToHost) {
        let mut state = self.state();
        let state = &mut *state;
        let Some(connection) = state.connections.get_mut(&connection) else { return };
        if connection.role != state.owner {
            return;
        }
        let mut hold = |held: Held, down: bool| {
            // Repeats are ours to make, so only changes are passed on.
            let changed = if down { connection.held.insert(held) } else { connection.held.remove(&held) };
            if changed {
                self.inject(held.input(down));
            }
        };
        match *message {
            ToHost::MouseMoveRel { dx, dy } => self.inject(Input::Move { dx, dy }),
            ToHost::MouseMoveAbs { ref monitor, x, y } => {
                if let Some(m) = state.monitors.iter().find(|m| m.id == *monitor) {
                    let (x, y) = geometry::to_desktop(geometry::rect(m), x, y);
                    self.inject(Input::MoveTo { x, y });
                }
            }
            ToHost::MouseButton { button, down } => hold(Held::Button(button), down),
            ToHost::Wheel { dx, dy } => self.inject(Input::Wheel { dx, dy }),
            ToHost::Key { scancode, down } if matches!(scancode, 0x01..=0x7F | 0xE001..=0xE07F | PAUSE) => {
                hold(Held::Key(scancode), down)
            }
            ToHost::ReleaseAll => self.release(connection),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};

    fn hub() -> (tempfile::TempDir, Hub, Receiver<Input>) {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = channel();
        (Store::open(dir.path()).map(|s| Hub::new(s, tx)).map(|h| (dir, h, rx))).unwrap()
    }

    fn join(hub: &Hub, role: Role) -> (Device, u64) {
        hub.open_pairing("123456");
        let (device, token) = hub.pair("123456", "test", role).unwrap();
        assert_eq!(hub.authenticate(&token, &[]).unwrap().id, device.id);
        (device.clone(), hub.connect(device, role).unwrap().0)
    }

    const KEY_W: ToHost = ToHost::Key { scancode: 0x11, down: true };
    const RELEASE_W: Input = Input::Key { scancode: 0x11, down: false };

    #[test]
    fn pin_works_once_and_stops_after_five_wrong_tries() {
        let (_dir, hub, _) = hub();
        let code = |r: Result<_, Refusal>| r.map(|_: (Device, String)| ()).unwrap_err().0;
        assert_eq!(code(hub.pair("000000", "x", Role::Vr)), ErrorCode::PinExpired);

        let pin = "246810";
        hub.open_pairing(pin);
        assert!(hub.pair(pin, "x", Role::Vr).is_ok());
        assert_eq!(code(hub.pair(pin, "x", Role::Vr)), ErrorCode::PinExpired);

        let pin = "246810";
        hub.open_pairing(pin);
        for _ in 0..5 {
            assert_eq!(code(hub.pair("wrong", "x", Role::Vr)), ErrorCode::BadPin);
        }
        assert_eq!(code(hub.pair(pin, "x", Role::Vr)), ErrorCode::TooManyAttempts);

        let pin = "246810";
        hub.open_pairing(pin);
        hub.state().pin.as_mut().unwrap().expires = Instant::now();
        assert_eq!(code(hub.pair(pin, "x", Role::Vr)), ErrorCode::PinExpired);
    }

    #[test]
    fn a_device_that_paired_through_the_link_gets_the_promised_token() {
        let (_dir, hub, _) = hub();
        let peer = |name: &str| Peer {
            id: vrcu_link::iroh::SecretKey::generate().public(),
            name: name.into(),
            dial: false,
            last_addrs: vec![],
        };
        let quest = peer("Quest");
        let token = hub.new_token().unwrap();
        assert!(hub.authenticate(&token, &[]).is_err(), "nobody has paired");
        let first = hub.authenticate(&token, std::slice::from_ref(&quest)).unwrap();

        // Another device pairs but does not connect before a third one does.
        let (laptop, phone) = (peer("Laptop"), peer("Phone"));
        let laptop_token = hub.new_token().unwrap();
        hub.claim_paired(&[quest.clone(), laptop.clone()]);
        let phone_token = hub.new_token().unwrap();
        let all = [quest.clone(), laptop.clone(), phone.clone()];
        assert_eq!(hub.authenticate(&phone_token, &all).unwrap().name, "Phone");
        assert_eq!(hub.authenticate(&laptop_token, &all).unwrap().name, "Laptop");

        // Pairing the first one again replaces it, and its old token.
        let again = hub.new_token().unwrap();
        let device = hub.authenticate(&again, &[laptop, phone, quest]).unwrap();
        assert_eq!((device.name.as_str(), &device.peer), ("Quest", &first.peer));
        assert!(hub.authenticate(&token, &all).is_err());
        assert_eq!(hub.with_store(|s| s.devices().len()), 3);
    }

    #[test]
    fn a_client_computer_takes_over_and_hands_back() {
        let (_dir, hub, input) = hub();
        let (_, vr) = join(&hub, Role::Vr);
        hub.input(vr, &KEY_W);
        input.try_recv().unwrap();

        let (_, client) = join(&hub, Role::Client);
        assert_eq!(input.try_recv().unwrap(), RELEASE_W, "the headset's held key must be let go");
        hub.input(vr, &KEY_W);
        assert!(input.try_recv().is_err(), "the headset is no longer in control");
        hub.input(client, &KEY_W);
        input.try_recv().unwrap();

        hub.disconnect(client);
        assert_eq!(input.try_recv().unwrap(), RELEASE_W, "a lost connection must not leave keys held");
        hub.input(vr, &KEY_W);
        assert!(input.try_recv().is_ok());
    }

    #[test]
    fn a_removed_device_cannot_connect() {
        let (_dir, hub, _) = hub();
        let (device, id) = join(&hub, Role::Vr);
        hub.disconnect(id);
        hub.remove_device(&device.id).unwrap();
        assert!(hub.connect(device, Role::Vr).is_none());
    }

    #[test]
    fn unknown_scancodes_and_monitors_are_ignored() {
        let (_dir, hub, input) = hub();
        let (_, vr) = join(&hub, Role::Vr);
        hub.input(vr, &ToHost::Key { scancode: 0xFFFF, down: true });
        hub.input(vr, &ToHost::Key { scancode: 0, down: true });
        hub.input(vr, &ToHost::MouseMoveAbs { monitor: "none".into(), x: 0.0, y: 0.0 });
        assert!(input.try_recv().is_err());
    }
}
