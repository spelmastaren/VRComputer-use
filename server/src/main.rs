use std::{env, path::PathBuf};

use anyhow::{bail, Context, Result};
use vrcu_server::{Config, Running};

fn port(name: &str, default: u16) -> Result<u16> {
    match env::var(name) {
        Ok(text) if !text.is_empty() => text.parse().with_context(|| format!("{name} is not a port number")),
        _ => Ok(default),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "warn,vrcu_server=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let address = env::var("VRCU_ADDRESS").unwrap_or_default();
    if address.is_empty() {
        bail!("set VRCU_ADDRESS to this server's domain name or public IP address");
    }
    let data = PathBuf::from(env::var("VRCU_DATA").unwrap_or_else(|_| "data".into()));
    let config = Config {
        address,
        bind: [0, 0, 0, 0].into(),
        relay_port: port("VRCU_RELAY_PORT", 443)?,
        discovery_port: port("VRCU_DISCOVERY_PORT", 7842)?,
        control_port: port("VRCU_CONTROL_PORT", 8443)?,
    };
    let server = Running::start(&data, config).await?;
    // In a file and not in the log, because the code contains the server's secret.
    let file = data.join("setup-code");
    write_private(&file, &server.setup.encode())?;
    println!("Ready at {}. The setup code for the host app is in {}", server.setup.relay_url, file.display());

    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    server.stop().await;
    Ok(())
}

fn write_private(path: &std::path::Path, text: &str) -> Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    writeln!(options.open(path)?, "{text}")?;
    Ok(())
}
