//! The client against a mock host over real TLS, with a script in place of Moonlight.
#![cfg(unix)]

use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::PrivatePkcs8KeyDer;
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::Message;
use vrcu_client::capture::{Capture, Command, Event};
use vrcu_client::control::{Control, Refused};
use vrcu_client::engine::Input;
use vrcu_client::protocol::{Button, ToHost};
use vrcu_client::session::{self, Exit, Observer, Settings};
use vrcu_client::video::{Choice, Options};
use vrcu_switchbot::host::{HostState, Link, PairedHost};
use vrcu_switchbot::route::{explain_pairing, Route};

const LAYOUT: &str = r#"{"type":"layout","monitors":[
    {"id":"left","name":"L","x":-1920,"y":0,"width":1920,"height":1080,"refresh_hz":60.0,"scale":1.0,"primary":false,"sunshine_port":48989},
    {"id":"main","name":"M","x":0,"y":0,"width":2560,"height":1440,"refresh_hz":144.0,"scale":1.0,"primary":true,"sunshine_port":47989}]}"#;

struct MockHost {
    link: Link,
    cert: String,
    /// Everything the client sent, apart from pings.
    seen: mpsc::UnboundedReceiver<ToHost>,
    /// Text to send to the client. An empty text drops the connection.
    say: mpsc::UnboundedSender<String>,
}

async fn mock_host() -> MockHost {
    mock_host_on(0).await
}

