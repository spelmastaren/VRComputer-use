//! `vrcu-power`: check the host, start it with a SwitchBot Bot, and store the SwitchBot details.
//!
//! Exit codes are read by the Arch system's start screens, so keep them stable.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::process::ExitCode;
use std::time::Duration;
use vrcu_switchbot::host::{HostState, Link, PairedHost};
use vrcu_switchbot::power::{self, Config, PressError, PressLog};
use vrcu_switchbot::route::{link_dir, Route};
use vrcu_switchbot::secrets::{Location, Secrets};
use vrcu_switchbot::switchbot::{Client, Credentials};

const OFF: u8 = 1;
const NOT_CONFIGURED: u8 = 2;
const ON_WITHOUT_APP: u8 = 3;
const CANNOT_TELL: u8 = 4;
const PRESS_REFUSED: u8 = 5;
const FAILED: u8 = 6;
const NOT_PAIRED: u8 = 10;

/// Kollar om värddatorn är på och startar den med en SwitchBot Bot.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Kolla om datorn är på. 0 = redo, 1 = av, 3 = på men går inte att ansluta till, 4 = går inte att avgöra, 10 = inte parkopplad
    Check {
        /// Adress att använda i stället för den parkopplade datorn
        #[arg(long)]
        host: Option<String>,
    },
    /// Tryck på Boten en gång, om datorn är av
    Press {
        /// Adress att använda i stället för den parkopplade datorn
        #[arg(long)]
        host: Option<String>,
        /// Jag har själv sett att datorn är av. Ett tryck på en dator som är på kan stänga av den
        #[arg(long)]
        assume_off: bool,
    },
    /// Vänta tills värdappen svarar
    Wait {
        /// Adress att använda i stället för den parkopplade datorn
        #[arg(long)]
        host: Option<String>,
        /// Längsta väntan i sekunder
        #[arg(long, default_value_t = power::BOOT_TIME.as_secs())]
        timeout: u64,
    },
    /// Spara token, secret och device_id. Frågar i terminalen, eller läser JSON från stdin
    Configure,
}

fn main() -> ExitCode {
    ExitCode::from(run(Cli::parse().command).unwrap_or_else(|e| {
        eprintln!("{e:#}");
        FAILED
    }))
}

fn run(command: Command) -> Result<u8> {
    let secrets = Secrets::open()?;
    let link = match &command {
        Command::Configure => return configure(&secrets).map(|()| 0),
        Command::Check { host } | Command::Press { host, .. } | Command::Wait { host, .. } => {
            match host {
                Some(address) => Link::Address(address.clone()),
                None => match PairedHost::load(&secrets)? {
                    Some(host) => host.link,
                    None => {
                        eprintln!("Ingen dator är parkopplad. Kör: vrcu-client pair");
                        return Ok(NOT_PAIRED);
                    }
                },
            }
        }
    };
    if matches!(command, Command::Press { .. }) && Config::load(&secrets)?.is_none() {
        eprintln!("SwitchBot är inte inställt. Kör: vrcu-power configure");
        return Ok(NOT_CONFIGURED);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let route = Route::open(&link, &link_dir()?, "vrcu-power", runtime.handle())?;
    let result = match command {
        Command::Press { assume_off, .. } => press(&secrets, &route, assume_off),
        Command::Wait { timeout, .. } => {
            let ready = route.wait_until_ready(Duration::from_secs(timeout), |_| {});
            Ok(report(if ready {
                HostState::Ready
            } else {
                route.check()
            }))
        }
        _ => Ok(report(route.check())),
    };
    route.close();
    result
}

fn report(state: HostState) -> u8 {
    match state {
        HostState::Ready => {
            println!("Datorn är på och värdappen svarar.");
            0
        }
        HostState::Off => {
            println!("Datorn svarar inte och ser ut att vara av.");
            OFF
        }
        HostState::OnWithoutApp => {
            println!("Datorn är på, men värdappen svarar inte.");
            ON_WITHOUT_APP
        }
        HostState::OnButUnreachable(why) => {
            eprintln!("Kan inte ansluta: {why}");
            ON_WITHOUT_APP
        }
        HostState::NotPaired => {
            eprintln!("Datorn känner inte igen den här enheten. Kör: vrcu-client pair");
            NOT_PAIRED
        }
        HostState::Unknown(why) => {
            eprintln!("Kan inte avgöra om datorn är på: {why}");
            CANNOT_TELL
        }
    }
}

fn press(secrets: &Secrets, route: &Route, assume_off: bool) -> Result<u8> {
    let Some(config) = Config::load(secrets)? else {
        eprintln!("SwitchBot är inte inställt. Kör: vrcu-power configure");
        return Ok(NOT_CONFIGURED);
    };
    let client = Client::new(config.credentials);
    let state = match route.check() {
        HostState::Unknown(_) if assume_off => HostState::Off,
        state => state,
    };
    match power::press_once(state, &PressLog::open()?, &client, &config.device_id) {
        Ok(()) => {
            println!("Boten tryckte på startknappen.");
            Ok(0)
        }
        Err(e @ PressError::NotOff(HostState::NotPaired)) => {
            eprintln!("{e}");
            Ok(NOT_PAIRED)
        }
        Err(e @ (PressError::NotOff(_) | PressError::JustPressed { .. })) => {
            eprintln!("{e}");
            Ok(PRESS_REFUSED)
        }
        Err(e) => {
            eprintln!("{e}");
            Ok(FAILED)
        }
    }
}

fn configure(secrets: &Secrets) -> Result<()> {
    let config = if io::stdin().is_terminal() {
        ask()?
    } else {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        // The error is not passed on, since it could quote the secret.
        serde_json::from_str(&text)
            .map_err(|_| anyhow::anyhow!("väntade JSON med token, secret och device_id"))?
    };
    match config.save(secrets)? {
        Location::SecretStore => println!("Sparat i systemets nyckelring."),
        Location::File(path) => println!("Sparat i {} (bara du kan läsa filen).", path.display()),
    }
    Ok(())
}

fn ask() -> Result<Config> {
    println!("Token och secret finns i SwitchBot-appen under Profil, Inställningar, Om, Utvecklaralternativ.");
    println!("Tryck flera gånger på appversionen om utvecklaralternativen inte syns.");
    let credentials = Credentials {
        token: line("Token: ")?,
        secret: line("Secret: ")?,
    };
    let bots: Vec<_> = Client::new(credentials.clone())
        .devices()?
        .into_iter()
        .filter(|d| d.device_type.eq_ignore_ascii_case("bot"))
        .collect();
    anyhow::ensure!(
        !bots.is_empty(),
        "hittar ingen Bot på kontot. Boten måste vara kopplad till en SwitchBot-hubb och ha molntjänst på"
    );
    for (i, bot) in bots.iter().enumerate() {
        println!("{}. {} ({})", i + 1, bot.device_name, bot.device_id);
    }
    let choice = if bots.len() == 1 {
        0
    } else {
        line("Vilken Bot sitter på datorn? ")?
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .context("skriv numret på Boten")?
    };
    let device_id = bots
        .get(choice)
        .context("den Boten finns inte i listan")?
        .device_id
        .clone();
    Ok(Config {
        credentials,
        device_id,
    })
}

fn line(prompt: &str) -> Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut text = String::new();
    io::stdin().lock().read_line(&mut text)?;
    Ok(text.trim().to_string())
}
