"""Show every startup screen with made-up data and save a picture of each.

    os/tests/screens.sh <folder>
"""
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent.parent / "app"))

from gi.repository import GLib  # noqa: E402

from vrcu_start import ui  # noqa: E402
from vrcu_start.backend import Backend, Wifi  # noqa: E402
from vrcu_start.flow import Flow, Mode, Screen  # noqa: E402

folder = Path(sys.argv[1])
NETWORKS = [Wifi("Hemma", 82, "WPA2 WPA3"), Wifi("Grannens wifi med ett långt namn", 47, "WPA2"),
            Wifi("Gäst", 40, "")]


class Demo(Backend):
    is_placeholder = "--placeholder" in sys.argv

    def storage_state(self):
        return "none"

    def has_wifi(self):
        return True

    def wifi_networks(self):
        return NETWORKS

    def client_lines(self):
        return "Ansluten till SPELDATORN.\nSvarstid för styrningen: 4 ms"

    def setting(self, name):
        return ""


class Still(Flow):
    """Keep the slow screens as they are."""

    def check(self):
        GLib.usleep(10**9)

    start_host = connect = check


windows = []
original = ui.Window


def window(app, backend):
    windows.append(original(app, backend, Still(backend)))
    return windows[0]


ui.Window = window
special = [
    ("confirm_off", lambda w: w._show_confirm_off()),
    ("bots", lambda w: w._show_bots(["t", "s"], [("1", "Speldatorn"), ("2", "Lampan")])),
    ("forgotten", lambda w: w._show_forgotten()),
    ("wifi_password", lambda w: w._show_wifi_password(NETWORKS[0])),
    ("login_error", lambda w: (w._show_login(), w.show_error("Fel lösenord."))),
]
queue = [(s.value, lambda w, s=s: w.show_screen(s)) for s in Screen] + special


def show_next():
    if not queue:
        windows[0].get_application().quit()
        return GLib.SOURCE_REMOVE
    name, action = queue.pop(0)
    windows[0].flow.mode = Mode.VR
    windows[0].flow.error = "SwitchBot kunde inte nås."
    action(windows[0])
    GLib.timeout_add(500, picture, name)
    return GLib.SOURCE_REMOVE


def picture(name):
    subprocess.run(["grim", str(folder / f"{name}.png")], check=True)
    show_next()
    return GLib.SOURCE_REMOVE


GLib.timeout_add(1500, show_next)
sys.exit(ui.main(Demo()))
