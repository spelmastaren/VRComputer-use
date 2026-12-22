"""The order of the startup screens, without any graphics or system calls.

login -> network -> mode -> check host -> (start it) -> connect

Every method returns the next Screen. Slow methods (check, start_host, connect)
block, so the UI calls them from a worker thread.
"""

from __future__ import annotations

import time
from enum import Enum

from .backend import Host, Press

BOOT_WAIT_SECONDS = 180
RETRY_PAUSE_SECONDS = 2


class Screen(Enum):
    CREATE_LOGIN = "create_login"
    LOGIN = "login"
    TEMPORARY = "temporary"
    NETWORK = "network"
    MODE = "mode"
    PAIR = "pair"
    CHECKING = "checking"
    HOST_OFF = "host_off"
    HOST_UNREACHABLE = "host_unreachable"
    HOST_UNKNOWN = "host_unknown"
    SWITCHBOT_SETUP = "switchbot_setup"
    STARTING = "starting"
    HOST_SILENT = "host_silent"
    CONNECTING = "connecting"
    FAILED = "failed"


class Mode(Enum):
    VR = "vr"
    DIRECT = "direct"


class Flow:
    def __init__(self, backend, clock=time.monotonic, sleep=time.sleep):
        self.backend = backend
        self.clock = clock
        self.sleep = sleep
        self.mode: Mode | None = None
        self.error = ""
        self.attempt = 0

    # Login

    def begin(self) -> Screen:
        state = self.backend.storage_state()
        return {
            "none": Screen.CREATE_LOGIN,
            "locked": Screen.LOGIN,
            "unlocked": Screen.NETWORK,
        }.get(state, Screen.TEMPORARY)

    def after_login(self) -> Screen:
        return self.network_or_mode()

    # Network

    def network_or_mode(self) -> Screen:
        """Skip the wifi screen when a cable or a saved network already works."""
        return Screen.MODE if self.backend.online() else Screen.NETWORK

    # Mode and host

    def choose_mode(self, mode: Mode) -> Screen:
        self.mode = mode
        self.backend.save_setting("last_mode", mode.value)
        return Screen.CHECKING

    def check(self) -> Screen:
        self.error = ""
        return {
            Host.ANSWERS: Screen.CONNECTING,
            Host.OFF: Screen.HOST_OFF,
            Host.UNREACHABLE: Screen.HOST_UNREACHABLE,
            Host.NOT_PAIRED: Screen.PAIR,
        }.get(self.backend.check_host(), Screen.HOST_UNKNOWN)

    def start_host(self, assume_off: bool = False) -> Screen:
        """Press the Bot once. Only ever called from a button the user chose.

        assume_off means the user has confirmed that the PC is off. It is needed when
        the check cannot tell, which is normal when the host is on another network.

        The host is checked again first: it may have come up while the user was
        reading, and a press on a running PC can shut it down.
        """
        attempt = self.attempt
        screen = self.check()
        if attempt != self.attempt:
            return Screen.MODE
        unsure = screen is Screen.HOST_UNKNOWN
        if screen is not Screen.HOST_OFF and not (unsure and assume_off):
            return screen
        result = self.backend.press_power(assume_off=unsure)
        if result.outcome is Press.NOT_CONFIGURED:
            return Screen.SWITCHBOT_SETUP
        if result.outcome is Press.NOT_PAIRED:
            return Screen.PAIR
        if result.outcome is Press.FAILED:
            self.error = result.message
            return Screen.FAILED
        # REFUSED means the PC answers or was started moments ago: just wait.
        # Unless the check has become unsure since, which only the user can settle.
        if result.outcome is Press.REFUSED and not assume_off:
            if self.check() is Screen.HOST_UNKNOWN:
                return Screen.HOST_UNKNOWN
        return self.wait_for_host(attempt)

    def wait_for_host(self, attempt: int | None = None) -> Screen:
        """Retry the connection. Never presses.

        A PC that is starting can look unreachable for a while, so only a real
        answer, a removed pairing or the time limit ends the wait.
        """
        attempt = self.attempt if attempt is None else attempt
        deadline = self.clock() + BOOT_WAIT_SECONDS
        while attempt == self.attempt:
            answer = self.backend.check_host()
            if attempt != self.attempt:
                break
            if answer is Host.ANSWERS:
                return Screen.CONNECTING
            if answer is Host.NOT_PAIRED:
                return Screen.PAIR
            if self.clock() >= deadline:
                unreachable = answer is Host.UNREACHABLE
                return Screen.HOST_UNREACHABLE if unreachable else Screen.HOST_SILENT
            self.sleep(RETRY_PAUSE_SECONDS)
        return Screen.MODE

    def cancel(self) -> None:
        """Stop the running start or wait. A new one is not affected."""
        self.attempt += 1
        self.backend.stop_check()

    def connect(self) -> Screen:
        code, message = self.backend.run_client(self.mode.value)
        if code == 0:
            return Screen.MODE
        if code == Host.NOT_PAIRED.value:
            return Screen.PAIR
        self.error = message or f"Anslutningen avslutades med felkod {code}."
        return Screen.FAILED
