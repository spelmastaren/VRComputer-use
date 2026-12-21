//! Turns local input into messages for the host, and finds the client's own shortcuts.
//!
//! Mouse movement is always sent as relative. That is what a locked mouse in a first-person
//! game needs, so nothing has to change when a game locks the mouse.

use crate::keymap::scancode;
use crate::protocol::{Button, ToHost};
use std::collections::HashSet;

/// Input from this computer, with Linux key and button codes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Key {
        code: u32,
        down: bool,
    },
    Button {
        code: u32,
        down: bool,
    },
    Motion {
        dx: f64,
        dy: f64,
    },
    /// In units of 1/120 notch. Positive is up and right.
    Wheel {
        dx: f64,
        dy: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Send(ToHost),
    /// Take the mouse and keyboard from this computer.
    Grab,
    /// Give the mouse and keyboard back to this computer.
    Ungrab,
    NextMonitor,
    PreviousMonitor,
    Quit,
}

const CTRL: [u32; 2] = [29, 97];
const SHIFT: [u32; 2] = [42, 54];
const ALT: [u32; 2] = [56, 100];
const KEY_Q: u32 = 16;
const KEY_Z: u32 = 44;
const KEY_LEFT: u32 = 105;
const KEY_RIGHT: u32 = 106;

#[derive(Default)]
pub struct Engine {
    grabbed: bool,
    held: HashSet<u32>,
    /// Shortcut keys whose release must not reach the host either.
    swallowed: HashSet<u32>,
    motion: (f64, f64),
    wheel: (f64, f64),
}

impl Engine {
    pub fn grabbed(&self) -> bool {
        self.grabbed
    }

    /// Call when the devices have really been taken or given back.
    pub fn set_grabbed(&mut self, grabbed: bool) {
        self.grabbed = grabbed;
        self.motion = (0.0, 0.0);
        self.wheel = (0.0, 0.0);
    }

    pub fn handle(&mut self, input: Input) -> Vec<Action> {
        if let Input::Key { code, down } = input {
            if down {
                self.held.insert(code);
                if let Some(actions) = self.shortcut(code) {
                    self.swallowed.insert(code);
                    return actions;
                }
            } else {
                self.held.remove(&code);
                if self.swallowed.remove(&code) {
                    return vec![];
                }
            }
        }
        if !self.grabbed {
            return vec![];
        }
        let message = match input {
            Input::Key { code, down } => {
                scancode(code).map(|scancode| ToHost::Key { scancode, down })
            }
            Input::Button { code, down } => {
                button(code).map(|button| ToHost::MouseButton { button, down })
            }
            Input::Motion { dx, dy } => {
                whole(&mut self.motion, dx, dy).map(|(dx, dy)| ToHost::MouseMoveRel { dx, dy })
            }
            Input::Wheel { dx, dy } => {
                whole(&mut self.wheel, dx, dy).map(|(dx, dy)| ToHost::Wheel { dx, dy })
            }
        };
        message.map(Action::Send).into_iter().collect()
    }

    fn shortcut(&mut self, code: u32) -> Option<Vec<Action>> {
        let any = |keys: [u32; 2]| keys.iter().any(|k| self.held.contains(k));
        if !(any(CTRL) && any(SHIFT) && any(ALT)) {
            return None;
        }
        match code {
            KEY_Z if self.grabbed => {
                self.set_grabbed(false);
                Some(vec![Action::Send(ToHost::ReleaseAll), Action::Ungrab])
            }
            KEY_Z => Some(vec![Action::Grab]),
            KEY_Q => {
                let was_grabbed = self.grabbed;
                self.set_grabbed(false);
                let mut actions = vec![];
                if was_grabbed {
                    actions.extend([Action::Send(ToHost::ReleaseAll), Action::Ungrab]);
                }
                actions.push(Action::Quit);
                Some(actions)
            }
            KEY_RIGHT if self.grabbed => Some(vec![Action::NextMonitor]),
            KEY_LEFT if self.grabbed => Some(vec![Action::PreviousMonitor]),
            _ => None,
        }
    }
}

/// Adds to `rest` and takes out the whole steps, so slow movements are not lost.
fn whole(rest: &mut (f64, f64), dx: f64, dy: f64) -> Option<(i32, i32)> {
    rest.0 += dx;
    rest.1 += dy;
    let (x, y) = (rest.0.trunc(), rest.1.trunc());
    rest.0 -= x;
    rest.1 -= y;
    (x != 0.0 || y != 0.0).then_some((x as i32, y as i32))
}

