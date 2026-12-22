import pytest

from vrcu_start.backend import Host, Press, PressResult
from vrcu_start.flow import BOOT_WAIT_SECONDS, Flow, Mode, Screen


class Fake:
    """A host that answers `answers` in turn and then repeats the last one."""

    def __init__(self, *answers, press=Press.OK, storage="locked", online=True, client=(0, "")):
        self.answers = list(answers)
        self.press = press
        self.presses = 0
        self.storage = storage
        self.is_online = online
        self.client = client
        self.settings = {}
        self.modes = []
        self.on_check = lambda: None

    def storage_state(self):
        return self.storage

    def online(self):
        return self.is_online

    def setting(self, name):
        return self.settings.get(name, "")

    def save_setting(self, name, value):
        self.settings[name] = value

    def check_host(self):
        self.on_check()
        return self.answers.pop(0) if len(self.answers) > 1 else self.answers[0]

    def stop_check(self):
        self.stopped = True

    def press_power(self, assume_off=False):
        self.presses += 1
        self.assumed = assume_off
        return PressResult(self.press, "fel")

    def run_client(self, mode):
        self.modes.append(mode)
        return self.client


def flow_for(backend):
    now = [0.0]

    def sleep(seconds):
        now[0] += seconds

    flow = Flow(backend, clock=lambda: now[0], sleep=sleep)
    flow.now = now
    return flow


@pytest.mark.parametrize("state, screen", [
    ("none", Screen.CREATE_LOGIN), ("locked", Screen.LOGIN),
    ("unlocked", Screen.NETWORK), ("unsupported", Screen.TEMPORARY),
])
def test_first_screen_follows_storage(state, screen):
    assert flow_for(Fake(Host.OFF, storage=state)).begin() is screen


def test_wifi_screen_is_skipped_when_already_online():
    assert flow_for(Fake(Host.OFF)).after_login() is Screen.MODE
    assert flow_for(Fake(Host.OFF, online=False)).after_login() is Screen.NETWORK


@pytest.mark.parametrize("answer, screen", [
    (Host.ANSWERS, Screen.CONNECTING), (Host.OFF, Screen.HOST_OFF),
    (Host.UNREACHABLE, Screen.HOST_UNREACHABLE), (Host.UNKNOWN, Screen.HOST_UNKNOWN),
    (Host.NOT_PAIRED, Screen.PAIR),
])
def test_check_never_presses(answer, screen):
    backend = Fake(answer)
    assert flow_for(backend).check() is screen
    assert backend.presses == 0


@pytest.mark.parametrize("answer", [a for a in Host if a is not Host.OFF])
def test_start_does_not_press_unless_the_host_is_off(answer):
    backend = Fake(answer)
    flow_for(backend).start_host()
    assert backend.presses == 0


def test_start_presses_once_and_connects_when_the_host_is_up():
    backend = Fake(Host.OFF, Host.OFF, Host.UNKNOWN, Host.UNREACHABLE, Host.ANSWERS)
    assert flow_for(backend).start_host() is Screen.CONNECTING
    assert backend.presses == 1


def test_unsure_host_is_pressed_only_after_the_user_confirms():
    backend = Fake(Host.UNKNOWN, Host.UNKNOWN, Host.ANSWERS)
    assert flow_for(backend).start_host() is Screen.HOST_UNKNOWN
    assert backend.presses == 0
    assert flow_for(backend).start_host(assume_off=True) is Screen.CONNECTING
    assert (backend.presses, backend.assumed) == (1, True)


@pytest.mark.parametrize("answer", [Host.ANSWERS, Host.UNREACHABLE, Host.NOT_PAIRED])
def test_confirming_never_presses_a_host_that_is_on(answer):
    backend = Fake(answer)
    flow_for(backend).start_host(assume_off=True)
    assert backend.presses == 0


def test_a_press_refused_because_nobody_can_tell_asks_the_user():
    backend = Fake(Host.OFF, Host.UNKNOWN, press=Press.REFUSED)
    assert flow_for(backend).start_host() is Screen.HOST_UNKNOWN


def test_start_gives_up_after_the_limit_with_one_press():
    backend = Fake(Host.OFF)
    flow = flow_for(backend)
    assert flow.start_host() is Screen.HOST_SILENT
    assert flow.now[0] >= BOOT_WAIT_SECONDS
    assert backend.presses == 1


def test_a_refused_press_waits_for_the_host():
    backend = Fake(Host.OFF, Host.ANSWERS, press=Press.REFUSED)
    assert flow_for(backend).start_host() is Screen.CONNECTING


@pytest.mark.parametrize("press, screen", [
    (Press.NOT_CONFIGURED, Screen.SWITCHBOT_SETUP), (Press.NOT_PAIRED, Screen.PAIR),
    (Press.FAILED, Screen.FAILED),
])
def test_press_problems(press, screen):
    assert flow_for(Fake(Host.OFF, press=press)).start_host() is screen


@pytest.mark.parametrize("answer, screen", [
    (Host.UNREACHABLE, Screen.HOST_UNREACHABLE), (Host.NOT_PAIRED, Screen.PAIR)])
def test_waiting_ends_with_the_right_explanation(answer, screen):
    assert flow_for(Fake(answer)).wait_for_host() is screen


def test_cancel_during_the_check_prevents_the_press():
    backend = Fake(Host.OFF)
    flow = flow_for(backend)
    backend.on_check = flow.cancel
    assert flow.start_host() is Screen.MODE
    assert backend.presses == 0


def test_cancel_ends_the_wait():
    backend = Fake(Host.OFF)
    flow = flow_for(backend)
    backend.on_check = flow.cancel
    assert flow.wait_for_host() is Screen.MODE
    assert backend.stopped


def test_client_gets_the_mode_and_its_errors_are_shown():
    backend = Fake(Host.ANSWERS)
    flow = flow_for(backend)
    assert flow.choose_mode(Mode.DIRECT) is Screen.CHECKING
    assert flow.connect() is Screen.MODE
    assert backend.modes == ["direct"]
    backend.client = (10, "")
    assert flow.connect() is Screen.PAIR
    backend.client = (1, "trasig")
    assert flow.connect() is Screen.FAILED
    assert flow.error == "trasig"
