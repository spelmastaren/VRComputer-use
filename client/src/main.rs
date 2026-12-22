//! `vrcu-client`: control the host with this computer's mouse and keyboard, for the VR app
//! (`--mode vr`) or with the host's monitors shown here (`--mode direct`).
//!
//! Exit codes are read by the Arch system's start screens, so keep them stable.

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Runtime;
use vrcu_client::capture;
use vrcu_client::control::Control;
use vrcu_client::session::{self, Exit, Observer, Settings};
use vrcu_client::video::{Choice, Options};
use vrcu_switchbot::host::{split_host, HostState, Link, PairedHost};
use vrcu_switchbot::power::{self, Config, PressLog};
use vrcu_switchbot::route::{explain_pairing, link_dir, Route};
use vrcu_switchbot::secrets::Secrets;
use vrcu_switchbot::switchbot::Client;

const FAILED: u8 = 1;
const NOT_PAIRED: u8 = 10;
const UNREACHABLE: u8 = 11;

/// Styr värddatorn med den här datorns mus och tangentbord.
#[derive(Parser)]
#[command(version, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    run: Run,
}

#[derive(Subcommand)]
enum Command {
    /// Parkoppla med värddatorn. Koden visas i datorns app
    Pair(Pair),
    /// Glöm den parkopplade datorn
    Unpair,
}

#[derive(Args)]
struct Pair {
    /// Koden som visas i datorns app
    #[arg(long)]
    pin: Option<String>,
    /// Anslutningsserverns adress, som visas bredvid koden. Behövs inte på samma nätverk
    #[arg(long, conflicts_with = "host")]
    server: Option<String>,
    /// Gå direkt till en adress i stället, för test på samma nätverk
    #[arg(long)]
    host: Option<String>,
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
    mode: Option<Mode>,
    /// Använd en annan adress till den parkopplade datorn
    #[arg(long)]
    host: Option<String>,
    /// Vilka av datorns skärmar som visas: auto, all eller id:n med komma emellan
    #[arg(long, default_value = "auto")]
    monitors: String,
    /// Bildens datamängd i kbit/s per skärm. Moonlight väljer om inget anges
    #[arg(long)]
    bitrate: Option<u32>,
    /// Kommandot som startar Moonlight
    #[arg(long, default_value = "moonlight", env = "VRCU_MOONLIGHT")]
    moonlight: String,
    /// Skickas vidare till Moonlight, till exempel --moonlight-arg=--no-vsync
    #[arg(long, allow_hyphen_values = true)]
    moonlight_arg: Vec<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = Secrets::open().and_then(|secrets| match cli.command {
        Some(Command::Pair(pair)) => pair_with(&secrets, &runtime()?, pair).map(|_| 0),
        Some(Command::Unpair) => unpair(&secrets).map(|()| {
            println!("Datorn är bortglömd här. Ta även bort klienten i datorns app.");
            0
        }),
        None => run(secrets, cli.run),
    });
    ExitCode::from(result.unwrap_or_else(|e| {
        eprintln!("Fel: {e:#}.");
        FAILED
    }))
}

fn run(secrets: Secrets, options: Run) -> Result<u8> {
    let runtime = runtime()?;
    let mut host = match PairedHost::load(&secrets)? {
        Some(host) => host,
        None if interactive() => {
            let pair = Pair {
                pin: None,
                server: None,
                host: options.host.clone(),
            };
            pair_with(&secrets, &runtime, pair)?
        }
        None => {
            eprintln!("Ingen dator är parkopplad. Kör: vrcu-client pair");
            return Ok(NOT_PAIRED);
        }
    };
    if let Some(address) = options.host {
        host.link = Link::Address(address);
    }
    let mode = match options.mode {
        Some(mode) => mode,
        None if interactive() => ask_mode()?,
        None => bail!("ange --mode vr eller --mode direct"),
    };
    // Before anything else, so that a missing permission is seen at once.
    let capture = capture::start()?;
    let route = Arc::new(Route::open(
        &host.link,
        &link_dir()?,
        &computer_name(),
        runtime.handle(),
    )?);
    if let Some(code) = make_ready(&secrets, &route)? {
        return Ok(code);
    }
    let video = (mode == Mode::Direct).then(|| Options {
        moonlight: options.moonlight,
        host: String::new(),
        name: computer_name(),
        monitors: match options.monitors.as_str() {
            "auto" => Choice::Auto,
            "all" => Choice::All,
            ids => Choice::Only(ids.split(',').map(|id| id.trim().to_string()).collect()),
        },
        bitrate_kbps: options.bitrate,
        extra: options.moonlight_arg,
    });

    let screen = Screen {
        secrets,
        live: io::stdout().is_terminal(),
        latency_shown: AtomicBool::new(false),
    };
    let exit = runtime.block_on(session::run(
        Settings {
            host,
            route: route.clone(),
            video,
        },
        capture,
        &screen,
        shutdown(),
    ))?;
    if let Ok(route) = Arc::try_unwrap(route) {
        route.close();
    }
    screen.say("Avslutad.");
    Ok(match exit {
        Exit::Quit => 0,
        Exit::NotPaired => NOT_PAIRED,
        Exit::Unreachable => UNREACHABLE,
    })
}

