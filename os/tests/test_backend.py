import json
import subprocess
import threading
import time

import pytest

from vrcu_start import backend as module
from vrcu_start.backend import Backend, BackendError, Host, Press, parse_wifi_list


def test_wifi_list_handles_colons_duplicates_and_hidden_networks():
    output = " :Kaf\u00e9\\: 5G:40:WPA2\n :Hemma:50:WPA2 WPA3\n*:Hemma:30:WPA2\n : :9:\n ::99:WPA2\n"
    output += " :\u00d6ppet:70:\n"
    networks = parse_wifi_list(output)
    assert [(w.ssid, w.signal, w.active) for w in networks] == [
        ("Hemma", 30, True), ("\u00d6ppet", 70, False), ("Kaf\u00e9: 5G", 40, False), (" ", 9, False)]
    assert networks[1].is_open


@pytest.fixture
def commands(monkeypatch):
    """Record every command and answer with a chosen exit code."""
    calls = []
    answer = {"code": 0, "stdout": "yes", "stderr": ""}

    def run(args, **kwargs):
        calls.append((args, kwargs))
        if isinstance(answer["code"], Exception):
            raise answer["code"]
        return subprocess.CompletedProcess(args, answer["code"], answer["stdout"], answer["stderr"])

    monkeypatch.setattr(module.subprocess, "run", run)
    return calls, answer


@pytest.fixture
def program(tmp_path, monkeypatch):
    """Put a shell script on the PATH in place of a real command."""
    def install(name, script):
        path = tmp_path / name
        path.write_text("#!/bin/sh\n" + script)
        path.chmod(0o755)
    monkeypatch.setenv("PATH", f"{tmp_path}:/usr/bin:/bin")
    return install


@pytest.mark.parametrize("code, host", [
    (0, Host.ANSWERS), (1, Host.OFF), (3, Host.UNREACHABLE), (4, Host.UNKNOWN),
    (10, Host.NOT_PAIRED), (77, Host.UNKNOWN),
])
def test_only_exit_code_1_means_off(program, tmp_path, code, host):
    program("vrcu-power", f'[ "$*" = check ] && exit {code}\nexit 0\n')
    assert Backend(tmp_path).check_host() is host


def test_the_reason_from_the_check_is_kept(program, tmp_path):
    program("vrcu-power", 'echo varning >&2; echo "Byt nätverk." >&2; exit 3\n')
    backend = Backend(tmp_path)
    assert backend.check_host() is Host.UNREACHABLE
    assert backend.check_reason == "Byt nätverk."


def test_a_missing_command_does_not_mean_off(tmp_path, monkeypatch):
    monkeypatch.setenv("PATH", str(tmp_path))
    assert Backend(tmp_path).check_host() is Host.UNKNOWN


def test_a_stopped_check_ends_at_once_and_does_not_mean_off(program, tmp_path):
    program("vrcu-power", "exec sleep 30\n")
    backend, answers = Backend(tmp_path), []
    thread = threading.Thread(target=lambda: answers.append(backend.check_host()))
    thread.start()
    while backend.checking is None:
        time.sleep(0.01)
    backend.stop_check()
    thread.join(timeout=5)
    assert answers == [Host.UNKNOWN]


def test_pairing_sends_the_server_only_when_given(commands, tmp_path):
    Backend(tmp_path).pair("0123456789", "")
    Backend(tmp_path).pair("0123456789", "server.example:1")
    assert [args[2:] for args, _ in commands[0]] == [
        ["--pin", "0123456789"], ["--pin", "0123456789", "--server", "server.example:1"]]


@pytest.mark.parametrize("code, outcome", [
    (0, Press.OK), (2, Press.NOT_CONFIGURED), (5, Press.REFUSED), (10, Press.NOT_PAIRED),
    (1, Press.FAILED), (101, Press.FAILED),
])
def test_press_exit_codes(commands, tmp_path, monkeypatch, code, outcome):
    monkeypatch.setattr(Backend, "_wait_for_clock", lambda self: None)
    commands[1].update(code=code, stderr="varning\nskäl\n")
    result = Backend(tmp_path).press_power()
    assert (result.outcome, result.message) == (outcome, "skäl")
    assert commands[0][-1][0] == ["vrcu-power", "press"]
    Backend(tmp_path).press_power(assume_off=True)
    assert commands[0][-1][0] == ["vrcu-power", "press", "--assume-off"]


def test_secrets_never_become_arguments(commands, tmp_path):
    calls, answer = commands
    answer["stdout"] = "{}"
    backend = Backend(tmp_path)
    backend.login("hemligt-1")
    backend.create_login("hemligt-1")
    backend.wifi_connect(module.Wifi("Hemma", 1, "WPA2"), "hemligt-1")
    backend.configure_switchbot("hemligt-1", "hemligt-1", "id")
    answer["stdout"] = '[{"device_id": "A1", "device_name": "Start", "device_type": "Bot"}]'
    assert backend.bots("hemligt-1", "hemligt-1") == [("A1", "Start")]
    assert len(calls) == 5
    for args, kwargs in calls:
        assert "hemligt" not in " ".join(args)
        assert "hemligt-1" in kwargs["input"]


def test_helper_error_text_reaches_the_user(commands, tmp_path):
    commands[1].update(code=1, stdout=json.dumps({"error": "Fel lösenord."}))
    with pytest.raises(BackendError, match="Fel lösenord"):
        Backend(tmp_path).login("x")


def test_settings_survive_a_new_backend_and_a_broken_file(tmp_path):
    Backend(tmp_path).save_setting("last_mode", "direct")
    assert Backend(tmp_path).setting("last_mode") == "direct"
    Backend(tmp_path)._settings_file.write_text("{trasig")
    assert Backend(tmp_path).setting("last_mode") == ""


def test_client_runs_with_encrypted_storage_and_reports_its_last_line(tmp_path, monkeypatch):
    program = tmp_path / "vrcu-client"
    program.write_text('#!/bin/sh\necho "$@"\necho "$XDG_CONFIG_HOME" >&2\nexit 7\n')
    program.chmod(0o755)
    monkeypatch.setenv("PATH", f"{tmp_path}:/usr/bin:/bin")
    assert Backend(tmp_path / "u").run_client("vr") == (7, str(tmp_path / "u" / "config"))
    assert (tmp_path / "u/state/vrcu-client.log").read_text().startswith("--mode vr\n")


def test_a_setting_that_cannot_be_saved_does_not_stop_the_user(tmp_path):
    (tmp_path / "config").write_text("a file where a folder should be")
    Backend(tmp_path).save_setting("last_mode", "vr")


def test_an_account_without_bots_is_explained(commands, tmp_path):
    commands[1]["stdout"] = "[]"
    with pytest.raises(BackendError, match="ingen Bot"):
        Backend(tmp_path).bots("t", "s")


def test_the_latest_client_lines_are_available_while_it_runs(tmp_path):
    backend = Backend(tmp_path)
    assert backend.client_lines() == ""
    backend._client_log.parent.mkdir(parents=True)
    backend._client_log.write_text("ett\ntvå\ntre\n")
    assert backend.client_lines(2) == "två\ntre"
