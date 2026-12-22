//! `vrcu-client`: controls the host with this computer's mouse and keyboard, for the VR app
//! (`--mode vr`) or with the host's monitors shown here (`--mode direct`).
//!
//! Run by the start screens in `os/`, which check and start the host first, read the exit code
//! and show the last line of output to the user.

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::signal::unix::{signal, SignalKind};
use vrcu_client::capture;
use vrcu_client::session::{self, Exit, Observer, Settings};
use vrcu_client::video::{Choice, Options};
use vrcu_switchbot::host::PairedHost;
use vrcu_switchbot::route::{explain_pairing, link_dir, Route};
use vrcu_switchbot::secrets::Secrets;

const FAILED: u8 = 1;
const NOT_PAIRED: u8 = 10;
const UNREACHABLE: u8 = 11;
const LATENCY_INTERVAL: Duration = Duration::from_secs(10);

/// Styr värddatorn med den här datorns mus och tangentbord.
#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    run: Option<Run>,
}

#[derive(Subcommand)]
enum Command {
    /// Parkoppla med värddatorn
    Pair {
        /// Koden som visas i datorns app
        #[arg(long)]
        pin: String,
        /// Anslutningsserverns adress, som visas bredvid koden. Behövs inte på samma nätverk
        #[arg(long)]
        server: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// Skärmarna syns i VR, bara mus och tangentbord skickas härifrån
    Vr,
    /// Datorns skärmar visas här
    Direct,
}

#[derive(Args)]
struct Run {
    #[arg(long, value_enum)]
    mode: Mode,
    /// Vilka av datorns skärmar som visas: auto, all eller id:n med komma emellan
    #[arg(long, default_value = "auto")]
    monitors: String,
    /// Bildens datamängd i kbit/s per skärm. Moonlight väljer om inget anges
    #[arg(long)]
    bitrate: Option<u32>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match (cli.command, cli.run) {
        (Some(Command::Pair { pin, server }), _) => pair(&pin, server).map(|()| 0),
        (None, Some(options)) => run(options),
        (None, None) => Err(anyhow::anyhow!("ange --mode")),
    };
    ExitCode::from(result.unwrap_or_else(|e| {
        eprintln!("{e:#}");
        FAILED
    }))
}

fn run(options: Run) -> Result<u8> {
    let runtime = runtime()?;
    let secrets = Secrets::open()?;
    let Some(host) = PairedHost::load(&secrets)? else {
        eprintln!("datorn är inte parkopplad");
        return Ok(NOT_PAIRED);
    };
    let capture = capture::start()?;
    let route = Route::open(&host.id, &link_dir()?, &computer_name(), runtime.handle())?;
    let video = (options.mode == Mode::Direct).then(|| Options {
        moonlight: "moonlight".into(),
        host: route.video_host(),
        name: computer_name(),
        monitors: match options.monitors.as_str() {
            "auto" => Choice::Auto,
            "all" => Choice::All,
            ids => Choice::Only(ids.split(',').map(|id| id.trim().to_string()).collect()),
        },
        bitrate_kbps: options.bitrate,
    });

    let route = Arc::new(route);
    let settings = Settings {
        host,
        route: route.clone(),
        video,
    };
    let output = Output {
        secrets,
        latency_shown: Mutex::new(None),
    };
    let exit = runtime.block_on(session::run(settings, capture, &output, shutdown()));
    if let Ok(route) = Arc::try_unwrap(route) {
        route.close();
    }
    Ok(match exit? {
        Exit::Quit => 0,
        Exit::NotPaired => NOT_PAIRED,
        Exit::Unreachable => UNREACHABLE,
    })
}

/// Pairs over the peer-to-peer connection. The code proves who the host is.
fn pair(code: &str, server: Option<String>) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Extra {
        token: String,
        cert_sha256: String,
    }
    let dir = link_dir()?;
    let runtime = runtime()?;
    let place = match server {
        Some(server) => server,
        None => find_host(&runtime)?,
    };
    let paired = runtime
        .block_on(vrcu_link::pair(&dir, &computer_name(), &place, code))
        .map_err(|e| anyhow::anyhow!("kunde inte parkoppla: {}", explain_pairing(&e)))?;
    let extra: Extra =
        serde_json::from_value(paired.extra).context("datorns app är för gammal, uppdatera den")?;
    PairedHost {
        id: paired.id.to_string(),
        token: extra.token,
        cert_sha256: extra.cert_sha256,
        sunshine_ports: vec![],
    }
    .save(&Secrets::open()?)
}

/// Looks for the host on this network, where no server is needed.
fn find_host(runtime: &Runtime) -> Result<String> {
    let found = runtime.block_on(vrcu_link::discover(&link_dir()?, Duration::from_secs(3)))?;
    match found.as_slice() {
        [host] => Ok(host.id.to_string()),
        [] => bail!("hittar inte datorn på det här nätverket, fyll i serverns adress"),
        _ => bail!("det finns flera datorer på nätverket, fyll i serverns adress"),
    }
}

struct Output {
    secrets: Secrets,
    latency_shown: Mutex<Option<Instant>>,
}

impl Observer for Output {
    fn say(&self, text: &str) {
        println!("{text}");
    }

    fn latency(&self, round_trip: Duration) {
        let mut shown = self.latency_shown.lock().unwrap();
        if shown.is_none_or(|at| at.elapsed() >= LATENCY_INTERVAL) {
            *shown = Some(Instant::now());
            println!(
                "Svarstid för styrningen: {:.0} ms",
                round_trip.as_secs_f64() * 1000.0
            );
        }
    }

    fn save(&self, host: &PairedHost) {
        if let Err(e) = host.save(&self.secrets) {
            self.say(&format!("Kunde inte spara: {e:#}."));
        }
    }
}

fn runtime() -> Result<Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?)
}

/// The system asks the client to end, for example with the emergency shortcut in Sway.
async fn shutdown() {
    let (Ok(mut terminate), Ok(mut interrupt)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
}

fn computer_name() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}
