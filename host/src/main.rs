use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::{Parser, Subcommand};
use vrcu_host::admin::{self, Command as Admin};
use vrcu_host::app::{self, data_dirs, Options};
use vrcu_host::platform::Platform;
use vrcu_protocol::CONTROL_PORT;

/// Streams this computer's monitors to VR and takes mouse and keyboard input.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the host in this window
    Run {
        /// Pretend to have two monitors, without video or real input
        #[arg(long)]
        mock: bool,
        /// Where settings and pairings are kept
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long, default_value_t = SocketAddr::from(([0, 0, 0, 0], CONTROL_PORT)))]
        listen: SocketAddr,
        /// Path to sunshine.exe, if it is not in Program Files
        #[arg(long)]
        sunshine: Option<PathBuf>,
        #[arg(long, hide = true)]
        service_data: bool,
    },
    /// Show a PIN for connecting a new device
    Pair {
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Show monitors and devices as JSON
    Status {
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Install as a Windows service, so it works from the login screen
    #[cfg(windows)]
    Install,
    /// Remove the Windows service
    #[cfg(windows)]
    Uninstall,
    #[cfg(windows)]
    #[command(hide = true)]
    Service,
}

fn dirs(chosen: Option<PathBuf>) -> Vec<PathBuf> {
    chosen.map_or_else(|| data_dirs().to_vec(), |dir| vec![dir])
}

fn platform(mock: bool) -> Result<Arc<dyn Platform>> {
    if mock {
        return Ok(Arc::new(vrcu_host::platform::mock::Mock::default()));
    }
    #[cfg(windows)]
    {
        vrcu_host::platform::windows::tie_children_to_this_process()?;
        Ok(Arc::new(vrcu_host::platform::windows::Windows::new()))
    }
    #[cfg(not(windows))]
    anyhow::bail!("the host only runs on Windows; use --mock to try it here")
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Run { mock, data_dir, listen, sunshine, service_data } => {
            let [service_dir, user_dir] = data_dirs();
            let data_dir = data_dir.unwrap_or(if service_data { service_dir } else { user_dir });
            if service_data {
                std::fs::create_dir_all(&data_dir)?;
                let file = std::fs::File::create(data_dir.join("host.log"))?;
                tracing_subscriber::fmt().with_ansi(false).with_writer(Arc::new(file)).init();
            } else {
                let level = if mock { tracing::Level::DEBUG } else { tracing::Level::INFO };
                tracing_subscriber::fmt().with_max_level(level).init();
            }
            let sunshine = if mock { None } else { sunshine.or_else(vrcu_host::sunshine::find_executable) };
            if sunshine.is_none() && !mock {
                tracing::error!("Sunshine is not installed, so there will be no video");
            }
            let platform = platform(mock)?;
            let result =
                tokio::runtime::Runtime::new()?.block_on(app::run(Options { data_dir, listen, sunshine }, platform));
            if let Err(e) = &result {
                tracing::error!("{e:#}");
            }
            result
        }
        Command::Pair { data_dir } => {
            let report = admin::request(&dirs(data_dir), Admin::StartPairing)?;
            println!("PIN: {} (valid for 2 minutes)", report.pin.unwrap_or_default());
            Ok(())
        }
        Command::Status { data_dir } => {
            println!("{}", serde_json::to_string_pretty(&admin::request(&dirs(data_dir), Admin::Status)?)?);
            Ok(())
        }
        #[cfg(windows)]
        Command::Install => {
            let sunshine = vrcu_host::sunshine::find_executable().ok_or_else(|| {
                anyhow::anyhow!("install Sunshine first: https://github.com/LizardByte/Sunshine/releases")
            })?;
            vrcu_host::service::install(&sunshine)
        }
        #[cfg(windows)]
        Command::Uninstall => vrcu_host::service::uninstall(),
        #[cfg(windows)]
        Command::Service => vrcu_host::service::run(),
    }
}
