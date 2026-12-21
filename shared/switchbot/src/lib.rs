//! Power control for the VRComputer-use host.
//!
//! A Bot press toggles the power button, so pressing while the PC is running can shut it
//! down. Everything here is built around that: look first, press at most once, then wait.

pub mod host;
pub mod power;
pub mod route;
pub mod secrets;
pub mod switchbot;
