//! Keeps the client connected and ties input, control channel and video together.

use crate::capture::{self, Capture, Command};
use crate::control;
use crate::control::{Control, Refused, Sender};
use crate::engine::{coalesce, Action, Engine};
use crate::protocol::{FromHost, ToHost};
use crate::video::{self, Video};
use anyhow::{anyhow, Result};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::time::{interval, sleep, timeout, MissedTickBehavior};
use vrcu_switchbot::host::PairedHost;
use vrcu_switchbot::route::Route;

const SILENCE_LIMIT: Duration = Duration::from_secs(5);
/// How long to look for a host that has disappeared.
const GIVE_UP: Duration = Duration::from_secs(180);

#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    Quit,
    /// The host does not accept this client any more.
    NotPaired,
    Unreachable,
}

pub struct Settings {
    pub host: PairedHost,
    pub route: Arc<Route>,
    /// Set in direct mode. `host` in it is filled in from the route.
    pub video: Option<video::Options>,
}

/// Where the session reports what the user should see, and what must be saved.
pub trait Observer {
    fn say(&self, text: &str);
    fn latency(&self, round_trip: Duration);
    fn save(&self, host: &PairedHost);
}

enum End {
    Quit,
    Lost(anyhow::Error),
    Refused(Refused),
}

struct Session<'a> {
    host: PairedHost,
    route: Arc<Route>,
    video_options: Option<video::Options>,
    video: Option<Video>,
    video_events: UnboundedReceiver<video::Event>,
    video_events_tx: UnboundedSender<video::Event>,
    engine: Engine,
    capture: Capture,
    /// The user wants this computer's mouse and keyboard to control the host.
    want_grab: bool,
    /// A game on the host has locked the mouse.
    locked: bool,
    out_tx: UnboundedSender<ToHost>,
    observer: &'a (dyn Observer + Sync),
}

/// Runs until the user quits, `shutdown` completes, or the host is gone.
pub async fn run(
    settings: Settings,
    capture: Capture,
    observer: &(dyn Observer + Sync),
    shutdown: impl Future<Output = ()>,
) -> Result<Exit> {
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let (video_events_tx, video_events) = mpsc::unbounded_channel();
    let mut session = Session {
        host: settings.host,
        route: settings.route,
        video_options: settings.video,
        video: None,
        video_events,
        video_events_tx,
        engine: Engine::default(),
        capture,
        want_grab: true,
        locked: false,
        out_tx,
        observer,
    };
    let result = tokio::select! {
        result = session.stay_connected(&mut out_rx) => result,
        _ = shutdown => Ok(Exit::Quit),
    };
    session.ungrab();
    if let Some(video) = &mut session.video {
        video.stop().await;
    }
    result
}

