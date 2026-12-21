//! Shows the host's monitors with Moonlight, one full-screen window per monitor.

use crate::protocol::{Monitor, ToHost};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// The name Sunshine gives the whole desktop.
const APP: &str = "Desktop";
const PAIR_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_QUICK_FAILURES: u32 = 5;

#[derive(Debug, Clone)]
pub struct Options {
    pub moonlight: String,
    pub host: String,
    /// Name of this computer, shown on the host.
    pub name: String,
    pub monitors: Choice,
    pub bitrate_kbps: Option<u32>,
    /// Passed on to `moonlight stream` unchanged.
    pub extra: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// As many as this computer has displays, starting with the primary one.
    Auto,
    All,
    Only(Vec<String>),
}

#[derive(Debug)]
pub enum Event {
    /// Moonlight on this computer is now paired with this Sunshine instance.
    Paired(u16),
    Problem(String),
}

/// A display on this computer. The name is known only in Sway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub output: Option<String>,
}

/// Picks which monitors to show, from left to right as they stand on the host.
///
/// `step` moves the choice sideways when there are more monitors than displays.
pub fn choose(monitors: &[Monitor], choice: &Choice, displays: usize, step: i64) -> Vec<Monitor> {
    let mut row: Vec<Monitor> = monitors.to_vec();
    row.sort_by_key(|m| (m.x, m.y));
    let count = match choice {
        Choice::All => row.len(),
        Choice::Only(ids) => {
            row.retain(|m| ids.contains(&m.id));
            row.len().min(displays.max(1))
        }
        Choice::Auto => row.len().min(displays.max(1)),
    };
    if row.is_empty() {
        return row;
    }
    let primary = row.iter().position(|m| m.primary).unwrap_or(0);
    // Start as far left as possible with the primary monitor still visible.
    let first = primary.saturating_sub(count - 1) as i64;
    let first = (first + step).rem_euclid(row.len() as i64) as usize;
    let mut shown: Vec<Monitor> = (0..count)
        .map(|i| row[(first + i) % row.len()].clone())
        .collect();
    shown.sort_by_key(|m| (m.x, m.y));
    shown
}

pub fn stream_arguments(options: &Options, monitor: &Monitor) -> Vec<String> {
    let mut arguments: Vec<String> = vec![
        "stream".into(),
        address(&options.host, monitor.sunshine_port),
        APP.into(),
        "--resolution".into(),
        format!("{}x{}", monitor.width, monitor.height),
        "--fps".into(),
        format!("{}", monitor.refresh_hz.round().max(1.0) as u32),
        "--display-mode".into(),
        "fullscreen".into(),
        // Several windows are open at once, so most of them never have focus.
        "--no-mute-on-focus-loss".into(),
        // Frame pacing adds delay to get a smoother picture.
        "--no-frame-pacing".into(),
        "--keep-awake".into(),
    ];
    if let Some(bitrate) = options.bitrate_kbps {
        arguments.extend(["--bitrate".into(), bitrate.to_string()]);
    }
    arguments.extend(options.extra.iter().cloned());
    arguments
}

