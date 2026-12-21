use std::{env, path::PathBuf};

use anyhow::{bail, Context, Result};
use vrcu_server::{write_private, Config, Running};

#[tokio::main]
async fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "error,vrcu_server=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let address = env::var("VRCU_ADDRESS").unwrap_or_default();
    if address.is_empty() {
        bail!("set VRCU_ADDRESS to this server's domain name or public IP address");
    }
    let port = match env::var("VRCU_PORT") {
        Ok(text) if !text.is_empty() => text.parse().context("VRCU_PORT is not a port number")?,
        _ => 7842,
    };
    let data = PathBuf::from(env::var("VRCU_DATA").unwrap_or_else(|_| "data".into()));
    let config = Config { address, bind: [0, 0, 0, 0].into(), port };
    let server = Running::start(&data, config).await?;
    // In a file and not in the log, because the code contains the server's secret.
    let file = data.join("setup-code");
    write_private(&file, &server.setup.encode())?;
    println!(
        "Ready at {} port {} (UDP and TCP). The setup code for the host app is in {}",
        server.setup.address, server.setup.port, file.display()
    );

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
