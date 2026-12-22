//! Runs the host against a stand-in for Sunshine that behaves like it does at
//! startup: it saves its password, logs its displays and opens its port.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use vrcu_host::admin::{request, Command};
use vrcu_host::app::{run, Options};
use vrcu_host::platform::mock::Mock;
use vrcu_host::sunshine::Status;

const STAND_IN: &str = r#"#!/usr/bin/env python3
import json, os, socket, sys, time
conf = dict(line.rstrip("\n").split(" = ", 1) for line in open(sys.argv[1]))
if "--creds" in sys.argv:
    open(conf["credentials_file"], "w").write("{}")
    sys.exit(0)
displays = [{"device_id": "{id%d}" % n, "display_name": "\\\\.\\DISPLAY%d" % n, "info": None} for n in (1, 2)]
with open(conf["log_path"], "w") as log:
    log.write("Info: Currently available display devices:\n" + json.dumps(displays, indent=2) + "\nInfo: more\n")
server = socket.create_server(("127.0.0.1", int(conf["port"])))
crashed = os.path.join(os.path.dirname(conf["log_path"]), "crashed")
if conf["output_name"] == "{id2}" and not os.path.exists(crashed):
    open(crashed, "w").close()
    sys.exit(1)
time.sleep(60)
"#;

#[tokio::test(flavor = "multi_thread")]
async fn starts_one_sunshine_per_monitor_and_restarts_a_crashed_one() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("sunshine");
    std::fs::write(&exe, STAND_IN).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = dir.path().join("data");
    let listen = "127.0.0.1:0".parse().unwrap();
    tokio::spawn(run(Options { data_dir: data.clone(), listen, sunshine: Some(exe) }, Arc::new(Mock::default())));

    let mut report = None;
    for _ in 0..150 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let dirs = [data.clone()];
        report = tokio::task::spawn_blocking(move || request(&dirs, Command::Status)).await.unwrap().ok();
        let running = |r: &vrcu_host::admin::Report| {
            r.monitors.len() == 2 && r.monitors.iter().all(|m| m.video == Status::Running)
        };
        if report.as_ref().is_some_and(running) {
            break;
        }
    }
    let report = report.expect("the host did not start");
    assert!(report.monitors.iter().all(|m| m.video == Status::Running), "{:?}", report.monitors);
    assert!(data.join("sunshine/mock-left/crashed").exists(), "the stand-in should have crashed once");

    for (monitor, display, audio) in [("mock-main", "{id1}", "enabled"), ("mock-left", "{id2}", "disabled")] {
        let conf = std::fs::read_to_string(data.join("sunshine").join(monitor).join("sunshine.conf")).unwrap();
        assert!(conf.contains(&format!("output_name = {display}\n")), "{conf}");
        assert!(conf.contains(&format!("stream_audio = {audio}\n")), "{conf}");
    }
}
