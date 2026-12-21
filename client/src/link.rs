//! Opens the way to the host. The rest of the client does not know how the host is reached.

use anyhow::{Context, Result};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use vrcu_switchbot::host::{split_host, Link};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Route {
    pub control: TcpStream,
    /// Where Moonlight finds the Sunshine instances.
    pub video_host: String,
}

pub async fn open(link: &Link) -> Result<Route> {
    match link {
        Link::Address(address) => {
            let (name, port) = split_host(address);
            let control = timeout(CONNECT_TIMEOUT, TcpStream::connect((name.as_str(), port)))
                .await
                .context("datorn svarar inte")?
                .context("kan inte ansluta till datorn")?;
            // Small messages must leave at once.
            control.set_nodelay(true)?;
            // Little room in the kernel's queue: on a slow network, waiting mouse movements should
            // stay with us, where they are joined, and not line up as delay.
            socket2::SockRef::from(&control).set_send_buffer_size(16 * 1024)?;
            Ok(Route {
                control,
                video_host: name,
            })
        }
    }
}
