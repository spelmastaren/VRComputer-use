//! Presses against a fake SwitchBot server and counts what reaches it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use vrcu_switchbot::host::HostState;
use vrcu_switchbot::power::{press_once, PressError, PressLog};
use vrcu_switchbot::switchbot::{sign, Client, Credentials, Error};

/// Request line, headers and body.
type Request = (String, Vec<String>, String);

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<Request>>>);

fn credentials() -> Credentials {
    Credentials {
        token: "tok".into(),
        secret: "sec".into(),
    }
}

fn fake_api(status: &'static str, body: &'static str) -> (Client, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Seen::default();
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let (mut headers, mut length) = (Vec::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim().to_string();
                if line.is_empty() {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    length = n.parse().unwrap();
                }
                headers.push(line);
            }
            let mut content = vec![0; length];
            reader.read_exact(&mut content).unwrap();
            log.0.lock().unwrap().push((
                request.trim().to_string(),
                headers,
                String::from_utf8(content).unwrap(),
            ));
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (Client::with_base(&base, credentials()), seen)
}

const OK: &str = r#"{"statusCode":100,"body":{},"message":"success"}"#;

#[test]
fn presses_once_and_then_refuses_while_the_pc_starts() {
    let dir = tempfile::tempdir().unwrap();
    let log = PressLog::at(dir.path().join("state/last"));
    let (client, seen) = fake_api("200 OK", OK);
    press_once(HostState::Off, &log, &client, "ABC123").unwrap();
    assert!(matches!(
        press_once(HostState::Off, &log, &client, "ABC123"),
        Err(PressError::JustPressed { .. })
    ));

    let seen = seen.0.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let (request, headers, body) = &seen[0];
    assert_eq!(request, "POST /v1.1/devices/ABC123/commands HTTP/1.1");
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["command"], "press");
    let header = |name: &str| {
        headers
            .iter()
            .find_map(|h| {
                let (key, value) = h.split_once(": ")?;
                key.eq_ignore_ascii_case(name).then(|| value.to_string())
            })
            .unwrap()
    };
    assert_eq!(header("authorization"), "tok");
    assert_eq!(
        header("sign"),
        sign(&credentials(), &header("t"), &header("nonce"))
    );
}

#[test]
fn never_presses_unless_the_pc_looks_off() {
    let dir = tempfile::tempdir().unwrap();
    let log = PressLog::at(dir.path().join("last"));
    let (client, seen) = fake_api("200 OK", OK);
    for state in [
        HostState::Ready,
        HostState::OnWithoutApp,
        HostState::OnButUnreachable("x".into()),
        HostState::NotPaired,
        HostState::Unknown("x".into()),
    ] {
        assert!(matches!(
            press_once(state, &log, &client, "ABC123"),
            Err(PressError::NotOff(_))
        ));
    }
    assert!(seen.0.lock().unwrap().is_empty());
}

#[test]
fn rejected_press_may_be_tried_again_but_uncertain_may_not() {
    let dir = tempfile::tempdir().unwrap();
    let log = PressLog::at(dir.path().join("last"));
    let (offline, _) = fake_api("200 OK", r#"{"statusCode":161,"body":{},"message":""}"#);
    for _ in 0..2 {
        assert!(matches!(
            press_once(HostState::Off, &log, &offline, "ABC123"),
            Err(PressError::SwitchBot(Error::Rejected(_)))
        ));
    }
    let (broken, seen) = fake_api("502 Bad Gateway", "");
    assert!(matches!(
        press_once(HostState::Off, &log, &broken, "ABC123"),
        Err(PressError::SwitchBot(Error::Uncertain(_)))
    ));
    assert!(matches!(
        press_once(HostState::Off, &log, &broken, "ABC123"),
        Err(PressError::JustPressed { .. })
    ));
    assert_eq!(seen.0.lock().unwrap().len(), 1);
}

#[test]
fn lists_devices() {
    let (client, _) = fake_api(
        "200 OK",
        r#"{"statusCode":100,"message":"","body":{"deviceList":[
            {"deviceId":"A1","deviceName":"Datorn","deviceType":"Bot","hubDeviceId":"B2"}],
            "infraredRemoteList":[]}}"#,
    );
    let devices = client.devices().unwrap();
    assert_eq!(
        (
            devices[0].device_id.as_str(),
            devices[0].device_type.as_str()
        ),
        ("A1", "Bot")
    );
}