async fn mock_host_on(port: u16) -> MockHost {
    let key = rcgen::generate_simple_self_signed(vec!["mock".into()]).unwrap();
    let der = key.cert.der().clone();
    let cert: String = Sha256::digest(&der)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let private = PrivatePkcs8KeyDer::from(key.signing_key.serialize_der());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![der], private.into())
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let link = Link::Address(listener.local_addr().unwrap().to_string());
    let (seen_tx, seen) = mpsc::unbounded_channel();
    let (say, mut to_say) = mpsc::unbounded_channel::<String>();
    let claimed = cert.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let Ok(tls) = acceptor.accept(stream).await else {
                continue;
            };
            let mut ws = tokio_tungstenite::accept_async(tls).await.unwrap();
            loop {
                let answer = tokio::select! {
                    message = ws.next() => {
                        let Some(Ok(Message::Text(text))) = message else { break };
                        let message: ToHost = serde_json::from_str(&text).unwrap();
                        let answer = match &message {
                            ToHost::Pair { pin, .. } if pin == "123456" => Some(format!(
                                r#"{{"type":"paired","token":"T","cert_sha256":"{claimed}"}}"#)),
                            ToHost::Pair { .. } =>
                                Some(r#"{"type":"error","code":"bad_pin","message":""}"#.into()),
                            ToHost::Hello { token, .. } if token == "T" => Some(LAYOUT.into()),
                            ToHost::Hello { .. } =>
                                Some(r#"{"type":"error","code":"auth_failed","message":""}"#.into()),
                            ToHost::Ping { t } => Some(format!(r#"{{"type":"pong","t":{t}}}"#)),
                            ToHost::SunshinePair { sunshine_port, .. } => Some(format!(
                                r#"{{"type":"sunshine_paired","sunshine_port":{sunshine_port},"ok":true}}"#)),
                            _ => None,
                        };
                        if !matches!(message, ToHost::Ping { .. }) {
                            seen_tx.send(message).unwrap();
                        }
                        answer
                    }
                    text = to_say.recv() => text,
                };
                match answer {
                    Some(text) if text.is_empty() => break,
                    Some(text) => ws.send(Message::text(text)).await.unwrap(),
                    None => {}
                }
            }
        }
    });
    MockHost {
        link,
        cert,
        seen,
        say,
    }
}

impl MockHost {
    fn paired(&self) -> PairedHost {
        PairedHost {
            link: self.link.clone(),
            token: "T".into(),
            cert_sha256: self.cert.clone(),
            sunshine_ports: vec![],
        }
    }

    async fn next(&mut self) -> ToHost {
        timeout(Duration::from_secs(5), self.seen.recv())
            .await
            .expect("no message")
            .unwrap()
    }
}

/// Stands in for the input devices: grabs at once and remembers whether they are grabbed.
struct FakeDevices {
    events: mpsc::UnboundedSender<Event>,
    grabbed: tokio::sync::watch::Receiver<bool>,
}

fn fake_devices() -> (Capture, FakeDevices) {
    let (events_tx, events) = mpsc::unbounded_channel();
    let (commands, command_rx) = std::sync::mpsc::channel();
    let (grabbed_tx, grabbed) = tokio::sync::watch::channel(false);
    let answer = events_tx.clone();
    std::thread::spawn(move || {
        for command in command_rx {
            let now = command == Command::Grab;
            if grabbed_tx.send_replace(now) != now {
                let _ = answer.send(Event::Grabbed(now));
            }
        }
    });
    (
        Capture { events, commands },
        FakeDevices {
            events: events_tx,
            grabbed,
        },
    )
}

impl FakeDevices {
    async fn wait(&mut self, grabbed: bool) {
        timeout(
            Duration::from_secs(5),
            self.grabbed.wait_for(|now| *now == grabbed),
        )
        .await
        .expect("grab did not change")
        .unwrap();
    }

    fn input(&self, input: Input) {
        self.events.send(Event::Input(input)).unwrap();
    }

    fn key(&self, code: u32, down: bool) {
        self.input(Input::Key { code, down });
    }

    fn shortcut(&self, code: u32) {
        for key in [29, 56, 42, code] {
            self.key(key, true);
        }
        for key in [code, 42, 56, 29] {
            self.key(key, false);
        }
    }
}

#[derive(Default)]
struct Reports {
    said: Vec<String>,
    saved: Vec<PairedHost>,
    latencies: u32,
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Reports>>);

impl Observer for Log {
    fn say(&self, text: &str) {
        self.0.lock().unwrap().said.push(text.into());
    }
    fn latency(&self, round_trip: Duration) {
        assert!(round_trip < Duration::from_secs(1));
        self.0.lock().unwrap().latencies += 1;
    }
    fn save(&self, host: &PairedHost) {
        self.0.lock().unwrap().saved.push(host.clone());
    }
}

fn address_route(link: &Link) -> Route {
    Route::open(
        link,
        Path::new("unused"),
        "test",
        &tokio::runtime::Handle::current(),
    )
    .unwrap()
}

fn start(
    host: PairedHost,
    video: Option<Options>,
) -> (
    FakeDevices,
    Log,
    tokio::task::JoinHandle<anyhow::Result<Exit>>,
) {
    let route = Arc::new(address_route(&host.link));
    start_on(route, host, video)
}

fn start_on(
    route: Arc<Route>,
    host: PairedHost,
    video: Option<Options>,
) -> (
    FakeDevices,
    Log,
    tokio::task::JoinHandle<anyhow::Result<Exit>>,
) {
    let (capture, devices) = fake_devices();
    let log = Log::default();
    let observer = log.clone();
    let task = tokio::spawn(async move {
        session::run(
            Settings { host, route, video },
            capture,
            &observer,
            std::future::pending(),
        )
        .await
    });
    (devices, log, task)
}

async fn finish(task: tokio::task::JoinHandle<anyhow::Result<Exit>>) -> Exit {
    timeout(Duration::from_secs(8), task)
        .await
        .expect("did not end")
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn pairs_and_refuses_wrong_code_and_wrong_certificate() {
    let host = mock_host().await;
    let connect = |pinned: Option<String>| {
        let link = host.link.clone();
        async move { Control::connect(address_route(&link).control().await?, pinned.as_deref()).await }
    };
    let (token, cert) = connect(None)
        .await
        .unwrap()
        .pair("123456", "test")
        .await
        .unwrap();
    assert_eq!((token.as_str(), &cert), ("T", &host.cert));

    let error = connect(None)
        .await
        .unwrap()
        .pair("000000", "test")
        .await
        .unwrap_err();
    assert_eq!(error.downcast_ref::<Refused>().unwrap().code, "bad_pin");

    assert!(connect(Some(host.cert.clone())).await.is_ok());
    assert!(connect(Some("00".repeat(32))).await.is_err());
}

#[tokio::test]
async fn vr_mode_controls_the_host_until_released() {
    let mut host = mock_host().await;
    let (mut devices, _, task) = start(host.paired(), None);
    assert!(matches!(
        host.next().await,
        ToHost::Hello { version: 0, .. }
    ));
    devices.wait(true).await;
    // The grab is confirmed through the same queue as input, so this order is certain.
    devices.key(26, true);
    devices.input(Input::Motion { dx: 7.0, dy: -2.0 });
    devices.input(Input::Button {
        code: 0x110,
        down: true,
    });
    assert_eq!(
        host.next().await,
        ToHost::Key {
            scancode: 0x1A,
            down: true
        }
    );
    assert_eq!(host.next().await, ToHost::MouseMoveRel { dx: 7, dy: -2 });
    assert_eq!(
        host.next().await,
        ToHost::MouseButton {
            button: Button::Left,
            down: true
        }
    );

    devices.shortcut(44);
    devices.wait(false).await;
    while host.next().await != ToHost::ReleaseAll {}
    devices.key(30, true);
    devices.key(30, false);
    devices.shortcut(16);
    assert_eq!(finish(task).await, Exit::Quit);
    assert!(
        host.seen.try_recv().is_err(),
        "typed on the host after release"
    );
}

#[tokio::test]
async fn gives_input_back_when_the_connection_drops_and_takes_it_again() {
    let mut host = mock_host().await;
    let (mut devices, log, task) = start(host.paired(), None);
    host.next().await;
    devices.wait(true).await;
    host.say.send(String::new()).unwrap();
    devices.wait(false).await;
    assert!(matches!(host.next().await, ToHost::Hello { .. }));
    devices.wait(true).await;
    let measured = async {
        while log.0.lock().unwrap().latencies == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(5), measured)
        .await
        .expect("no latency measured");
    devices.shortcut(16);
    assert_eq!(finish(task).await, Exit::Quit);
    devices.wait(false).await;
}

#[tokio::test]
async fn unknown_client_must_pair_again() {
    let host = mock_host().await;
    let paired = PairedHost {
        token: "old".into(),
        ..host.paired()
    };
    let (devices, log, task) = start(paired, None);
    assert_eq!(finish(task).await, Exit::NotPaired);
    assert!(log
        .0
        .lock()
        .unwrap()
        .said
        .last()
        .unwrap()
        .contains("parkoppla igen"));
    assert!(!*devices.grabbed.borrow());
}

/// Writes its arguments to a log, and when a stream is told to stop.
fn fake_moonlight(dir: &Path) -> (String, std::path::PathBuf) {
    let (script, log) = (dir.join("moonlight"), dir.join("log"));
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{0}'\n[ \"$1\" = stream ] || exit 0\n\
             trap 'echo stopped \"$2\" >> \"{0}\"; exit 0' TERM\nwhile :; do sleep 0.05; done\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script.display().to_string(), log)
}

async fn wait_for_line(log: &Path, wanted: &str) -> String {
    let (tx, rx) = oneshot::channel();
    let (log, wanted) = (log.to_path_buf(), wanted.to_string());
    tokio::spawn(async move {
        loop {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            if text.contains(&wanted) {
                let _ = tx.send(text);
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    timeout(Duration::from_secs(8), rx)
        .await
        .expect("line never came")
        .unwrap()
}

#[tokio::test]
async fn direct_mode_pairs_moonlight_and_changes_monitor() {
    let dir = tempfile::tempdir().unwrap();
    let (moonlight, moonlight_log) = fake_moonlight(dir.path());
    let mut host = mock_host().await;
    let options = Options {
        moonlight,
        host: String::new(),
        name: "laptop".into(),
        monitors: Choice::Only(vec!["left".into(), "main".into()]),
        bitrate_kbps: None,
        extra: vec![],
    };
    let (mut devices, log, task) = start(host.paired(), Some(options));
    host.next().await;
    devices.wait(true).await;

    // The primary monitor comes first when there is one display.
    let ToHost::SunshinePair {
        sunshine_port,
        pin,
        name,
    } = host.next().await
    else {
        panic!()
    };
    assert_eq!(
        (sunshine_port, pin.len(), name.as_str()),
        (47989, 4, "laptop")
    );
    let lines = wait_for_line(&moonlight_log, "stream 127.0.0.1:47989 Desktop").await;
    assert!(lines.starts_with(&format!("pair 127.0.0.1:47989 --pin {pin}\n")));
    assert!(lines.contains("--resolution 2560x1440 --fps 144"));

    devices.shortcut(106);
    wait_for_line(&moonlight_log, "stopped 127.0.0.1:47989").await;
    wait_for_line(&moonlight_log, "stream 127.0.0.1:48989 Desktop").await;
    let mut moved = false;
    while let Ok(Some(message)) = timeout(Duration::from_millis(200), host.seen.recv()).await {
        moved |= message
            == ToHost::MouseMoveAbs {
                monitor: "left".into(),
                x: 0.5,
                y: 0.5,
            };
    }
    assert!(moved, "the cursor did not follow");

    devices.shortcut(16);
    assert_eq!(finish(task).await, Exit::Quit);
    wait_for_line(&moonlight_log, "stopped 127.0.0.1:48989").await;
    let log = log.0.lock().unwrap();
    assert_eq!(log.saved.last().unwrap().sunshine_ports, [47989, 48989]);
}

/// The whole way from a typed code to a key press on the host, through our own server.
#[test]
fn works_through_the_peer_to_peer_connection() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (server_dir, host_dir, client_dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (_server, mut host, service, paired) = runtime.block_on(async {
        let config = vrcu_server::Config {
            address: "127.0.0.1".into(),
            bind: std::net::Ipv4Addr::LOCALHOST.into(),
            port: 0,
        };
        let server = vrcu_server::Running::start(server_dir.path(), config)
            .await
            .unwrap();
        let setup = vrcu_link::Setup::parse(&server.setup.encode()).unwrap();
        vrcu_link::State::open(host_dir.path())
            .unwrap()
            .use_server(Some(setup))
            .unwrap();
        let host = mock_host_on(vrcu_switchbot::host::CONTROL_PORT).await;
        let service = vrcu_link::Link::start(host_dir.path(), "Datorn", true)
            .await
            .unwrap();
        service.expose(vrcu_link::Proto::Tcp, vrcu_switchbot::host::CONTROL_PORT);

        let extra = serde_json::json!({ "token": "T", "cert_sha256": host.cert });
        let shown = service.open_pairing(extra).await;
        let place = shown.server.unwrap();
        let pin = shown.code[4..].parse::<u32>().unwrap();
        let wrong = format!("{}{:06}", &shown.code[..4], (pin + 1) % 1_000_000);
        let error = vrcu_link::pair(client_dir.path(), "klient", &place, &wrong)
            .await
            .unwrap_err();
        assert!(
            explain_pairing(&error).starts_with("koden är fel"),
            "{error:#}"
        );
        let paired = vrcu_link::pair(client_dir.path(), "klient", &place, &shown.code)
            .await
            .unwrap();
        assert_eq!(paired.extra["token"], "T");
        (server, host, service, paired)
    });

    let link = Link::Peer(paired.id.to_string());
    let route =
        Arc::new(Route::open(&link, client_dir.path(), "klient", runtime.handle()).unwrap());
    assert_eq!(route.check(), HostState::Ready);
    runtime.block_on(async {
        let known = PairedHost {
            link,
            ..host.paired()
        };
        let (mut devices, _, task) = start_on(route.clone(), known, None);
        assert!(matches!(host.next().await, ToHost::Hello { .. }));
        devices.wait(true).await;
        devices.key(26, true);
        assert_eq!(
            host.next().await,
            ToHost::Key {
                scancode: 0x1A,
                down: true
            }
        );
        devices.shortcut(16);
        assert_eq!(finish(task).await, Exit::Quit);
        // The host PC is switched off, while the server is still there.
        service.stop().await;
    });
    let gone = std::time::Instant::now();
    while route.check() == HostState::Ready {
        assert!(gone.elapsed() < Duration::from_secs(35));
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(route.check(), HostState::Off);
}
