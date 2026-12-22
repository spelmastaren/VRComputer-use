//! Monitors, cursor and input through the Windows API.

use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::Duration;

use anyhow::{ensure, Result};
use vrcu_protocol::MouseButton;
use windows_sys::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::user::NotLoggedIn;
use super::{Cursor, Display, Input, Platform, PAUSE};
use crate::geometry::{to_absolute, Accumulator, Rect};
use crate::steamvr::{Outcome, SCRIPT};
use crate::store::sha256_hex;

/// The script itself gives up after two minutes, and the headset after 130 s.
const STEAMVR_TIME: Duration = Duration::from_secs(126);
const GENERIC_ALL: u32 = 0x1000_0000;
const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

pub struct Windows;

impl Windows {
    /// Call before anything else asks about monitors.
    pub fn new() -> Self {
        // Without this Windows reports scaled sizes instead of real pixels.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        Self
    }
}

impl Default for Windows {
    fn default() -> Self {
        Self::new()
    }
}

/// Makes every process that this one starts stop when this one does, unless it
/// is started to leave the group.
pub fn tie_children_to_this_process() -> Result<()> {
    unsafe {
        let job = CreateJobObjectW(null(), null());
        ensure!(!job.is_null(), "creating a job: {}", std::io::Error::last_os_error());
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        // The handle stays open on purpose: Windows closes it when we exit.
        ensure!(
            set != 0 && AssignProcessToJobObject(job, GetCurrentProcess()) != 0,
            "joining the job: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

/// The login screen and admin prompts are on a desktop of their own. Moves this
/// thread to the one in use, which only works when running as the service.
fn follow_desktop() -> bool {
    unsafe {
        let desktop = OpenInputDesktop(0, 0, GENERIC_ALL);
        if desktop.is_null() {
            return false;
        }
        let old = GetThreadDesktop(windows_sys::Win32::System::Threading::GetCurrentThreadId());
        let moved = SetThreadDesktop(desktop) != 0;
        CloseDesktop(if moved { old } else { desktop });
        moved
    }
}

fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(&wide[..wide.iter().position(|c| *c == 0).unwrap_or(wide.len())])
}

unsafe extern "system" fn add_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
    // SAFETY: `displays` passes a Vec that outlives the enumeration.
    unsafe { (*(list as *mut Vec<HMONITOR>)).push(monitor) };
    1
}

fn describe(monitor: HMONITOR) -> Option<Display> {
    unsafe {
        let mut info: MONITORINFOEXW = zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, (&raw mut info).cast()) == 0 {
            return None;
        }
        let device = |flags| {
            let mut device: DISPLAY_DEVICEW = zeroed();
            device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            (EnumDisplayDevicesW(info.szDevice.as_ptr(), 0, &mut device, flags) != 0).then_some(device)
        };
        let mut mode: DEVMODEW = zeroed();
        mode.dmSize = size_of::<DEVMODEW>() as u16;
        let has_mode = EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) != 0;
        let (mut dpi, mut dpi_y) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);

        let name = text(&info.szDevice);
        // The interface name includes the monitor's model and connector.
        let path = device(EDD_GET_DEVICE_INTERFACE_NAME).map(|d| text(&d.DeviceID)).filter(|p| !p.is_empty());
        let r = info.monitorInfo.rcMonitor;
        Some(Display {
            id: sha256_hex(path.as_ref().unwrap_or(&name).to_lowercase().as_bytes())[..16].into(),
            name: device(0).map(|d| text(&d.DeviceString)).filter(|n| !n.is_empty()).unwrap_or_else(|| name.clone()),
            device: name,
            x: r.left,
            y: r.top,
            width: (r.right - r.left) as u32,
            height: (r.bottom - r.top) as u32,
            // 0 and 1 mean the default rate of the hardware.
            refresh_hz: if has_mode && mode.dmDisplayFrequency > 1 { f64::from(mode.dmDisplayFrequency) } else { 60.0 },
            scale: f64::from(dpi) / 96.0,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        })
    }
}

fn desktop_rect() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN) as u32,
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN) as u32,
        }
    }
}

