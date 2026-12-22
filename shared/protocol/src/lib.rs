//! Messages on the control channel. The specification is `docs/protocol.md`.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 0;
pub const CONTROL_PORT: u16 = 47800;
/// One notch of a mouse wheel.
pub const WHEEL_DELTA: f64 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Vr,
    Client,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// Sent by a headset or a client computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToHost {
    Pair {
        pin: String,
        name: String,
        role: Role,
    },
    Hello {
        token: String,
        role: Role,
        version: u32,
    },
    /// Asks the host to approve a Moonlight pairing with one Sunshine instance.
    SunshinePair {
        sunshine_port: u16,
        pin: String,
        name: String,
    },
    MouseMoveRel {
        dx: f64,
        dy: f64,
    },
    /// `x` and `y` go from 0 to 1 across the monitor.
    MouseMoveAbs {
        monitor: String,
        x: f64,
        y: f64,
    },
    MouseButton {
        button: MouseButton,
        down: bool,
    },
    /// In units of [`WHEEL_DELTA`]. Positive is up and right.
    Wheel {
        dx: f64,
        dy: f64,
    },
    /// Windows set 1 scancode. Extended keys are `0xE0xx`.
    Key {
        scancode: u16,
        down: bool,
    },
    ReleaseAll,
    /// Asks the host to start SteamVR for this headset.
    SteamvrStart,
    Ping {
        t: f64,
    },
}

/// Sent by the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromHost {
    Paired {
        token: String,
        cert_sha256: String,
    },
    Layout {
        monitors: Vec<Monitor>,
    },
    Pointer(Pointer),
    InputOwner {
        role: Role,
    },
    SunshinePaired {
        sunshine_port: u16,
        ok: bool,
        message: String,
    },
    /// The answer to [`ToHost::SteamvrStart`].
    Steamvr {
        state: SteamvrState,
        /// Only when it failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    Pong {
        t: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    /// Stays the same between restarts for the same physical connection.
    pub id: String,
    pub name: String,
    /// Windows virtual-desktop pixels, which can be negative.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: f64,
    pub scale: f64,
    pub primary: bool,
    pub sunshine_port: u16,
}

/// `x` and `y` go from 0 to 1 across `monitor`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pointer {
    pub locked: bool,
    pub monitor: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SteamvrState {
    Starting,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    AuthFailed,
    BadPin,
    PinExpired,
    TooManyAttempts,
    BadMessage,
    Version,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn messages_match_the_specification() {
        let to_host = [
            (
                json!({"type":"pair","pin":"123456","name":"Quest","role":"vr"}),
                ToHost::Pair { pin: "123456".into(), name: "Quest".into(), role: Role::Vr },
            ),
            (
                json!({"type":"mouse_button","button":"x1","down":true}),
                ToHost::MouseButton { button: MouseButton::X1, down: true },
            ),
            (json!({"type":"key","scancode":0xE04B,"down":false}), ToHost::Key { scancode: 0xE04B, down: false }),
            (json!({"type":"release_all"}), ToHost::ReleaseAll),
        ];
        for (wire, message) in to_host {
            assert_eq!(from_value::<ToHost>(wire.clone()).unwrap(), message);
            assert_eq!(to_value(&message).unwrap(), wire);
        }
        assert_eq!(
            to_value(FromHost::Pointer(Pointer { locked: true, monitor: "a".into(), x: 0.5, y: 0.25 })).unwrap(),
            json!({"type":"pointer","locked":true,"monitor":"a","x":0.5,"y":0.25})
        );
        assert_eq!(
            to_value(FromHost::Error { code: ErrorCode::TooManyAttempts, message: "m".into() }).unwrap(),
            json!({"type":"error","code":"too_many_attempts","message":"m"})
        );
    }

    #[test]
    fn whole_numbers_are_accepted_as_movement() {
        assert_eq!(
            from_value::<ToHost>(json!({"type":"mouse_move_rel","dx":3,"dy":-4})).unwrap(),
            ToHost::MouseMoveRel { dx: 3.0, dy: -4.0 }
        );
    }
}
