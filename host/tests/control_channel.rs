//! Runs the whole host with pretend monitors and talks to it like a device.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};
use vrcu_host::admin::{self, Command, Report};
use vrcu_host::app::{run, Options};
use vrcu_host::platform::{mock::Mock, Input};
use vrcu_host::store::sha256_hex;

#[derive(Debug)]
struct AnyCertificate;

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &CertificateDer,
        _: &[CertificateDer],
        _: &ServerName,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

struct Device {
    socket: WebSocketStream<TlsStream<TcpStream>>,
    cert_sha256: String,
}

impl Device {
    async fn open(address: SocketAddr) -> Self {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate))
            .with_no_client_auth();
        let tcp = TcpStream::connect(address).await.unwrap();
        let name = ServerName::try_from("vrcu-host").unwrap();
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await.unwrap();
        let cert_sha256 = sha256_hex(&tls.get_ref().1.peer_certificates().unwrap()[0]);
        let (socket, _) = tokio_tungstenite::client_async("wss://vrcu-host/", tls).await.unwrap();
        Self { socket, cert_sha256 }
    }

    async fn send(&mut self, message: Value) {
        self.socket.send(Message::text(message.to_string())).await.unwrap();
    }

    /// Waits for the next message of this type.
    async fn expect(&mut self, kind: &str) -> Value {
        timeout(Duration::from_secs(5), async {
            loop {
                let message = self.socket.next().await.expect("the host hung up").unwrap();
                if let Message::Text(text) = message {
                    let message: Value = serde_json::from_str(&text).unwrap();
                    if message["type"] == kind {
                        return message;
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no {kind} message"))
    }
}

struct Host {
    address: SocketAddr,
    mock: Mock,
    dir: tempfile::TempDir,
}

impl Host {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mock = Mock::default();
        // Take a free port, then let the host have it.
        let address = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let options = Options { data_dir: dir.path().into(), listen: address, sunshine: None };
        tokio::spawn(run(options, Arc::new(mock.clone())));
        let host = Self { address, mock, dir };
        for _ in 0..100 {
            if host.admin(Command::Status).await.is_ok_and(|r| r.monitors.len() == 2) {
                return host;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the host did not start");
    }

    async fn admin(&self, command: Command) -> anyhow::Result<Report> {
        let dirs = [PathBuf::from(self.dir.path())];
        tokio::task::spawn_blocking(move || admin::request(&dirs, command)).await.unwrap()
    }

    async fn pair(&self, role: &str) -> (Device, String) {
        let pin = self.admin(Command::StartPairing).await.unwrap().pairing.unwrap().code;
        let mut device = Device::open(self.address).await;
        device.send(json!({"type": "pair", "pin": pin, "name": role, "role": role})).await;
        let paired = device.expect("paired").await;
        assert_eq!(paired["cert_sha256"], device.cert_sha256.as_str());
        (device, paired["token"].as_str().unwrap().into())
    }

    /// Waits until this input has been performed.
    async fn performed(&self, input: Input) {
        for _ in 0..100 {
            if self.mock.received.lock().unwrap().contains(&input) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{input:?} was not performed: {:?}", self.mock.received.lock().unwrap());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_then_reconnect_and_control() {
    let host = Host::start().await;
    let (mut device, token) = host.pair("vr").await;
    let layout = device.expect("layout").await;
    assert_eq!(layout["monitors"][1]["x"], -1920);
    assert_ne!(layout["monitors"][0]["sunshine_port"], layout["monitors"][1]["sunshine_port"]);
    assert_eq!(device.expect("input_owner").await["role"], "vr");

    // Losing the connection without a goodbye, as when the wifi changes.
    device.send(json!({"type": "key", "scancode": 0x11, "down": true})).await;
    host.performed(Input::Key { scancode: 0x11, down: true }).await;
    drop(device);
    host.performed(Input::Key { scancode: 0x11, down: false }).await;

    // The same, but the connection stays open and only goes silent.
    let mut silent = Device::open(host.address).await;
    silent.send(json!({"type": "hello", "token": token, "role": "vr", "version": 0})).await;
    silent.send(json!({"type": "key", "scancode": 0x12, "down": true})).await;
    host.performed(Input::Key { scancode: 0x12, down: true }).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    host.performed(Input::Key { scancode: 0x12, down: false }).await;

    let mut device = Device::open(host.address).await;
    device.send(json!({"type": "hello", "token": token, "role": "vr", "version": 0})).await;
    device.expect("layout").await;
    device.send(json!({"type": "mouse_move_abs", "monitor": "mock-left", "x": 0, "y": 0})).await;
    host.performed(Input::MoveTo { x: -1920, y: 200 }).await;
    loop {
        let pointer = device.expect("pointer").await;
        if pointer["monitor"] == "mock-left" {
            break;
        }
    }
    host.mock.set_locked(true);
    while device.expect("pointer").await["locked"] != true {}
    device.send(json!({"type": "ping", "t": 12.5})).await;
    assert_eq!(device.expect("pong").await["t"], 12.5);
    device.send(json!({"type": "steamvr_start"})).await;
    assert_eq!(device.expect("steamvr").await, json!({"type": "steamvr", "state": "starting"}));
    assert_eq!(device.expect("steamvr").await, json!({"type": "steamvr", "state": "ready"}));
    device.send(json!({"type": "nonsense"})).await;
    assert_eq!(device.expect("error").await["code"], "bad_message");
    device.send(json!({"type": "sunshine_pair", "sunshine_port": 22, "pin": "1234", "name": "x"})).await;
    assert_eq!(device.expect("sunshine_paired").await["ok"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_get_only_an_error() {
    let host = Host::start().await;
    for (message, code) in [
        (json!({"type": "hello", "token": "guess", "role": "vr", "version": 0}), "auth_failed"),
        (json!({"type": "hello", "token": "guess", "role": "vr", "version": 9}), "version"),
        (json!({"type": "key", "scancode": 17, "down": true}), "auth_failed"),
        (json!({"type": "pair", "pin": "000000", "name": "x", "role": "vr"}), "pin_expired"),
    ] {
        let mut device = Device::open(host.address).await;
        device.send(message).await;
        let first = device.socket.next().await.unwrap().unwrap().into_text().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&first).unwrap()["code"], code);
        assert!(!matches!(device.socket.next().await, Some(Ok(Message::Text(_)))));
    }
    assert!(host.mock.received.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_computer_takes_over_until_it_is_removed() {
    let host = Host::start().await;
    let (mut headset, _) = host.pair("vr").await;
    headset.expect("input_owner").await;
    let (mut client, token) = host.pair("client").await;
    assert_eq!(headset.expect("input_owner").await["role"], "client");
    client.expect("layout").await;

    let report = host.admin(Command::Status).await.unwrap();
    let id = report.devices.iter().find(|d| d.name == "client").unwrap().id.clone();
    host.admin(Command::RemoveDevice { id }).await.unwrap();
    assert_eq!(client.expect("error").await["code"], "auth_failed");
    assert_eq!(headset.expect("input_owner").await["role"], "vr");

    let mut client = Device::open(host.address).await;
    client.send(json!({"type": "hello", "token": token, "role": "client", "version": 0})).await;
    assert_eq!(client.expect("error").await["code"], "auth_failed");
}

/// The whole way from a new device on another network: the code on the screen,
/// our server, the encrypted connection and the control channel inside it.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_pairs_and_connects_through_our_server() {
    let data = tempfile::tempdir().unwrap();
    let config =
        vrcu_server::Config { address: "127.0.0.1".into(), bind: std::net::Ipv4Addr::LOCALHOST.into(), port: 0 };
    let server = vrcu_server::Running::start(data.path(), config).await.unwrap();
    let host = Host::start().await;
    assert!(host.admin(Command::SetServer { code: Some("nonsense".into()) }).await.is_err());
    let report = host.admin(Command::SetServer { code: Some(server.setup.encode()) }).await.unwrap();
    assert_eq!(report.server.as_deref(), Some("127.0.0.1"));

    let shown = host.admin(Command::StartPairing).await.unwrap().pairing.unwrap();
    assert_eq!((shown.code.len(), &shown.problem), (10, &None));
    let dir = tempfile::tempdir().unwrap();
    let paired = vrcu_link::pair(dir.path(), "Quest 3", &shown.server.unwrap(), &shown.code).await.unwrap();
    assert_eq!(host.admin(Command::Status).await.unwrap().pairing, None, "the code has been used");

    let link = vrcu_link::Link::start(dir.path(), "Quest 3", false).await.unwrap();
    let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let forward = vrcu_link::Forward { proto: vrcu_link::Proto::Tcp, listen: local, port: host.address.port() };
    link.forward(paired.id, forward).await.unwrap();
    assert!(link.wait_connected(paired.id, Duration::from_secs(20)).await);
    let mut device = Device::open(local).await;
    assert_eq!(paired.extra["cert_sha256"], device.cert_sha256.as_str());
    device.send(json!({"type": "hello", "token": paired.extra["token"], "role": "vr", "version": 0})).await;
    assert_eq!(device.expect("layout").await["monitors"].as_array().unwrap().len(), 2);

    let report = host.admin(Command::Status).await.unwrap();
    assert_eq!(report.devices.len(), 1);
    assert!(report.devices[0].connected && report.devices[0].rtt_ms.is_some(), "{:?}", report.devices);
    assert_eq!(report.devices[0].name, "Quest 3");

    let mut tcp = TcpStream::connect(local).await.unwrap();
    tcp.write_all(b"hello, is this TLS?").await.unwrap();
    assert!(timeout(Duration::from_secs(5), tcp.read(&mut [0; 16])).await.unwrap().unwrap() > 0);

    host.admin(Command::RemoveDevice { id: report.devices[0].id.clone() }).await.unwrap();
    timeout(Duration::from_secs(5), link.wait_disconnected(paired.id)).await.unwrap();
    // It keeps calling, but nothing answers behind the forwarded port. A TLS
    // server would answer this with an alert.
    for _ in 0..10 {
        if let Ok(mut tcp) = TcpStream::connect(local).await {
            let _ = tcp.write_all(b"hello, is this TLS?").await;
            let answer = timeout(Duration::from_millis(300), tcp.read(&mut [0; 16])).await;
            assert!(!matches!(answer, Ok(Ok(1..))), "a removed device got back in");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    server.stop().await;
}
