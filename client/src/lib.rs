//! The part of the Arch system that connects to the host. The start screens in `os/` run it.
//!
//! The client always sends its own mouse and keyboard over the control channel. In direct mode
//! Moonlight also shows the host's monitors, but only as a picture: it never handles input.

pub mod capture;
pub mod control;
pub mod engine;
pub mod keymap;
pub mod protocol;
pub mod session;
pub mod video;
