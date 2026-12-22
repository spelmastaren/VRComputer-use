//! The host app: streams every monitor through Sunshine and accepts mouse and
//! keyboard input over the control channel described in `docs/protocol.md`.

pub mod admin;
pub mod app;
pub mod geometry;
pub mod hub;
pub mod net;
pub mod platform;
pub mod server;
#[cfg(windows)]
pub mod service;
pub mod steamvr;
pub mod store;
pub mod sunshine;
