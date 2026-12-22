//! Two devices and a real server in one process. `tests/network.py` covers real NATs, changed IP
//! addresses and blocked networks.

use std::{net::Ipv4Addr, path::Path, time::Duration};

use serde_json::json;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
};
use vrcu_link::{pair, Forward, Link, Presence, Proto, Setup, State};
use vrcu_server::{Config, Running};

const WAIT: Duration = Duration::from_secs(20);

async fn server() -> (TempDir, Running) {
    let data = tempfile::tempdir().unwrap();
    let config = Config {
        address: "127.0.0.1".into(),
        bind: Ipv4Addr::LOCALHOST.into(),
        port: 0,
    };
    let server = Running::start(data.path(), config).await.unwrap();
    (data, server)
}

struct Host {
    dir: TempDir,
    link: Link,
}

async fn host(server: &Running) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let setup = Setup::parse(&server.setup.encode()).unwrap();
    State::open(dir.path()).unwrap().use_server(Some(setup)).unwrap();
    let link = Link::start(dir.path(), "Speldatorn", true).await.unwrap();
    Host { dir, link }
}

/// The 10-digit code and the address that a user types.
async fn open_pairing(host: &Host) -> (String, String) {
    let shown = host.link.open_pairing(json!({ "token": "abc" })).await;
    assert_eq!((shown.code.len(), &shown.problem), (10, &None));
    (shown.server.unwrap(), shown.code)
}

async fn paired_client(host: &Host) -> (TempDir, Link) {
    let dir = tempfile::tempdir().unwrap();
    let (place, code) = open_pairing(host).await;
    let typed = format!("{} {} {}", &code[..4], &code[4..7], &code[7..]);
    let paired = pair(dir.path(), "Quest 3", &place, &typed).await.unwrap();
    assert_eq!((paired.name.as_str(), &paired.extra), ("Speldatorn", &json!({ "token": "abc" })));
    let link = start(dir.path()).await;
    assert!(link.wait_connected(host.link.id(), WAIT).await, "no connection");
    (dir, link)
}

async fn start(dir: &Path) -> Link {
    Link::start(dir, "Quest 3", false).await.unwrap()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn tcp_echo() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = tcp.split();
                tokio::io::copy(&mut r, &mut w).await.ok();
            });
        }
    });
    port
}

fn to(port: u16, proto: Proto) -> Forward {
    Forward { proto, listen: (Ipv4Addr::LOCALHOST, free_port()).into(), port }
}

async fn echo_over(forward: Forward) -> std::io::Result<Vec<u8>> {
    let mut tcp = TcpStream::connect(forward.listen).await?;
    tcp.write_all(b"hej").await?;
    tcp.shutdown().await?;
    let mut out = vec![];
    tcp.read_to_end(&mut out).await?;
    Ok(out)
}

#[tokio::test]
async fn tcp_and_udp_reach_exposed_ports_only() {
    let (_data, server) = server().await;
    let host = host(&server).await;
    let (_dir, client) = paired_client(&host).await;

    let port = tcp_echo().await;
    let tcp = to(port, Proto::Tcp);
    client.forward(host.link.id(), tcp).await.unwrap();
    assert!(!matches!(echo_over(tcp).await, Ok(out) if !out.is_empty()), "reached a port that is not exposed");
    host.link.expose(Proto::Tcp, port);
    assert_eq!(echo_over(tcp).await.unwrap(), b"hej");
    host.link.unexpose(Proto::Tcp, port);
    assert!(!matches!(echo_over(tcp).await, Ok(out) if !out.is_empty()), "reached a port after it was closed");

    let service = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = service.local_addr().unwrap().port();
    host.link.expose(Proto::Udp, port);
    let udp = to(port, Proto::Udp);
    client.forward(host.link.id(), udp).await.unwrap();
    // Two programs, and a packet larger than one datagram can hold.
    let (a, b) = (UdpSocket::bind("127.0.0.1:0").await.unwrap(), UdpSocket::bind("127.0.0.1:0").await.unwrap());
    for (socket, size) in [(&a, 1050), (&b, 9000)] {
        let sent = vec![size as u8; size];
        socket.send_to(&sent, udp.listen).await.unwrap();
        let mut buf = vec![0; 65536];
        let (n, from) = tokio::time::timeout(WAIT, service.recv_from(&mut buf)).await.unwrap().unwrap();
        assert_eq!(buf[..n], sent);
        service.send_to(&buf[..n], from).await.unwrap();
        let (n, _) = tokio::time::timeout(WAIT, socket.recv_from(&mut buf)).await.unwrap().unwrap();
        assert_eq!(buf[..n], sent);
    }
}

#[tokio::test]
async fn the_host_reaches_the_headset_for_steamvr() {
    let (_data, server) = server().await;
    let host = host(&server).await;
    let (_dir, headset) = paired_client(&host).await;
    let port = tcp_echo().await;
    headset.expose(Proto::Tcp, port);
    assert!(host.link.wait_connected(headset.id(), WAIT).await);
    let forward = to(port, Proto::Tcp);
    host.link.forward(headset.id(), forward).await.unwrap();
    assert_eq!(echo_over(forward).await.unwrap(), b"hej");
}

