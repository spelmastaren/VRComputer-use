"""Everything the startup flow asks the system to do.

Secrets go to other programs through stdin, never as arguments, because
arguments are visible in the process list.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import threading
import time
from dataclasses import dataclass
from enum import Enum
from pathlib import Path

HELPER = ["sudo", "-n", "/usr/local/bin/vrcu-helper"]
USER_DATA = Path("/var/lib/vrcu/data/user")
PLACEHOLDER_MARK = Path("/usr/lib/vrcu/PLACEHOLDER")


class BackendError(Exception):
    """A failure with a text that can be shown to the user."""


class Host(Enum):
    """Exit codes of `vrcu-power check`. The client knows which host is paired."""

    ANSWERS = 0
    OFF = 1
    UNREACHABLE = 3  # on, but no connection can be made
    UNKNOWN = 4
    NOT_PAIRED = 10


class Press(Enum):
    """Exit codes of `vrcu-power press`; anything else is FAILED."""

    OK = 0
    NOT_CONFIGURED = 2
    REFUSED = 5
    NOT_PAIRED = 10
    FAILED = -1


@dataclass
class PressResult:
    outcome: Press
    message: str = ""


def last_line(text: str, otherwise: str) -> str:
    lines = text.strip().splitlines()
    return lines[-1] if lines else otherwise


@dataclass
class Wifi:
    ssid: str
    signal: int
    security: str
    active: bool = False

    @property
    def is_open(self) -> bool:
        return not self.security

    @property
    def is_enterprise(self) -> bool:
        return "802.1X" in self.security


def split_terse(line: str) -> list[str]:
    """Split a line of `nmcli -t` output, where ':' and '\\' are escaped."""
    fields, current, escaped = [], "", False
    for char in line:
        if escaped:
            current += char
            escaped = False
        elif char == "\\":
            escaped = True
        elif char == ":":
            fields.append(current)
            current = ""
        else:
            current += char
    fields.append(current)
    return fields


def parse_wifi_list(output: str) -> list[Wifi]:
    """One entry per network name, strongest first. Hidden networks are left out."""
    best: dict[str, Wifi] = {}
    for line in output.splitlines():
        fields = split_terse(line)
        if len(fields) != 4 or not fields[1]:
            continue
        active, ssid, signal, security = fields
        wifi = Wifi(ssid, int(signal or 0), "" if security == "--" else security, active == "*")
        known = best.get(ssid)
        if known is None or (wifi.active, wifi.signal) > (known.active, known.signal):
            best[ssid] = wifi
    return sorted(best.values(), key=lambda w: (not w.active, -w.signal, w.ssid))


class Backend:
    def __init__(self, user_data: Path = USER_DATA):
        self.user_data = user_data
        self.checking: subprocess.Popen | None = None
        self.check_reason = ""  # what the last check said, in Swedish
        # vrcu-power and vrcu-client share one key and must not run at once.
        self.key_in_use = threading.Lock()

    @property
    def is_placeholder(self) -> bool:
        return PLACEHOLDER_MARK.exists()

    def _helper(self, *args: str, stdin: str = "", timeout: int = 120) -> dict:
        try:
            done = subprocess.run(
                [*HELPER, *args], input=stdin, capture_output=True, text=True, timeout=timeout
            )
        except subprocess.TimeoutExpired as error:
            raise BackendError("Det tog för lång tid. Försök igen.") from error
        try:
            answer = json.loads(done.stdout)
        except ValueError:
            answer = {}
        if done.returncode != 0:
            raise BackendError(answer.get("error") or "Något gick fel i systemet.")
        return answer

    # Login and storage

    def storage_state(self) -> str:
        return self._helper("status")["state"]

    def create_login(self, password: str, replace: bool = False) -> None:
        self._helper("replace" if replace else "create", stdin=password)

    def login(self, password: str) -> None:
        self._helper("unlock", stdin=password)

    def use_temporary(self) -> None:
        self._helper("temporary")

    # Network

    def online(self, wait: int = 8) -> bool:
        """True once NetworkManager has a connection that reaches a network."""
        done = subprocess.run(
            ["nm-online", "-q", "-t", str(wait)], stdin=subprocess.DEVNULL, check=False
        )
        return done.returncode == 0

    def has_wifi(self) -> bool:
        out = subprocess.run(
            ["nmcli", "-t", "-f", "TYPE", "device"], capture_output=True, text=True, check=False
        ).stdout
        return "wifi" in out.split()

    def wifi_networks(self) -> list[Wifi]:
        done = subprocess.run(
            ["nmcli", "-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY",
             "device", "wifi", "list", "--rescan", "yes"],
            capture_output=True, text=True, check=False, timeout=30,
        )
        return parse_wifi_list(done.stdout)

    def wifi_connect(self, wifi: Wifi, password: str) -> None:
        request = {"ssid": wifi.ssid, "password": password, "security": wifi.security}
        self._helper("wifi", stdin=json.dumps(request))

    # Settings

    @property
    def _settings_file(self) -> Path:
        return self.user_data / "config" / "vrcu-os" / "settings.json"

    def _settings(self) -> dict:
        try:
            return json.loads(self._settings_file.read_text())
        except (OSError, ValueError):
            return {}

    def setting(self, name: str) -> str:
        return self._settings().get(name, "")

    def save_setting(self, name: str, value: str) -> None:
        """Remember a choice. Only a convenience, so a full disk must not stop the user."""
        settings = self._settings() | {name: value}
        temporary = self._settings_file.with_suffix(".new")
        try:
            self._settings_file.parent.mkdir(parents=True, exist_ok=True)
            temporary.write_text(json.dumps(settings))
            temporary.replace(self._settings_file)
        except OSError as error:
            print(f"Inställningen {name} sparades inte: {error}", file=sys.stderr)

    # Host. The commands belong to client/ and shared/switchbot/.

    def _environment(self) -> dict[str, str]:
        return os.environ | {
            "XDG_CONFIG_HOME": str(self.user_data / "config"),
            "XDG_DATA_HOME": str(self.user_data / "data"),
            "XDG_STATE_HOME": str(self.user_data / "state"),
            # There is no X server, so Moonlight must use Wayland.
            "QT_QPA_PLATFORM": "wayland",
            "SDL_VIDEODRIVER": "wayland",
        }

    def check_host(self) -> Host:
        """Quick when the host is on, up to 25 seconds when it is off."""
        with self.key_in_use:
            self.check_reason = ""
            try:
                self.checking = subprocess.Popen(
                    ["vrcu-power", "check"], env=self._environment(), stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True,
                )
                _, reason = self.checking.communicate(timeout=40)
                self.check_reason = last_line(reason, "")
                return Host(self.checking.returncode)
            except (subprocess.TimeoutExpired, OSError, ValueError):
                # Never guess "off": that would offer to press the power button.
                return Host.UNKNOWN
            finally:
                self.stop_check()
                self.checking = None

    def stop_check(self) -> None:
        """End a running check, so that the next one does not have to wait for it."""
        checking = self.checking
        if checking and checking.poll() is None:
            checking.kill()
            checking.wait()

    def pair(self, code: str, server: str) -> None:
        """Without a server the client looks for the host on the local network."""
        command = ["vrcu-client", "pair", "--pin", code]
        if server:
            command += ["--server", server]
        try:
            done = subprocess.run(
                command, env=self._environment(),
                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60, check=False,
            )
        except (subprocess.TimeoutExpired, OSError) as error:
            raise BackendError("Datorn svarade inte. Försök igen.") from error
        if done.returncode != 0:
            raise BackendError(last_line(done.stderr, "Koden godkändes inte."))

    def _wait_for_clock(self, limit: int = 15) -> None:
        """SwitchBot rejects requests signed with a wrong time."""
        for _ in range(limit):
            out = subprocess.run(
                ["timedatectl", "show", "-p", "NTPSynchronized", "--value"],
                capture_output=True, text=True, check=False,
            ).stdout.strip()
            if out == "yes":
                return
            time.sleep(1)

    def press_power(self, assume_off: bool = False) -> PressResult:
        self._wait_for_clock()
        try:
            with self.key_in_use:
                done = subprocess.run(
                    ["vrcu-power", "press", *(["--assume-off"] if assume_off else [])],
                    env=self._environment(), stdin=subprocess.DEVNULL,
                    capture_output=True, text=True, timeout=70, check=False,
                )
        except subprocess.TimeoutExpired:
            return PressResult(Press.FAILED, (
                "SwitchBot svarade inte i tid. Knappen kan ändå ha tryckts, "
                "så titta på datorn innan du försöker igen."))
        except OSError as error:
            return PressResult(Press.FAILED, str(error))
        message = last_line(done.stderr, "SwitchBot kunde inte nås.")
        try:
            return PressResult(Press(done.returncode), message)
        except ValueError:
            return PressResult(Press.FAILED, message)

    def bots(self, token: str, secret: str) -> list[tuple[str, str]]:
        """The user's Bots as (id, name)."""
        request = json.dumps({"token": token, "secret": secret})
        try:
            done = subprocess.run(
                ["vrcu-power", "bots"], env=self._environment(), input=request,
                capture_output=True, text=True, timeout=40, check=False,
            )
        except subprocess.TimeoutExpired as error:
            raise BackendError("SwitchBot svarade inte. Försök igen.") from error
        if done.returncode != 0:
            raise BackendError(last_line(done.stderr, "SwitchBot kunde inte nås."))
        found = json.loads(done.stdout)
        if not found:
            raise BackendError("Det finns ingen Bot på det här SwitchBot-kontot.")
        return [(bot["device_id"], bot["device_name"]) for bot in found]

    def configure_switchbot(self, token: str, secret: str, device_id: str) -> None:
        request = json.dumps({"token": token, "secret": secret, "device_id": device_id})
        done = subprocess.run(
            ["vrcu-power", "configure"], env=self._environment(), input=request,
            capture_output=True, text=True, timeout=30, check=False,
        )
        if done.returncode != 0:
            raise BackendError(last_line(done.stderr, "Uppgifterna kunde inte sparas."))

    @property
    def _client_log(self) -> Path:
        return self.user_data / "state" / "vrcu-client.log"

    def client_lines(self, count: int = 5) -> str:
        """The latest the client has to say while it runs."""
        try:
            lines = self._client_log.read_text(errors="replace").strip().splitlines()
        except OSError:
            return ""
        return "\n".join(lines[-count:])

    def run_client(self, mode: str) -> tuple[int, str]:
        log = self._client_log
        log.parent.mkdir(parents=True, exist_ok=True)
        try:
            with log.open("w") as output, self.key_in_use:
                code = subprocess.run(
                    ["vrcu-client", "--mode", mode], env=self._environment(),
                    stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT, check=False,
                ).returncode
        except OSError as error:
            return 127, str(error)
        finally:
            return code, last_line(log.read_text(errors="replace"), "")

    # Power of this computer

    def power_off(self) -> None:
        subprocess.run(["systemctl", "poweroff"], check=False)

    def restart(self) -> None:
        subprocess.run(["systemctl", "reboot"], check=False)
