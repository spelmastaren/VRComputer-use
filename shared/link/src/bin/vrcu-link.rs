//! Command line version, for testing and for scripts.

use std::{path::PathBuf, time::Duration};

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncBufReadExt, BufReader};
use vrcu_link::{ffi, iroh::EndpointId, Link, Setup, State};

const HELP: &str = "\
vrcu-link <command> --dir <folder> [--name <name>]

  server <setup code>      on the host: use this server
  server none              on the host: use no server
  host                     run as the host
  discover                 list hosts on this network
  pair <server> <code>     pair with the host that shows this 10-digit code
  pair <id> <pin>          pair with a host from discover
  connect                  connect to the paired hosts
  forget <id>              forget a paired device

host and connect read JSON commands, one per line, and print the answers:
  {\"cmd\":\"status\"}  {\"cmd\":\"open_pairing\"}
  {\"cmd\":\"expose\",\"proto\":\"tcp\",\"port\":47800}
  {\"cmd\":\"forward\",\"peer\":\"<id>\",\"proto\":\"tcp\",\"port\":47800}";

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let mut words = vec![];
    let mut options = std::collections::HashMap::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.strip_prefix("--") {
            Some("help") => {
                println!("{HELP}");
                return Ok(());
            }
            Some(key) => {
                let value = args.next().with_context(|| format!("--{key} needs a value"))?;
                options.insert(key.to_owned(), value);
            }
            None => words.push(arg),
        }
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if words.is_empty() {
        bail!("{HELP}");
    }
    let dir = PathBuf::from(options.get("dir").context("--dir is needed")?);
    let name = options.get("name").map_or("vrcu", String::as_str);
    match words[..] {
        ["server", code] => {
            let setup = (code != "none").then(|| Setup::parse(code)).transpose()?;
            State::open(&dir)?.use_server(setup)?;
        }
        ["discover"] => {
            let found = vrcu_link::discover(&dir, Duration::from_secs(4)).await?;
            println!("{}", serde_json::to_string(&found)?);
        }
        ["pair", place, code] => {
            let paired = vrcu_link::pair(&dir, name, place, code).await?;
            println!("{}", serde_json::to_string(&paired)?);
        }
        ["forget", id] => {
            let id: EndpointId = id.parse().ok().context("not a device id")?;
            let mut state = State::open(&dir)?;
            state.peers.retain(|p| p.id != id);
            state.save()?;
        }
        [mode @ ("host" | "connect")] => {
            let link = Link::start(&dir, name, mode == "host").await?;
            println!("{}", serde_json::json!({ "id": link.id(), "peers": link.peers() }));
            let link = std::sync::Arc::new(link);
            let mut lines = BufReader::new(tokio::io::stdin()).lines();
            while let Some(line) = lines.next_line().await? {
                let link = link.clone();
                println!("{}", tokio::task::spawn_blocking(move || ffi::command(&link, &line)).await?);
            }
            // Input was closed, for example under systemd: keep running.
            std::future::pending::<()>().await;
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}