#[tokio::test]
async fn pairing_needs_the_right_code_and_an_open_window() {
    let (_data, server) = server().await;
    let host = host(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (place, code) = open_pairing(&host).await;
    let (slot, pin) = code.split_at(4);
    let other = |digits: &str, size: u32| {
        format!("{:0width$}", (digits.parse::<u32>().unwrap() + 1) % size, width = digits.len())
    };
    let wrong_slot = format!("{}{pin}", other(slot, 10_000));
    let error = pair(dir.path(), "x", &place, &wrong_slot).await.unwrap_err();
    assert!(format!("{error:#}").contains("wrong or has expired"), "{error:#}");
    let wrong_pin = format!("{slot}{}", other(pin, 1_000_000));
    for _ in 0..5 {
        let error = pair(dir.path(), "x", &place, &wrong_pin).await.unwrap_err();
        assert!(format!("{error:#}").contains("wrong PIN"), "{error:#}");
    }
    assert!(!host.link.pairing_open(), "still open after 5 wrong codes");
    assert!(pair(dir.path(), "x", &place, &code).await.is_err(), "the right PIN worked after 5 wrong ones");

    let (place, code) = open_pairing(&host).await;
    assert!(host.link.pairing_open());
    host.link.close_pairing().await;
    assert!(pair(dir.path(), "x", &place, &code).await.is_err(), "paired with a closed window");
    assert!(host.link.peers().is_empty());
    assert!(State::open(dir.path()).unwrap().peers.is_empty());
}

#[tokio::test]
async fn an_unpaired_device_gets_nothing() {
    let (_data, server) = server().await;
    let host = host(&server).await;
    let (dir, client) = paired_client(&host).await;
    assert!(host.link.wait_connected(client.id(), WAIT).await);
    assert_eq!(host.link.status()[0].presence, Presence::Online);

    host.link.remove_peer(client.id()).unwrap();
    tokio::time::timeout(WAIT, client.wait_disconnected(host.link.id())).await.unwrap();
    client.stop().await;
    let client = start(dir.path()).await;
    // The connection may open for a moment, but nothing is let through.
    let port = tcp_echo().await;
    host.link.expose(Proto::Tcp, port);
    let tcp = to(port, Proto::Tcp);
    client.forward(host.link.id(), tcp).await.unwrap();
    for _ in 0..3 {
        // A program that cannot get through must be told within seconds, and not hang.
        let out = tokio::time::timeout(Duration::from_secs(8), echo_over(tcp)).await.expect("hangs");
        assert!(!matches!(out, Ok(out) if !out.is_empty()));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let told = async {
        while client.status()[0].problem != Some("not_paired") {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(WAIT, told).await.expect("never told that it is not paired");
    assert!(State::open(host.dir.path()).unwrap().peers.is_empty());
}

#[tokio::test]
async fn presence_never_guesses_and_the_host_can_come_back() {
    let (_data, server) = server().await;
    let host = host(&server).await;
    let id = host.link.id();
    let (_dir, client) = paired_client(&host).await;
    let presence = || client.status()[0].presence;
    assert_eq!(presence(), Presence::Online);

    host.link.stop().await;
    client.wait_disconnected(id).await;
    let offline = async {
        while presence() != Presence::Offline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), offline).await.expect("never offline");

    let link = Link::start(host.dir.path(), "Speldatorn", true).await.unwrap();
    assert!(client.wait_connected(id, WAIT).await, "did not reconnect");
    link.stop().await;
    client.wait_disconnected(id).await;
    server.stop().await;
    // An attempt that began while the server was up may still end with its answer.
    tokio::time::sleep(Duration::from_secs(8)).await;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_ne!(presence(), Presence::Offline, "offline although the server is gone");
    }
}

#[tokio::test]
async fn a_session_does_not_need_the_server_and_survives_a_new_connection() {
    let (_data, server) = server().await;
    let host = host(&server).await;
    let id = host.link.id();
    let (_dir, client) = paired_client(&host).await;
    let port = tcp_echo().await;
    host.link.expose(Proto::Tcp, port);
    let forward = to(port, Proto::Tcp);
    client.forward(id, forward).await.unwrap();
    let mut tcp = TcpStream::connect(forward.listen).await.unwrap();
    let mut say = async |text: &[u8]| {
        tcp.write_all(text).await.unwrap();
        let mut back = vec![0; text.len()];
        tokio::time::timeout(WAIT, tcp.read_exact(&mut back)).await.expect("no answer").unwrap();
        assert_eq!(back, text);
    };
    say(b"before").await;
    server.stop().await;
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
    say(&big[..100_000]).await;
    // The same local TCP connection continues over a new connection between the devices.
    client.drop_connection(id);
    say(b"after").await;
    say(&big[..100_000]).await;
}

#[tokio::test]
async fn headset_and_computer_use_the_host_at_the_same_time() {
    let (_data, server) = server().await;
    let host = host(&server).await;
    let port = tcp_echo().await;
    host.link.expose(Proto::Tcp, port);
    let (_a, headset) = paired_client(&host).await;
    let (_b, computer) = paired_client(&host).await;
    for device in [&headset, &computer, &headset] {
        assert!(device.status()[0].connected);
        let tcp = to(port, Proto::Tcp);
        device.forward(host.link.id(), tcp).await.unwrap();
        assert_eq!(echo_over(tcp).await.unwrap(), b"hej");
    }
}
