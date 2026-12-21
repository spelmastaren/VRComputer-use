//! Reads the mouse, touchpad and keyboard of this computer.

use crate::engine::Input;
use tokio::sync::mpsc;

#[derive(Debug)]
pub enum Event {
    Input(Input),
    /// The devices were taken from, or given back to, this computer.
    Grabbed(bool),
    /// Something the user must fix. The devices are not taken.
    Problem(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Grab,
    Ungrab,
}

/// A running capture. Dropping it gives the devices back.
pub struct Capture {
    pub events: mpsc::UnboundedReceiver<Event>,
    pub commands: std::sync::mpsc::Sender<Command>,
}

#[cfg(target_os = "linux")]
pub use linux::start;

#[cfg(not(target_os = "linux"))]
pub fn start() -> anyhow::Result<Capture> {
    anyhow::bail!("klienten kan bara läsa mus och tangentbord på Linux än så länge")
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use anyhow::{anyhow, Result};
    use input::event::device::DeviceEvent;
    use input::event::keyboard::{KeyState, KeyboardEventTrait};
    use input::event::pointer::{Axis, ButtonState, PointerEvent, PointerScrollEvent};
    use input::event::{Event as LibinputEvent, EventTrait};
    use input::{Device, DeviceCapability, Libinput, LibinputInterface};
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};
    use std::fs::OpenOptions;
    use std::os::fd::{AsRawFd, OwnedFd, RawFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;
    use std::rc::Rc;
    use std::sync::mpsc::{Receiver, TryRecvError};

    const KEY_A: u32 = 30;
    const KEY_KP1: u32 = 79;
    /// Finger scrolling is measured in pixels, about 15 for one notch of a wheel.
    const WHEEL_PER_PIXEL: f64 = 120.0 / 15.0;
    // From linux/input.h: _IOW('E', 0x90, int) and _IOR('E', 0x18, char[96]).
    const EVIOCGRAB: libc::c_ulong = 0x4004_4590;
    const EVIOCGKEY: libc::c_ulong = 0x8060_4518;

    pub fn start() -> Result<Capture> {
        let (event_tx, events) = mpsc::unbounded_channel();
        let (commands, command_rx) = std::sync::mpsc::channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        // libinput must stay on one thread, and a thread of its own keeps the delay low.
        std::thread::Builder::new()
            .name("input".into())
            .spawn(move || match Devices::open() {
                Ok(devices) => {
                    let _ = ready_tx.send(Ok(()));
                    devices.run(event_tx, command_rx);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })?;
        ready_rx.recv()??;
        Ok(Capture { events, commands })
    }

    /// Open device files by system name, such as `event5`.
    #[derive(Default)]
    struct Files {
        open: HashMap<String, RawFd>,
        denied: bool,
    }

    struct Opener(Rc<RefCell<Files>>);

    impl LibinputInterface for Opener {
        fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<OwnedFd, i32> {
            let mode = flags & libc::O_ACCMODE;
            let file = OpenOptions::new()
                .read(mode != libc::O_WRONLY)
                .write(mode != libc::O_RDONLY)
                .custom_flags(flags)
                .open(path)
                .map_err(|e| {
                    let code = e.raw_os_error().unwrap_or(libc::EIO);
                    self.0.borrow_mut().denied |= code == libc::EACCES;
                    -code
                })?;
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                self.0
                    .borrow_mut()
                    .open
                    .insert(name.to_string(), file.as_raw_fd());
            }
            Ok(file.into())
        }

        fn close_restricted(&mut self, fd: OwnedFd) {
            self.0
                .borrow_mut()
                .open
                .retain(|_, open| *open != fd.as_raw_fd());
        }
    }

    struct Devices {
        libinput: Libinput,
        files: Rc<RefCell<Files>>,
        /// Mice, touchpads and keyboards. Power buttons and lids stay with this computer.
        used: HashSet<String>,
        /// A device was plugged in and has not been taken yet.
        plugged_in: bool,
    }

    impl Devices {
        fn open() -> Result<Self> {
            let files = Rc::new(RefCell::new(Files::default()));
            let mut libinput = Libinput::new_with_udev(Opener(files.clone()));
            libinput
                .udev_assign_seat("seat0")
                .map_err(|()| anyhow!("kan inte läsa listan över mus och tangentbord"))?;
            let mut devices = Self {
                libinput,
                files,
                used: HashSet::new(),
                plugged_in: false,
            };
            devices.read(&mut |_| {});
            if devices.used.is_empty() && devices.files.borrow().denied {
                return Err(anyhow!(
                    "får inte läsa mus och tangentbord. Kör: sudo usermod -aG input $USER \
                     och logga sedan ut och in"
                ));
            }
            Ok(devices)
        }

        fn run(mut self, events: mpsc::UnboundedSender<Event>, commands: Receiver<Command>) {
            let (mut wanted, mut grabbed) = (false, false);
            loop {
                loop {
                    match commands.try_recv() {
                        Ok(command) => wanted = command == Command::Grab,
                        Err(TryRecvError::Empty) => break,
                        // The client is gone. Closing the files also gives the devices back.
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                if wanted && !grabbed && !self.anything_held() {
                    match self.grab_all() {
                        Ok(()) => {
                            grabbed = true;
                            let _ = events.send(Event::Grabbed(true));
                        }
                        Err(e) => {
                            // Some may have been taken. Never keep half of the devices.
                            self.ungrab_all();
                            wanted = false;
                            let _ = events.send(Event::Problem(format!(
                                "kan inte ta över mus och tangentbord: {e}"
                            )));
                        }
                    }
                } else if !wanted && grabbed {
                    self.ungrab_all();
                    grabbed = false;
                    let _ = events.send(Event::Grabbed(false));
                }

                // Input wakes this at once. The limit only decides how fast commands are seen.
                let mut poll = libc::pollfd {
                    fd: self.libinput.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                unsafe { libc::poll(&mut poll, 1, 10) };
                self.plugged_in = false;
                self.read(&mut |input| {
                    let _ = events.send(Event::Input(input));
                });
                if grabbed && self.plugged_in {
                    // Taking an already taken device fails harmlessly.
                    let _ = self.grab_all();
                }
            }
        }

        fn read(&mut self, sink: &mut dyn FnMut(Input)) {
            if self.libinput.dispatch().is_err() {
                return;
            }
            while let Some(event) = self.libinput.next() {
                match &event {
                    LibinputEvent::Device(DeviceEvent::Added(_)) => self.added(event.device()),
                    LibinputEvent::Device(DeviceEvent::Removed(_)) => {
                        self.used.remove(event.device().sysname());
                    }
                    _ if self.used.contains(event.device().sysname()) => translate(&event, sink),
                    _ => {}
                }
            }
        }

        fn added(&mut self, mut device: Device) {
            let keyboard = device.has_capability(DeviceCapability::Keyboard)
                && [KEY_A, KEY_KP1]
                    .iter()
                    .any(|k| device.keyboard_has_key(*k) == Ok(true));
            if keyboard || device.has_capability(DeviceCapability::Pointer) {
                if is_touchpad(&device) {
                    let _ = device.config_tap_set_enabled(true);
                }
                self.used.insert(device.sysname().to_string());
                self.plugged_in = true;
            }
        }

        fn used_files(&self) -> Vec<RawFd> {
            let files = self.files.borrow();
            self.used
                .iter()
                .filter_map(|name| files.open.get(name).copied())
                .collect()
        }

        /// Taking a keyboard while a key is down would leave that key stuck on this computer.
        fn anything_held(&self) -> bool {
            self.used_files().into_iter().any(|fd| {
                let mut keys = [0u8; 96];
                // SAFETY: EVIOCGKEY with this size writes at most 96 bytes.
                let result = unsafe { libc::ioctl(fd, EVIOCGKEY as _, keys.as_mut_ptr()) };
                result >= 0 && keys.iter().any(|byte| *byte != 0)
            })
        }

        fn grab_all(&self) -> std::io::Result<()> {
            let mut result = Ok(());
            for fd in self.used_files() {
                // SAFETY: EVIOCGRAB takes a plain number.
                if unsafe { libc::ioctl(fd, EVIOCGRAB as _, 1) } < 0 {
                    result = Err(std::io::Error::last_os_error());
                }
            }
            result
        }

        fn ungrab_all(&self) {
            for fd in self.used_files() {
                // SAFETY: as above.
                unsafe { libc::ioctl(fd, EVIOCGRAB as _, 0) };
            }
        }
    }

    fn is_touchpad(device: &Device) -> bool {
        device.config_tap_finger_count() > 0
    }

    fn translate(event: &LibinputEvent, sink: &mut dyn FnMut(Input)) {
        match event {
            LibinputEvent::Keyboard(key) => sink(Input::Key {
                code: key.key(),
                down: key.key_state() == KeyState::Pressed,
            }),
            LibinputEvent::Pointer(pointer) => match pointer {
                // A touchpad is unusable without acceleration. A mouse in a game must not have it.
                PointerEvent::Motion(m) if is_touchpad(&event.device()) => sink(Input::Motion {
                    dx: m.dx(),
                    dy: m.dy(),
                }),
                PointerEvent::Motion(m) => sink(Input::Motion {
                    dx: m.dx_unaccelerated(),
                    dy: m.dy_unaccelerated(),
                }),
                PointerEvent::Button(b) => sink(Input::Button {
                    code: b.button(),
                    down: b.button_state() == ButtonState::Pressed,
                }),
                PointerEvent::ScrollWheel(s) => scroll(s, |axis| s.scroll_value_v120(axis), sink),
                PointerEvent::ScrollFinger(s) => {
                    scroll(s, |axis| s.scroll_value(axis) * WHEEL_PER_PIXEL, sink)
                }
                PointerEvent::ScrollContinuous(s) => {
                    scroll(s, |axis| s.scroll_value(axis) * WHEEL_PER_PIXEL, sink)
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn scroll<E: PointerScrollEvent>(
        event: &E,
        value: impl Fn(Axis) -> f64,
        sink: &mut dyn FnMut(Input),
    ) {
        let read = |axis| {
            if event.has_axis(axis) {
                value(axis)
            } else {
                0.0
            }
        };
        // libinput counts down as positive, Windows counts up as positive.
        sink(Input::Wheel {
            dx: read(Axis::Horizontal),
            dy: -read(Axis::Vertical),
        });
    }
}
