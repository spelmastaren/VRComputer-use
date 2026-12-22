//! `vrcu-power`: tells whether the host is on, and starts it with a SwitchBot Bot.
//!
//! Run by the start screens in `os/`, which show the last line of standard error to the user.

use anyhow::Result;
use clap::Parser;
use serde::de::DeserializeOwned;
use std::io;
use std::process::ExitCode;
use vrcu_switchbot::host::{HostState, PairedHost};
use vrcu_switchbot::power::{self, Config, PressError, PressLog};
use vrcu_switchbot::route::{link_dir, Route};
use vrcu_switchbot::secrets::Secrets;
use vrcu_switchbot::switchbot::{Client, Credentials};

const OFF: u8 = 1;
const NOT_CONFIGURED: u8 = 2;
const ON_BUT_UNREACHABLE: u8 = 3;
const CANNOT_TELL: u8 = 4;
const PRESS_REFUSED: u8 = 5;
const FAILED: u8 = 6;
const NOT_PAIRED: u8 = 10;

/// Kollar om värddatorn är på och startar den med en SwitchBot Bot.
#[derive(Parser)]
#[command(version)]
enum Command {
    /// Kolla om datorn är på. 0 = på, 1 = av, 3 = på men går inte att ansluta till, 4 = okänt
    Check,
    /// Tryck på Boten en gång, om datorn ser ut att vara av
    Press {
        /// Användaren har själv sett att datorn är av. Ett tryck kan stänga av en dator som är på
        #[arg(long)]
        assume_off: bool,
    },
    /// Lista kontots Botar som JSON. Läser {"token","secret"} från stdin
    Bots,
    /// Spara {"token","secret","device_id"} från stdin
    Configure,
}

fn main() -> ExitCode {
    ExitCode::from(run(Command::parse()).unwrap_or_else(|e| {
        eprintln!("{e:#}");
        FAILED
    }))
}

fn run(command: Command) -> Result<u8> {
    let secrets = Secrets::open()?;
    match command {
        Command::Check => with_route(&secrets, |route| Ok(report(route.check()))),
        Command::Press { assume_off } => {
            let Some(config) = Config::load(&secrets)? else {
                eprintln!("SwitchBot är inte inställt");
                return Ok(NOT_CONFIGURED);
            };
            with_route(&secrets, |route| press(config, route, assume_off))
        }
        Command::Bots => {
            let mut devices = Client::new(read::<Credentials>()?).devices()?;
            devices.retain(|d| d.device_type.eq_ignore_ascii_case("bot"));
            println!("{}", serde_json::to_string(&devices)?);
            Ok(0)
        }
        Command::Configure => read::<Config>()?.save(&secrets).map(|()| 0),
    }
}

/// Reads one JSON object. The error leaves out the details, since they could quote a secret.
fn read<T: DeserializeOwned>() -> Result<T> {
    serde_json::from_reader(io::stdin())
        .map_err(|_| anyhow::anyhow!("uppgifterna är ofullständiga"))
}

fn with_route(secrets: &Secrets, act: impl FnOnce(&Route) -> Result<u8>) -> Result<u8> {
    let Some(host) = PairedHost::load(secrets)? else {
        return Ok(report(HostState::NotPaired));
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let route = Route::open(&host.id, &link_dir()?, "vrcu-power", runtime.handle())?;
    let result = act(&route);
    route.close();
    result
}

fn report(state: HostState) -> u8 {
    let (text, code) = match state {
        HostState::Ready => return 0,
        HostState::Off => ("datorn svarar inte och ser ut att vara av".into(), OFF),
        HostState::OnButUnreachable(why) => (why, ON_BUT_UNREACHABLE),
        HostState::NotPaired => ("datorn är inte parkopplad".into(), NOT_PAIRED),
        HostState::Unknown(why) => (why, CANNOT_TELL),
    };
    eprintln!("{text}");
    code
}

fn press(config: Config, route: &Route, assume_off: bool) -> Result<u8> {
    let state = match route.check() {
        HostState::Unknown(_) if assume_off => HostState::Off,
        state => state,
    };
    let client = Client::new(config.credentials);
    let Err(error) = power::press_once(state, &PressLog::open()?, &client, &config.device_id)
    else {
        return Ok(0);
    };
    eprintln!("{error}");
    Ok(match error {
        PressError::NotOff(HostState::NotPaired) => NOT_PAIRED,
        PressError::NotOff(_) | PressError::JustPressed { .. } => PRESS_REFUSED,
        PressError::SwitchBot(_) | PressError::Internal(_) => FAILED,
    })
}
