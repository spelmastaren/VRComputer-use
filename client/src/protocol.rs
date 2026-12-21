//! Messages on the control channel, as defined in docs/protocol.md.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Vr,
    Client,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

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
    MouseMoveRel {
        dx: i32,
        dy: i32,
    },
    MouseMoveAbs {
        monitor: String,
        x: f64,
        y: f64,
    },
    MouseButton {
        button: Button,
        down: bool,
    },
    Wheel {
        dx: i32,
        dy: i32,
    },
    Key {
        scancode: u32,
        down: bool,
    },
    ReleaseAll,
    Ping {
        t: u64,
    },
    SunshinePair {
        sunshine_port: u16,
        pin: String,
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: f64,
    #[serde(default)]
    pub primary: bool,
    pub sunshine_port: u16,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromHost {
    Paired {
        token: String,
        cert_sha256: String,
    },
    Layout {
        monitors: Vec<Monitor>,
    },
    Pointer {
        locked: bool,
    },
    InputOwner {
        role: Role,
    },
    Pong {
        t: u64,
    },
    SunshinePaired {
        sunshine_port: u16,
        ok: bool,
        #[serde(default)]
        message: String,
    },
    Error {
        code: String,
        #[serde(default)]
        message: String,
    },
    /// A message from a newer host. Ignored.
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_documented_json() {
        let json = |m: &ToHost| serde_json::to_string(m).unwrap();
        assert_eq!(
            json(&ToHost::MouseMoveRel { dx: -3, dy: 4 }),
            r#"{"type":"mouse_move_rel","dx":-3,"dy":4}"#
        );
        assert_eq!(
            json(&ToHost::MouseButton {
                button: Button::X1,
                down: true
            }),
            r#"{"type":"mouse_button","button":"x1","down":true}"#
        );
        assert_eq!(json(&ToHost::ReleaseAll), r#"{"type":"release_all"}"#);
    }

    #[test]
    fn reads_layout_and_ignores_the_unknown() {
        let layout = r#"{"type":"layout","monitors":[{"id":"1","name":"A","x":-1920,"y":0,"width":1920,
            "height":1080,"refresh_hz":143.9,"scale":1.0,"primary":true,"sunshine_port":47989}]}"#;
        let FromHost::Layout { monitors } = serde_json::from_str(layout).unwrap() else {
            panic!()
        };
        assert_eq!((monitors[0].x, monitors[0].sunshine_port), (-1920, 47989));
        let new: FromHost = serde_json::from_str(r#"{"type":"future","a":1}"#).unwrap();
        assert_eq!(new, FromHost::Unknown);
    }
}
