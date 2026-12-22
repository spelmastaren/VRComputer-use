//! Two pretend monitors, for building clients without a Windows computer.

use std::sync::{Arc, Mutex};

use super::{Cursor, Display, Input, Platform};
use crate::steamvr::Outcome;

#[derive(Clone)]
pub struct Mock {
    cursor: Arc<Mutex<Cursor>>,
    pub received: Arc<Mutex<Vec<Input>>>,
    pub steamvr_starts: Arc<Mutex<u32>>,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            cursor: Arc::new(Mutex::new(Cursor { x: 1280, y: 720, locked: false })),
            received: Arc::default(),
            steamvr_starts: Arc::default(),
        }
    }
}

impl Mock {
    pub fn set_locked(&self, locked: bool) {
        self.cursor.lock().unwrap().locked = locked;
    }
}

impl Platform for Mock {
    fn displays(&self) -> Vec<Display> {
        vec![
            Display {
                id: "mock-main".into(),
                device: r"\\.\DISPLAY1".into(),
                name: "Mock 1440p".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                refresh_hz: 144.0,
                scale: 1.0,
                primary: true,
            },
            Display {
                id: "mock-left".into(),
                device: r"\\.\DISPLAY2".into(),
                name: "Mock 1080p".into(),
                x: -1920,
                y: 200,
                width: 1920,
                height: 1080,
                refresh_hz: 60.0,
                scale: 1.0,
                primary: false,
            },
        ]
    }

    fn cursor(&self) -> Option<Cursor> {
        Some(*self.cursor.lock().unwrap())
    }

    fn injector(&self) -> Box<dyn FnMut(Input)> {
        let mock = self.clone();
        Box::new(move |input| {
            tracing::debug!(?input, "input");
            let mut cursor = mock.cursor.lock().unwrap();
            match input {
                Input::Move { dx, dy } if !cursor.locked => {
                    cursor.x = (cursor.x + dx as i32).clamp(-1920, 2559);
                    cursor.y = (cursor.y + dy as i32).clamp(0, 1439);
                }
                Input::MoveTo { x, y } => (cursor.x, cursor.y) = (x, y),
                _ => {}
            }
            mock.received.lock().unwrap().push(input);
        })
    }

    fn start_steamvr(&self) -> Outcome {
        *self.steamvr_starts.lock().unwrap() += 1;
        std::thread::sleep(std::time::Duration::from_millis(200));
        Outcome { state: vrcu_protocol::SteamvrState::Ready, problem: None, message: None }
    }
}