fn read_cursor() -> Option<Cursor> {
    unsafe {
        let mut info: CURSORINFO = zeroed();
        info.cbSize = size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut info) == 0 {
            return None;
        }
        let mut clip: RECT = zeroed();
        let desktop = desktop_rect();
        let confined = GetClipCursor(&mut clip) != 0
            && (((clip.right - clip.left) as u32) < desktop.width
                || ((clip.bottom - clip.top) as u32) < desktop.height);
        let POINT { x, y } = info.ptScreenPos;
        // Exactly 0 means that a program hid it. Windows itself hides it for
        // touch, which has another value and is no reason to lock.
        Some(Cursor { x, y, locked: info.flags == 0 || confined })
    }
}

impl Platform for Windows {
    fn displays(&self) -> Vec<Display> {
        let mut monitors: Vec<HMONITOR> = Vec::new();
        unsafe { EnumDisplayMonitors(null_mut(), null(), Some(add_monitor), &raw mut monitors as LPARAM) };
        monitors.into_iter().filter_map(describe).collect()
    }

    fn cursor(&self) -> Option<Cursor> {
        read_cursor().or_else(|| follow_desktop().then(read_cursor).flatten())
    }

    fn injector(&self) -> Box<dyn FnMut(Input)> {
        let mut left: [Accumulator; 4] = Default::default();
        Box::new(move |input| {
            for input in to_windows(input, &mut left) {
                let send = || unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) == 1 };
                if !send() && !(follow_desktop() && send()) {
                    tracing::warn!("Windows refused input: {}", std::io::Error::last_os_error());
                }
            }
        })
    }

    fn start_steamvr(&self) -> Outcome {
        match run_steamvr_script() {
            Ok(output) => Outcome::parse(&output),
            Err(e) if e.is::<NotLoggedIn>() => Outcome::failed("not_logged_in", "Log in to Windows first"),
            Err(e) => Outcome::failed("script_failed", format!("{e:#}")),
        }
    }
}

/// Puts the script next to this program. When installed, that is a folder that
/// only administrators can change.
fn steamvr_script() -> Result<PathBuf> {
    let path = std::env::current_exe()?.with_file_name("steamvr.ps1");
    if !std::fs::read(&path).is_ok_and(|old| old == SCRIPT.as_bytes()) {
        std::fs::write(&path, SCRIPT)?;
    }
    Ok(path)
}

fn run_steamvr_script() -> Result<String> {
    let script = steamvr_script()?;
    let powershell = "powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File";
    super::user::run(&format!("{powershell} \"{}\"", script.display()), STEAMVR_TIME)
}

fn mouse(flags: u32, dx: i32, dy: i32, data: i32) -> INPUT {
    let mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }
}

fn to_windows(input: Input, [move_x, move_y, wheel_x, wheel_y]: &mut [Accumulator; 4]) -> Vec<INPUT> {
    match input {
        Input::Move { dx, dy } => match (move_x.take(dx), move_y.take(dy)) {
            (0, 0) => vec![],
            // Games that read the mouse directly see this as real movement.
            (dx, dy) => vec![mouse(MOUSEEVENTF_MOVE, dx, dy, 0)],
        },
        Input::MoveTo { x, y } => {
            let (x, y) = to_absolute(desktop_rect(), x, y);
            vec![mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, x, y, 0)]
        }
        Input::Button { button, down } => {
            let (press, release, data) = match button {
                MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                MouseButton::X1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
                MouseButton::X2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
            };
            vec![mouse(if down { press } else { release }, 0, 0, data)]
        }
        Input::Wheel { dx, dy } => {
            let turns = [(MOUSEEVENTF_WHEEL, wheel_y.take(dy)), (MOUSEEVENTF_HWHEEL, wheel_x.take(dx))];
            turns.into_iter().filter(|(_, turn)| *turn != 0).map(|(flag, turn)| mouse(flag, 0, 0, turn)).collect()
        }
        Input::Key { scancode, down } => {
            // SendInput has no way to give the prefix of Pause.
            let (key, mut flags) = if scancode == PAUSE { (VK_PAUSE, 0) } else { (0, KEYEVENTF_SCANCODE) };
            if scancode >> 8 == 0xE0 {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                flags |= KEYEVENTF_KEYUP;
            }
            let ki = KEYBDINPUT { wVk: key, wScan: scancode & 0xFF, dwFlags: flags, time: 0, dwExtraInfo: 0 };
            vec![INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }]
        }
    }
}