/// Makes sure that the host is on. Starts it only if the user says so. Returns the exit code if
/// there is no way forward.
fn make_ready(secrets: &Secrets, route: &Route) -> Result<Option<u8>> {
    let state = route.check();
    match &state {
        HostState::Ready => return Ok(None),
        HostState::OnWithoutApp => {
            println!("Datorn är på, men värdappen svarar inte. Väntar på den.");
            return Ok(wait(route));
        }
        HostState::OnButUnreachable(why) => {
            println!("Kan inte ansluta: {why}.");
            return Ok(wait(route));
        }
        HostState::NotPaired => {
            println!("Datorn känner inte igen den här klienten. Kör: vrcu-client pair");
            return Ok(Some(NOT_PAIRED));
        }
        HostState::Off => println!("Datorn svarar inte och ser ut att vara av."),
        HostState::Unknown(why) => println!("Får ingen kontakt: {why}."),
    }
    if !interactive() {
        return Ok(Some(UNREACHABLE));
    }
    let Some(config) = Config::load(secrets)? else {
        println!("Starta datorn själv, eller ställ in SwitchBot med: vrcu-power configure");
        return Ok(wait(route));
    };
    println!("Om datorn ändå är på kan ett tryck på startknappen stänga av den.");
    let agreed = yes(if state == HostState::Off {
        "Ska SwitchBot starta den? [j/n] "
    } else {
        "Har du sett att den är av, och ska SwitchBot starta den? [j/n] "
    })?;
    if !agreed {
        return Ok(Some(UNREACHABLE));
    }
    // Some time may have passed since the question, so look again.
    let state = match route.check() {
        HostState::Ready => return Ok(None),
        HostState::Unknown(_) => HostState::Off,
        state => state,
    };
    let client = Client::new(config.credentials);
    match power::press_once(state, &PressLog::open()?, &client, &config.device_id) {
        Ok(()) => println!("Boten tryckte på startknappen."),
        Err(e) => println!("Tryckte inte: {e}."),
    }
    Ok(wait(route))
}

fn wait(route: &Route) -> Option<u8> {
    let live = io::stdout().is_terminal();
    let ready = route.wait_until_ready(power::BOOT_TIME, |passed| {
        if live {
            print!("\rVäntar på datorn, {} s ", passed.as_secs());
            let _ = io::stdout().flush();
        }
    });
    println!(
        "{}",
        if ready {
            "\nDatorn svarar."
        } else {
            "\nDatorn svarade inte."
        }
    );
    (!ready).then_some(UNREACHABLE)
}

fn pair_with(secrets: &Secrets, runtime: &Runtime, pair: Pair) -> Result<PairedHost> {
    let code = match pair.pin {
        Some(pin) => pin,
        None if interactive() => line("Koden som visas i datorns app: ")?,
        None => bail!("ange koden med --pin"),
    };
    let paired = match pair.host {
        Some(address) => runtime.block_on(pair_by_address(address, &code))?,
        None => {
            let place = match pair.server {
                Some(server) => server,
                None => find_host(runtime)?,
            };
            runtime.block_on(pair_by_code(&place, &code))?
        }
    };
    paired.save(secrets)?;
    println!("Parkopplad.");
    Ok(paired)
}

