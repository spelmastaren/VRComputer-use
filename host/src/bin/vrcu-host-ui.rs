//! The host's window. It only shows and controls the host, which keeps running
//! when the window is closed.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};
use vrcu_host::admin::{self, Command, Report};
use vrcu_host::app::data_dirs;
use vrcu_host::sunshine::Status;
use vrcu_protocol::Role;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([520.0, 560.0]).with_min_inner_size([420.0, 380.0]),
        ..Default::default()
    };
    eframe::run_native("VR Computer Use", options, Box::new(|cc| Ok(Box::new(Window::new(&cc.egui_ctx)))))
}

struct Window {
    commands: Sender<Command>,
    answers: Receiver<Result<Report, String>>,
    report: Result<Report, String>,
    pin: Option<String>,
    /// The device whose removal is waiting for a second click.
    removing: Option<String>,
}

impl Window {
    fn new(ctx: &egui::Context) -> Self {
        let (commands, inbox) = channel::<Command>();
        let (outbox, answers) = channel();
        let ctx = ctx.clone();
        // Asking the host can take a moment and must not freeze the window.
        std::thread::spawn(move || loop {
            let command = match inbox.recv_timeout(Duration::from_secs(1)) {
                Ok(command) => command,
                Err(RecvTimeoutError::Timeout) => Command::Status,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let answer = admin::request(&data_dirs(), command).map_err(|e| format!("{e:#}"));
            if outbox.send(answer).is_err() {
                return;
            }
            ctx.request_repaint();
        });
        let _ = commands.send(Command::Status);
        Self { commands, answers, report: Err(String::new()), pin: None, removing: None }
    }

    fn ask(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

fn dot(ui: &mut egui::Ui, color: Color32) {
    let (area, _) = ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::hover());
    ui.painter().circle_filled(area.center(), 4.5, color);
}

const GREEN: Color32 = Color32::from_rgb(0x3f, 0xb9, 0x50);
const YELLOW: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
const RED: Color32 = Color32::from_rgb(0xf8, 0x51, 0x49);

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        while let Ok(answer) = self.answers.try_recv() {
            match &answer {
                Ok(Report { pin: Some(pin), .. }) => self.pin = Some(pin.clone()),
                Ok(Report { pairing: false, .. }) | Err(_) => self.pin = None,
                Ok(_) => {}
            }
            self.report = answer;
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.contents(ui));
        });
    }
}

impl Window {
    fn contents(&mut self, ui: &mut egui::Ui) {
        ui.heading("VR Computer Use");
        ui.add_space(8.0);
        let report = match self.report.clone() {
            Ok(report) => report,
            Err(e) => {
                ui.horizontal(|ui| {
                    dot(ui, RED);
                    ui.label("Värden är inte igång på den här datorn.");
                });
                ui.weak(e);
                return;
            }
        };
        ui.horizontal(|ui| {
            dot(ui, GREEN);
            ui.label("Värden är igång och kan ta emot anslutningar.");
        });
        if !report.sunshine_installed {
            ui.colored_label(YELLOW, "Sunshine är inte installerat, så ingen bild kan skickas.");
            ui.hyperlink_to("Hämta Sunshine", "https://github.com/LizardByte/Sunshine/releases");
        }

        ui.add_space(16.0);
        ui.strong("Skärmar");
        for m in &report.monitors {
            ui.horizontal(|ui| {
                let (color, text) = match &m.video {
                    Status::Running => (GREEN, "Redo".to_owned()),
                    Status::Starting => (YELLOW, "Startar".to_owned()),
                    Status::Failed(e) => (RED, e.clone()),
                };
                dot(ui, color);
                let main = if m.monitor.primary { ", huvudskärm" } else { "" };
                ui.label(format!(
                    "{} ({}×{}, {:.0} Hz{main})",
                    m.monitor.name, m.monitor.width, m.monitor.height, m.monitor.refresh_hz
                ));
                ui.weak(text);
            });
        }

        ui.add_space(16.0);
        ui.strong("Enheter");
        if report.devices.is_empty() {
            ui.weak("Inga enheter är parkopplade än.");
        }
        for device in &report.devices {
            ui.horizontal(|ui| {
                dot(ui, if device.connected { GREEN } else { Color32::GRAY });
                let kind = match device.role {
                    Role::Vr => "VR",
                    Role::Client => "dator",
                };
                ui.label(format!("{} ({kind})", device.name));
                ui.weak(if device.connected { "Ansluten" } else { "Inte ansluten" });
                let asked = self.removing.as_deref() == Some(&device.id);
                if ui.button(if asked { "Klicka igen för att ta bort" } else { "Ta bort" }).clicked() {
                    self.removing = if asked {
                        self.ask(Command::RemoveDevice { id: device.id.clone() });
                        None
                    } else {
                        Some(device.id.clone())
                    };
                }
            });
        }
        ui.add_space(12.0);
        match &self.pin {
            Some(pin) => {
                ui.label("Skriv in den här koden i VR-appen eller på den andra datorn:");
                ui.label(RichText::new(pin).monospace().size(44.0));
                ui.weak("Koden gäller i två minuter och kan användas en gång.");
                if ui.button("Avbryt").clicked() {
                    self.ask(Command::CancelPairing);
                }
            }
            None => {
                if ui.button("Parkoppla en ny enhet").clicked() {
                    self.ask(Command::StartPairing);
                }
            }
        }
    }
}
