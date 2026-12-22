//! What the host needs from the operating system.

use vrcu_protocol::MouseButton;

use crate::steamvr::Outcome;

pub mod mock;
#[cfg(windows)]
mod user;
#[cfg(windows)]
pub mod windows;

/// A monitor as the operating system reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// Stays the same between restarts.
    pub id: String,
    /// The name Sunshine lists it under, such as `\\.\DISPLAY1`.
    pub device: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: f64,
    pub scale: f64,
    pub primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub x: i32,
    pub y: i32,
    /// A program has hidden the cursor or confined it to part of the desktop.
    pub locked: bool,
}

/// The scancode of the Pause key, which has a prefix of its own.
pub const PAUSE: u16 = 0xE11D;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Move {
        dx: f64,
        dy: f64,
    },
    /// Desktop pixels.
    MoveTo {
        x: i32,
        y: i32,
    },
    Button {
        button: MouseButton,
        down: bool,
    },
    Wheel {
        dx: f64,
        dy: f64,
    },
    Key {
        scancode: u16,
        down: bool,
    },
}

/// Each method may block, and is called from a thread of its own.
pub trait Platform: Send + Sync {
    fn displays(&self) -> Vec<Display>;
    /// None while the cursor can't be read.
    fn cursor(&self) -> Option<Cursor>;
    /// Returns the function that performs input. It stays on one thread.
    fn injector(&self) -> Box<dyn FnMut(Input)>;
    /// Takes up to a few minutes.
    fn start_steamvr(&self) -> Outcome;
}