fn address(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

type Answers = Arc<Mutex<HashMap<u16, oneshot::Sender<Result<(), String>>>>>;

/// What every window needs.
#[derive(Clone)]
struct Shared {
    options: Options,
    to_host: mpsc::UnboundedSender<ToHost>,
    events: mpsc::UnboundedSender<Event>,
    answers: Answers,
    paired: Arc<Mutex<Vec<u16>>>,
    /// Moonlight keeps all hosts in one settings file, so pair one instance at a time.
    pairing: Arc<tokio::sync::Mutex<()>>,
}

struct Window {
    monitor: Monitor,
    display: Option<Display>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

pub struct Video {
    shared: Shared,
    layout: Vec<Monitor>,
    step: i64,
    windows: Vec<Window>,
    /// Windows that have been told to stop but may still be closing.
    closing: Vec<JoinHandle<()>>,
}

impl Video {
    pub fn new(
        options: Options,
        paired: Vec<u16>,
        to_host: mpsc::UnboundedSender<ToHost>,
        events: mpsc::UnboundedSender<Event>,
    ) -> Self {
        let shared = Shared {
            options,
            to_host,
            events,
            answers: Answers::default(),
            paired: Arc::new(Mutex::new(paired)),
            pairing: Arc::default(),
        };
        Self {
            shared,
            layout: vec![],
            step: 0,
            windows: vec![],
            closing: vec![],
        }
    }

    /// Shows a layout. Windows that already show the right thing are left alone.
    pub async fn show(&mut self, layout: Vec<Monitor>) {
        self.layout = layout;
        self.update().await;
    }

    /// Moves to the monitors beside the ones shown now. Returns the one to put the cursor on.
    pub async fn step(&mut self, by: i64) -> Option<String> {
        self.step += by;
        let before: Vec<String> = self.windows.iter().map(|w| w.monitor.id.clone()).collect();
        self.update().await;
        let new = self
            .windows
            .iter()
            .find(|w| !before.contains(&w.monitor.id))?;
        Some(new.monitor.id.clone())
    }

    /// The host's answer to a request to pair Moonlight.
    pub fn answer(&self, port: u16, result: Result<(), String>) {
        if let Some(waiting) = self.shared.answers.lock().unwrap().remove(&port) {
            let _ = waiting.send(result);
        }
    }

    pub async fn stop(&mut self) {
        for window in &self.windows {
            let _ = window.stop.send(true);
        }
        for task in self
            .closing
            .drain(..)
            .chain(self.windows.drain(..).map(|w| w.task))
        {
            let _ = task.await;
        }
    }

    async fn update(&mut self) {
        let displays = displays().await;
        let monitors = choose(
            &self.layout,
            &self.shared.options.monitors,
            displays.len(),
            self.step,
        );
        let wanted: Vec<(Monitor, Option<Display>)> = monitors
            .into_iter()
            .enumerate()
            .map(|(i, monitor)| (monitor, displays.get(i).cloned()))
            .collect();

        let (keep, old): (Vec<Window>, Vec<Window>) = self.windows.drain(..).partition(|w| {
            !w.task.is_finished()
                && wanted
                    .iter()
                    .any(|(m, d)| same_picture(m, &w.monitor) && *d == w.display)
        });
        self.windows = keep;
        // Closing takes a while, and input must not wait for it.
        self.closing.retain(|task| !task.is_finished());
        let mut old: HashMap<u16, JoinHandle<()>> = old
            .into_iter()
            .map(|window| {
                let _ = window.stop.send(true);
                (window.monitor.sunshine_port, window.task)
            })
            .collect();
        for (monitor, display) in wanted {
            if self.windows.iter().any(|w| w.monitor.id == monitor.id) {
                continue;
            }
            let (stop, stop_signal) = watch::channel(false);
            let task = tokio::spawn(run_window(
                self.shared.clone(),
                old.remove(&monitor.sunshine_port),
                monitor.clone(),
                display.clone(),
                stop_signal,
            ));
            self.windows.push(Window {
                monitor,
                display,
                stop,
                task,
            });
        }
        self.closing.extend(old.into_values());
    }
}

fn same_picture(a: &Monitor, b: &Monitor) -> bool {
    let key = |m: &Monitor| (m.id.clone(), m.width, m.height, m.sunshine_port);
    key(a) == key(b) && a.refresh_hz.round() == b.refresh_hz.round()
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

/// Keeps one monitor on screen. Waits first for `before`, an older window for the same monitor.
async fn run_window(
    shared: Shared,
    before: Option<JoinHandle<()>>,
    monitor: Monitor,
    display: Option<Display>,
    mut stop: watch::Receiver<bool>,
) {
    if let Some(before) = before {
        let _ = before.await;
    }
    let port = monitor.sunshine_port;
    let label = if monitor.name.is_empty() {
        &monitor.id
    } else {
        &monitor.name
    };
    let problem = |text: String| {
        let _ = shared
            .events
            .send(Event::Problem(format!("Skärm {label}: {text}")));
    };
    let mut quick_failures = 0;
    while quick_failures < MAX_QUICK_FAILURES {
        if quick_failures > 0 {
            tokio::select! {
                _ = sleep(Duration::from_secs(1 << quick_failures)) => {}
                () = stopped(&mut stop) => return,
            }
        }
        let known = shared.paired.lock().unwrap().contains(&port);
        if !known {
            let result = tokio::select! {
                result = pair(&shared, port) => result,
                () = stopped(&mut stop) => return,
            };
            match result {
                Ok(()) => {
                    shared.paired.lock().unwrap().push(port);
                    let _ = shared.events.send(Event::Paired(port));
                }
                Err(why) => {
                    problem(format!("Moonlight kunde inte parkopplas: {why}"));
                    quick_failures += 1;
                    continue;
                }
            }
        }

        let started = Instant::now();
        let mut child = match start(
            &shared.options.moonlight,
            &stream_arguments(&shared.options, &monitor),
        ) {
            Ok(child) => child,
            Err(e) => {
                problem(format!("kan inte starta {}: {e}", shared.options.moonlight));
                return;
            }
        };
        if let (Some(output), Some(pid)) =
            (display.as_ref().and_then(|d| d.output.as_ref()), child.id())
        {
            place_in_sway(pid, output).await;
        }
        tokio::select! {
            _ = child.wait() => {}
            () = stopped(&mut stop) => {
                end(child).await;
                return;
            }
        }
        // The stream ended by itself, for example because the network was away for a while.
        quick_failures = if started.elapsed() > Duration::from_secs(20) {
            1
        } else {
            quick_failures + 1
        };
    }
    problem("bilden startar inte. Kontrollera att Sunshine är igång på datorn".into());
}

/// Pairs Moonlight with one Sunshine instance. The host enters the code, so the user need not.
async fn pair(shared: &Shared, port: u16) -> Result<(), String> {
    let _one_at_a_time = shared.pairing.lock().await;
    let pin = format!(
        "{:04}",
        getrandom::u32().map_err(|e| e.to_string())? % 10_000
    );
    let (answer_tx, answer) = oneshot::channel();
    shared.answers.lock().unwrap().insert(port, answer_tx);

    let arguments = [
        "pair".into(),
        address(&shared.options.host, port),
        "--pin".into(),
        pin.clone(),
    ];
    let mut child = start(&shared.options.moonlight, &arguments).map_err(|e| e.to_string())?;
    let _ = shared.to_host.send(ToHost::SunshinePair {
        sunshine_port: port,
        pin,
        name: shared.options.name.clone(),
    });
    let result = match timeout(PAIR_TIMEOUT, answer).await {
        Ok(Ok(result)) => result,
        _ => Err("datorn svarade inte".into()),
    };
    // Moonlight needs a moment to save the result, and may leave a window open after a failure.
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
    end(child).await;
    result
}

fn start(moonlight: &str, arguments: &[String]) -> std::io::Result<Child> {
    let mut words = moonlight.split_whitespace();
    let program = words.next().unwrap_or("moonlight");
    Command::new(program)
        .args(words)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
}

/// Asks Moonlight to quit, so that the host ends the stream at once.
async fn end(mut child: Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: the child has not been waited for, so the process id is still its own.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        if timeout(Duration::from_secs(3), child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
}

/// The displays of this computer, from left to right. At least one.
async fn displays() -> Vec<Display> {
    if std::env::var_os("SWAYSOCK").is_some() {
        let answer = Command::new("swaymsg")
            .args(["-r", "-t", "get_outputs"])
            .output()
            .await;
        if let Some(found) = answer.ok().and_then(|a| parse_sway_outputs(&a.stdout)) {
            return found;
        }
    }
    let connected = std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            std::fs::read_to_string(entry.path().join("status"))
                .is_ok_and(|status| status.trim() == "connected")
        })
        .count();
    vec![Display { output: None }; connected.max(1)]
}

fn parse_sway_outputs(json: &[u8]) -> Option<Vec<Display>> {
    let outputs: Vec<serde_json::Value> = serde_json::from_slice(json).ok()?;
    let mut found: Vec<(i64, i64, String)> = outputs
        .iter()
        .filter(|o| o["active"] == true)
        .filter_map(|o| {
            let (x, y) = (o["rect"]["x"].as_i64()?, o["rect"]["y"].as_i64()?);
            Some((x, y, o["name"].as_str()?.to_string()))
        })
        .collect();
    found.sort();
    (!found.is_empty()).then(|| {
        found
            .into_iter()
            .map(|(_, _, name)| Display { output: Some(name) })
            .collect()
    })
}

async fn place_in_sway(pid: u32, output: &str) {
    // Without the outer quotes, Sway would run the part after the comma at once, on any window.
    let rule = format!(
        "for_window [pid={pid}] 'move container to output \"{output}\", fullscreen enable'"
    );
    let _ = Command::new("swaymsg")
        .arg(rule)
        .stdout(Stdio::null())
        .status()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: &str, x: i32, primary: bool) -> Monitor {
        Monitor {
            id: id.into(),
            name: String::new(),
            x,
            y: 0,
            width: 2560,
            height: 1440,
            refresh_hz: 143.97,
            primary,
            sunshine_port: 47989,
        }
    }

    fn ids(monitors: Vec<Monitor>) -> String {
        monitors.into_iter().map(|m| m.id).collect()
    }

    #[test]
    fn chooses_monitors_as_they_stand_on_the_host() {
        let row = [
            monitor("b", 0, true),
            monitor("c", 2560, false),
            monitor("a", -1920, false),
        ];
        let auto = |displays, step| ids(choose(&row, &Choice::Auto, displays, step));
        assert_eq!(auto(3, 0), "abc");
        assert_eq!(auto(5, 0), "abc");
        assert_eq!(auto(2, 0), "ab");
        assert_eq!(auto(1, 0), "b");
        assert_eq!(
            (auto(1, 1), auto(1, 2), auto(1, -1)),
            ("c".into(), "a".into(), "a".into())
        );
        assert_eq!(auto(2, 1), "bc");
        assert_eq!(ids(choose(&row, &Choice::All, 1, 0)), "abc");
        assert_eq!(
            ids(choose(&row, &Choice::Only(vec!["c".into()]), 2, 0)),
            "c"
        );
        assert!(choose(&[], &Choice::Auto, 1, 0).is_empty());
    }

    #[test]
    fn moonlight_gets_the_size_and_rate_of_the_monitor() {
        let options = Options {
            moonlight: "moonlight".into(),
            host: "fd7a::1".into(),
            name: "x".into(),
            monitors: Choice::Auto,
            bitrate_kbps: Some(80_000),
            extra: vec!["--no-vsync".into()],
        };
        let line = stream_arguments(&options, &monitor("a", 0, true)).join(" ");
        assert!(
            line.starts_with("stream [fd7a::1]:47989 Desktop --resolution 2560x1440 --fps 144 ")
        );
        assert!(line.ends_with("--bitrate 80000 --no-vsync"));
    }

    #[test]
    fn reads_sway_outputs_from_left_to_right() {
        let json = br#"[{"name":"DP-1","active":true,"rect":{"x":1920,"y":0}},
            {"name":"eDP-1","active":true,"rect":{"x":0,"y":0}},
            {"name":"HDMI-A-1","active":false,"rect":{"x":0,"y":0}}]"#;
        let names: Vec<_> = parse_sway_outputs(json)
            .unwrap()
            .into_iter()
            .filter_map(|d| d.output)
            .collect();
        assert_eq!(names, ["eDP-1", "DP-1"]);
        assert_eq!(parse_sway_outputs(b"[]"), None);
    }
}