impl Session<'_> {
    async fn stay_connected(&mut self, out_rx: &mut UnboundedReceiver<ToHost>) -> Result<Exit> {
        let mut lost = Instant::now();
        let mut said = String::new();
        loop {
            let (host, route) = (self.host.clone(), self.route.clone());
            let connected = tokio::select! {
                connected = connect(&host, &route) => connected,
                () = self.wait_for_quit() => return Ok(Exit::Quit),
            };
            let error = match connected {
                Ok(control) => {
                    said.clear();
                    let end = self.connected(control, out_rx).await;
                    self.ungrab();
                    lost = Instant::now();
                    match end {
                        End::Quit => return Ok(Exit::Quit),
                        End::Refused(e) if e.code == "auth_failed" => {
                            self.observer.say(&format!("Fel: {e}."));
                            return Ok(Exit::NotPaired);
                        }
                        End::Refused(e) => return Err(e.into()),
                        End::Lost(e) => e,
                    }
                }
                Err(e) => e,
            };
            if self.route.not_paired() {
                self.observer.say(&format!("Fel: {error:#}."));
                return Ok(Exit::NotPaired);
            }
            if lost.elapsed() > GIVE_UP {
                self.observer.say(&format!("Ger upp: {error:#}."));
                return Ok(Exit::Unreachable);
            }
            let text = format!("Ingen kontakt: {error:#}. Försöker igen.");
            if text != said {
                self.observer.say(&text);
                said = text;
            }
            tokio::select! {
                () = sleep(Duration::from_secs(1)) => {}
                () = self.wait_for_quit() => return Ok(Exit::Quit),
            }
        }
    }

    /// Follows the shortcuts while there is no connection. Returns when the user quits.
    async fn wait_for_quit(&mut self) {
        while let Some(event) = self.capture.events.recv().await {
            if let capture::Event::Input(input) = event {
                for action in self.engine.handle(input) {
                    match action {
                        Action::Quit => return,
                        Action::Grab => self.want_grab = !self.want_grab,
                        _ => {}
                    }
                }
            }
        }
        // The input thread is gone. Without it there is no session.
    }

    async fn connected(&mut self, control: Control, out_rx: &mut UnboundedReceiver<ToHost>) -> End {
        let Control {
            mut sender,
            mut receiver,
            ..
        } = control;
        // Anything left from an earlier connection is out of date.
        while out_rx.try_recv().is_ok() {}
        let end = {
            let writer = write(&mut sender, out_rx);
            tokio::pin!(writer);
            let clock = Instant::now();
            let mut last_message = Instant::now();
            let mut ready = false;
            let mut ping = interval(Duration::from_secs(1));
            ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    // Input first: it must never wait for anything else.
                    biased;
                    error = &mut writer => break End::Lost(error),
                    event = self.capture.events.recv() => match event {
                        Some(event) => if self.captured(event).await { break End::Quit },
                        None => break End::Quit,
                    },
                    message = receiver.next() => {
                        last_message = Instant::now();
                        match message {
                            Ok(FromHost::Layout { monitors }) => {
                                if !ready {
                                    ready = true;
                                    self.observer.say("Ansluten.");
                                    if self.want_grab {
                                        self.command(Command::Grab);
                                    }
                                }
                                self.show(monitors).await;
                            }
                            Ok(FromHost::Pointer { locked }) => self.locked = locked,
                            Ok(FromHost::Pong { t }) => self.observer.latency(
                                clock.elapsed().saturating_sub(Duration::try_from_secs_f64(t / 1000.0).unwrap_or_default()),
                            ),
                            Ok(FromHost::SunshinePaired { sunshine_port, ok, message }) => {
                                if let Some(video) = &self.video {
                                    let result = if ok { Ok(()) } else { Err(message) };
                                    video.answer(sunshine_port, result);
                                }
                            }
                            Ok(FromHost::Error { code, message }) => {
                                let refused = Refused { code, message };
                                if !ready {
                                    break End::Refused(refused);
                                }
                                self.observer.say(&format!("Fel: {refused}."));
                            }
                            Ok(_) => {}
                            Err(e) => break End::Lost(e),
                        }
                    }
                    Some(event) = self.video_events.recv() => self.video_event(event),
                    _ = ping.tick() => {
                        if last_message.elapsed() > SILENCE_LIMIT {
                            break End::Lost(anyhow!("datorn slutade svara"));
                        }
                        self.send(ToHost::Ping { t: clock.elapsed().as_secs_f64() * 1000.0 });
                    }
                }
            }
        };
        if matches!(end, End::Quit) {
            let rest = std::iter::from_fn(|| out_rx.try_recv().ok());
            let _ = timeout(Duration::from_millis(500), sender.send(rest)).await;
            sender.close().await;
        }
        end
    }

    /// Returns true when the user quits.
    async fn captured(&mut self, event: capture::Event) -> bool {
        let input = match event {
            capture::Event::Input(input) => input,
            capture::Event::Grabbed(grabbed) => {
                self.engine.set_grabbed(grabbed);
                self.observer.say(if grabbed {
                    "Mus och tangentbord styr nu datorn. Ctrl+Alt+Shift+Z släpper dem, Ctrl+Alt+Shift+Q avslutar."
                } else {
                    "Mus och tangentbord är tillbaka här. Ctrl+Alt+Shift+Z tar över dem igen."
                });
                return false;
            }
            capture::Event::Problem(problem) => {
                self.observer.say(&format!("Fel: {problem}."));
                return false;
            }
        };
        for action in self.engine.handle(input) {
            match action {
                Action::Send(message) => self.send(message),
                Action::Grab => {
                    self.want_grab = true;
                    self.command(Command::Grab);
                }
                Action::Ungrab => {
                    self.want_grab = false;
                    self.command(Command::Ungrab);
                }
                Action::NextMonitor => self.step(1).await,
                Action::PreviousMonitor => self.step(-1).await,
                Action::Quit => return true,
            }
        }
        false
    }

    async fn show(&mut self, monitors: Vec<crate::protocol::Monitor>) {
        let Some(options) = &self.video_options else {
            return;
        };
        for monitor in &monitors {
            if let Err(e) = self.route.open_video(monitor.sunshine_port).await {
                self.observer
                    .say(&format!("Skärm {}: {e:#}.", monitor.name));
            }
        }
        let video = self.video.get_or_insert_with(|| {
            let options = video::Options {
                host: self.route.video_host(),
                ..options.clone()
            };
            Video::new(
                options,
                self.host.sunshine_ports.clone(),
                self.out_tx.clone(),
                self.video_events_tx.clone(),
            )
        });
        video.show(monitors).await;
    }

    async fn step(&mut self, by: i64) {
        let Some(video) = &mut self.video else { return };
        if let Some(monitor) = video.step(by).await {
            // The cursor must follow, or it stays on a monitor that is no longer visible.
            if !self.locked {
                self.send(ToHost::MouseMoveAbs {
                    monitor,
                    x: 0.5,
                    y: 0.5,
                });
            }
        }
    }

    fn video_event(&mut self, event: video::Event) {
        match event {
            video::Event::Problem(problem) => self.observer.say(&problem),
            video::Event::Paired(port) => {
                self.host.sunshine_ports.push(port);
                self.observer.save(&self.host);
            }
        }
    }

    fn send(&self, message: ToHost) {
        let _ = self.out_tx.send(message);
    }

    fn command(&self, command: Command) {
        let _ = self.capture.commands.send(command);
    }

    /// Gives the devices back, without changing what the user wants.
    fn ungrab(&mut self) {
        self.engine.set_grabbed(false);
        self.command(Command::Ungrab);
    }
}

async fn connect(host: &PairedHost, route: &Route) -> Result<Control> {
    let mut control =
        control::Control::connect(route.control().await?, Some(&host.cert_sha256)).await?;
    control.hello(&host.token).await?;
    Ok(control)
}

/// Sends until the connection breaks.
async fn write(sender: &mut Sender, out: &mut UnboundedReceiver<ToHost>) -> anyhow::Error {
    while let Some(first) = out.recv().await {
        let mut waiting = vec![first];
        while let Ok(more) = out.try_recv() {
            waiting.push(more);
        }
        if let Err(e) = sender.send(coalesce(waiting)).await {
            return e;
        }
    }
    anyhow!("sessionen är slut")
}