/// Forgets the host, and the key that this device was known by.
fn unpair(secrets: &Secrets) -> Result<()> {
    PairedHost::forget(secrets)?;
    match std::fs::remove_file(link_dir()?.join("link.json")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Looks for the host on this network. Asks for the server only when that is not enough.
fn find_host(runtime: &Runtime) -> Result<String> {
    println!("Letar efter datorn på nätverket.");
    let mut found = runtime.block_on(vrcu_link::discover(&link_dir()?, Duration::from_secs(3)))?;
    match found.len() {
        1 => {
            let host = found.remove(0);
            println!("Hittade {}.", host.name);
            Ok(host.id.to_string())
        }
        _ if interactive() => line("Serverns adress, som visas bredvid koden: "),
        0 => bail!("hittar inte datorn på det här nätverket, ange servern med --server"),
        _ => bail!("det finns flera datorer på nätverket, ange servern med --server"),
    }
}

/// Pairs over the peer-to-peer connection. The code has already proven who the host is.
async fn pair_by_code(place: &str, code: &str) -> Result<PairedHost> {
    #[derive(serde::Deserialize)]
    struct Extra {
        token: String,
        cert_sha256: String,
    }
    let paired = vrcu_link::pair(&link_dir()?, &computer_name(), place, code)
        .await
        .map_err(|e| anyhow::anyhow!("kunde inte parkoppla: {}", explain_pairing(&e)))?;
    let extra: Extra = serde_json::from_value(paired.extra)
        .map_err(|_| anyhow::anyhow!("datorns app är för gammal, uppdatera den"))?;
    Ok(PairedHost {
        link: Link::Peer(paired.id.to_string()),
        token: extra.token,
        cert_sha256: extra.cert_sha256,
        sunshine_ports: vec![],
    })
}

async fn pair_by_address(address: String, code: &str) -> Result<PairedHost> {
    let (name, port) = split_host(&address);
    let connect = tokio::net::TcpStream::connect((name.as_str(), port));
    let stream = tokio::time::timeout(Duration::from_secs(5), connect)
        .await
        .context("datorn svarar inte")?
        .context("kan inte ansluta till datorn")?;
    let control = Control::connect(stream, None).await?;
    let (token, cert_sha256) = control.pair(code.trim(), &computer_name()).await?;
    Ok(PairedHost {
        link: Link::Address(address),
        token,
        cert_sha256,
        sunshine_ports: vec![],
    })
}

struct Screen {
    secrets: Secrets,
    /// Standard output is a terminal, so one line can be updated in place.
    live: bool,
    latency_shown: AtomicBool,
}

impl Observer for Screen {
    fn say(&self, text: &str) {
        if self.latency_shown.swap(false, Ordering::Relaxed) {
            println!();
        }
        println!("{text}");
    }

    fn latency(&self, round_trip: Duration) {
        if self.live {
            print!(
                "\rSvarstid för styrningen: {:.1} ms   ",
                round_trip.as_secs_f64() * 1000.0
            );
            let _ = io::stdout().flush();
            self.latency_shown.store(true, Ordering::Relaxed);
        }
    }

    fn save(&self, host: &PairedHost) {
        // The secret store blocks, which is not allowed on the runtime's own thread.
        if let Err(e) = tokio::task::block_in_place(|| host.save(&self.secrets)) {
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

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut terminate), Ok(mut hangup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

fn computer_name() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

fn interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn ask_mode() -> Result<Mode> {
    println!("1. Tillägg till VR: skärmarna syns i headsetet, du styr med den här datorn");
    println!("2. Direktanslutning: skärmarna visas här");
    match line("Välj 1 eller 2: ")?.as_str() {
        "1" => Ok(Mode::Vr),
        "2" => Ok(Mode::Direct),
        _ => bail!("välj 1 eller 2"),
    }
}

fn yes(prompt: &str) -> Result<bool> {
    Ok(matches!(line(prompt)?.to_lowercase().as_str(), "j" | "ja"))
}

fn line(prompt: &str) -> Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut text = String::new();
    let read = io::stdin()
        .lock()
        .read_line(&mut text)
        .context("kan inte läsa svaret")?;
    anyhow::ensure!(read > 0, "inget svar");
    Ok(text.trim().to_string())
}
