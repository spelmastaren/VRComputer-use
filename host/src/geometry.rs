//! Conversions between desktop pixels and positions within one monitor.

use vrcu_protocol::{Monitor, Pointer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    fn contains(&self, x: i32, y: i32) -> bool {
        let (dx, dy) = (i64::from(x) - i64::from(self.x), i64::from(y) - i64::from(self.y));
        (0..i64::from(self.width)).contains(&dx) && (0..i64::from(self.height)).contains(&dy)
    }
}

pub fn rect(monitor: &Monitor) -> Rect {
    Rect { x: monitor.x, y: monitor.y, width: monitor.width, height: monitor.height }
}

/// The desktop pixel at `x`, `y` (0 to 1) on a monitor.
pub fn to_desktop(monitor: Rect, x: f64, y: f64) -> (i32, i32) {
    let along = |start: i32, size: u32, at: f64| {
        start + (at.clamp(0.0, 1.0) * f64::from(size.saturating_sub(1))).round() as i32
    };
    (along(monitor.x, monitor.width, x), along(monitor.y, monitor.height, y))
}

/// Describes a desktop pixel relative to the monitor it is on. A pixel outside
/// every monitor keeps the last known monitor, so the pointer does not jump.
pub fn to_pointer(monitors: &[Monitor], x: i32, y: i32, locked: bool, last: &Pointer) -> Pointer {
    match monitors.iter().find(|m| rect(m).contains(x, y)) {
        Some(m) => {
            let within =
                |at: i32, start: i32, size: u32| f64::from(at - start) / f64::from(size.saturating_sub(1).max(1));
            Pointer { locked, monitor: m.id.clone(), x: within(x, m.x, m.width), y: within(y, m.y, m.height) }
        }
        None => Pointer { locked, ..last.clone() },
    }
}

/// `SendInput` wants absolute positions as 0..=65535 across the whole desktop.
pub fn to_absolute(desktop: Rect, x: i32, y: i32) -> (i32, i32) {
    let scale = |at: i32, start: i32, size: u32| {
        let last = i64::from(size.saturating_sub(1).max(1));
        let offset = (i64::from(at) - i64::from(start)).clamp(0, last);
        ((offset * 65535 + last / 2) / last) as i32
    };
    (scale(x, desktop.x, desktop.width), scale(y, desktop.y, desktop.height))
}

/// Whole steps for an API that takes integers, keeping what is left over so
/// that slow movement is not lost.
#[derive(Default)]
pub struct Accumulator(f64);

impl Accumulator {
    pub fn take(&mut self, delta: f64) -> i32 {
        self.0 += delta.clamp(-32767.0, 32767.0);
        let whole = self.0.trunc();
        self.0 -= whole;
        whole as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: &str, x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            id: id.into(),
            name: id.into(),
            x,
            y,
            width,
            height,
            refresh_hz: 60.0,
            scale: 1.0,
            primary: x == 0,
            sunshine_port: 1,
        }
    }

    #[test]
    fn position_survives_a_round_trip_on_a_monitor_left_of_the_primary() {
        let monitors = [monitor("main", 0, 0, 2560, 1440), monitor("left", -1920, 200, 1920, 1080)];
        for (x, y) in [(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)] {
            let (px, py) = to_desktop(rect(&monitors[1]), x, y);
            let p = to_pointer(&monitors, px, py, false, &Pointer::default());
            assert_eq!(p.monitor, "left");
            assert!((p.x - x).abs() < 0.001 && (p.y - y).abs() < 0.001, "{p:?}");
        }
        assert_eq!(to_desktop(rect(&monitors[1]), 1.0, 0.0), (-1, 200));
        assert_eq!(to_desktop(rect(&monitors[1]), 9.0, -9.0), (-1, 200));
    }

    #[test]
    fn pointer_between_monitors_keeps_its_last_monitor() {
        let last = Pointer { locked: false, monitor: "main".into(), x: 0.1, y: 0.2 };
        let p = to_pointer(&[monitor("main", 0, 0, 100, 100)], 500, 500, true, &last);
        assert_eq!(p, Pointer { locked: true, ..last });
    }

    #[test]
    fn absolute_covers_the_whole_desktop() {
        let desktop = Rect { x: -1920, y: 0, width: 4480, height: 1440 };
        assert_eq!(to_absolute(desktop, -1920, 0), (0, 0));
        assert_eq!(to_absolute(desktop, 2559, 1439), (65535, 65535));
        // Windows maps back with the same scale; no pixel may shift.
        for x in -1920..2560 {
            let (ax, _) = to_absolute(desktop, x, 0);
            let back = (f64::from(ax) * 4479.0 / 65535.0).round() as i32 - 1920;
            assert_eq!(back, x);
        }
    }

    #[test]
    fn slow_movement_adds_up() {
        let mut a = Accumulator::default();
        assert_eq!((0..8).map(|_| a.take(0.25)).sum::<i32>(), 2);
        assert_eq!((0..8).map(|_| a.take(-0.25)).sum::<i32>(), -2);
    }
}