fn button(code: u32) -> Option<Button> {
    Some(match code {
        0x110 => Button::Left,
        0x111 => Button::Right,
        0x112 => Button::Middle,
        0x113 | 0x116 => Button::X1, // side, back
        0x114 | 0x115 => Button::X2, // extra, forward
        _ => return None,
    })
}

/// Joins movements that are waiting to be sent, so a slow network gives fewer messages and
/// not a growing delay. The order relative to clicks and keys is kept.
pub fn coalesce(messages: Vec<ToHost>) -> Vec<ToHost> {
    let mut joined: Vec<ToHost> = Vec::with_capacity(messages.len());
    for message in messages {
        match (joined.last_mut(), &message) {
            (Some(ToHost::MouseMoveRel { dx, dy }), ToHost::MouseMoveRel { dx: x, dy: y })
            | (Some(ToHost::Wheel { dx, dy }), ToHost::Wheel { dx: x, dy: y }) => {
                *dx = dx.saturating_add(*x);
                *dy = dy.saturating_add(*y);
            }
            _ => joined.push(message),
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u32, down: bool) -> Input {
        Input::Key { code, down }
    }

    fn grabbed() -> Engine {
        let mut e = Engine::default();
        e.set_grabbed(true);
        e
    }

    fn hold_modifiers(e: &mut Engine) {
        for code in [CTRL[0], ALT[0], SHIFT[0]] {
            e.handle(key(code, true));
        }
    }

    #[test]
    fn nothing_is_sent_unless_grabbed() {
        let mut e = Engine::default();
        for input in [
            key(30, true),
            Input::Button {
                code: 0x110,
                down: true,
            },
            Input::Motion { dx: 5.0, dy: 5.0 },
            Input::Wheel { dx: 0.0, dy: 120.0 },
        ] {
            assert_eq!(e.handle(input), vec![]);
        }
    }

    #[test]
    fn sends_keys_and_buttons() {
        let mut e = grabbed();
        assert_eq!(
            e.handle(key(100, true)),
            vec![Action::Send(ToHost::Key {
                scancode: 0xE038,
                down: true
            })]
        );
        assert_eq!(
            e.handle(Input::Button {
                code: 0x111,
                down: false
            }),
            vec![Action::Send(ToHost::MouseButton {
                button: Button::Right,
                down: false
            })]
        );
    }

    #[test]
    fn slow_movement_adds_up() {
        let mut e = grabbed();
        let mut total = 0;
        for _ in 0..10 {
            for action in e.handle(Input::Motion { dx: -0.25, dy: 0.0 }) {
                let Action::Send(ToHost::MouseMoveRel { dx, .. }) = action else {
                    panic!()
                };
                total += dx;
            }
        }
        assert_eq!(total, -2);
    }

    #[test]
    fn release_shortcut_frees_everything_and_is_not_sent() {
        let mut e = grabbed();
        hold_modifiers(&mut e);
        assert_eq!(
            e.handle(key(KEY_Z, true)),
            vec![Action::Send(ToHost::ReleaseAll), Action::Ungrab]
        );
        assert!(!e.grabbed());
        assert_eq!(e.handle(key(KEY_Z, false)), vec![]);
        assert_eq!(e.handle(key(KEY_Z, true)), vec![Action::Grab]);
    }

    #[test]
    fn quit_works_with_and_without_grab() {
        let mut e = grabbed();
        hold_modifiers(&mut e);
        assert_eq!(
            e.handle(key(KEY_Q, true)),
            vec![
                Action::Send(ToHost::ReleaseAll),
                Action::Ungrab,
                Action::Quit
            ]
        );
        assert_eq!(e.handle(key(KEY_Q, true)), vec![Action::Quit]);
    }

    #[test]
    fn monitor_shortcut_keeps_the_arrow_from_the_host() {
        let mut e = grabbed();
        hold_modifiers(&mut e);
        assert_eq!(e.handle(key(KEY_RIGHT, true)), vec![Action::NextMonitor]);
        assert_eq!(e.handle(key(KEY_RIGHT, false)), vec![]);
        e.handle(key(SHIFT[0], false));
        assert_eq!(e.handle(key(KEY_RIGHT, true)).len(), 1);
    }

    #[test]
    fn coalescing_keeps_the_order_around_clicks() {
        let m = |dx| ToHost::MouseMoveRel { dx, dy: 1 };
        let click = ToHost::MouseButton {
            button: Button::Left,
            down: true,
        };
        assert_eq!(
            coalesce(vec![m(1), m(2), click.clone(), m(3), m(4)]),
            vec![
                ToHost::MouseMoveRel { dx: 3, dy: 2 },
                click,
                ToHost::MouseMoveRel { dx: 7, dy: 2 }
            ]
        );
    }
}
