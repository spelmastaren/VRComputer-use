"""The startup screens. Every screen can be used with only a keyboard."""

from __future__ import annotations

import threading

import gi

gi.require_version("Gdk", "4.0")
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, GLib, Gtk, Pango  # noqa: E402

from .backend import BackendError, Wifi  # noqa: E402
from .flow import Flow, Mode, Screen  # noqa: E402

STEPS = ["Logga in", "Nätverk", "Läge", "Datorn", "Anslut"]
STEP_OF = {
    Screen.CREATE_LOGIN: 0, Screen.LOGIN: 0, Screen.TEMPORARY: 0,
    Screen.NETWORK: 1, Screen.MODE: 2, Screen.CONNECTING: 4,
}

CSS = """
window { background: #0e1116; color: #e8eaed; font-size: 17px; }
.step { color: #7d8590; font-size: 15px; }
.step.now { color: #ffffff; font-weight: 600; }
.step.done { color: #6cc48f; }
.title { font-size: 32px; font-weight: 700; }
.text { color: #b4bac2; }
.error { color: #ff9b8f; }
.notice { background: #3a2f12; color: #f3d27a; padding: 10px 16px; border-radius: 8px;
          font-size: 15px; }
entry, passwordentry { min-height: 48px; font-size: 18px; border-radius: 8px;
          background: #1a1f27; color: #ffffff; border: 1px solid #39414d; padding: 0 12px; }
entry text placeholder, passwordentry text placeholder { color: #8b939e; }
button { min-height: 48px; padding: 0 20px; border-radius: 8px; border: 1px solid #39414d;
         background: #1a1f27; color: #e8eaed; box-shadow: none; text-shadow: none; }
button:hover { background: #242b35; }
button.primary { background: #2f6fed; border-color: #2f6fed; color: #ffffff; font-weight: 600; }
button.primary:hover { background: #437ef2; }
button.danger { background: #c93c37; border-color: #c93c37; color: #ffffff; font-weight: 600; }
button.danger:hover { background: #d64f4a; }
button:disabled { opacity: 0.5; }
button.choice { padding: 18px 20px; }
button.quiet { background: transparent; border-color: transparent; color: #b4bac2; }
button:focus, entry:focus-within, passwordentry:focus-within
       { outline: 3px solid #8fb4ff; outline-offset: 2px; }
.choice-title { font-size: 20px; font-weight: 600; }
"""


def label(text: str, *classes: str) -> Gtk.Label:
    widget = Gtk.Label(label=text, xalign=0, wrap=True, max_width_chars=52)
    widget.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
    for name in classes:
        widget.add_css_class(name)
    return widget


def button(text: str, action, *classes: str) -> Gtk.Button:
    widget = Gtk.Button(label=text)
    widget.connect("clicked", lambda _: action())
    for name in classes:
        widget.add_css_class(name)
    return widget


class Window(Gtk.ApplicationWindow):
    def __init__(self, app, backend, flow=None):
        super().__init__(application=app, title="VR Computer Use")
        self.backend = backend
        self.flow = flow or Flow(backend)
        self.busy_widgets: list[Gtk.Widget] = []
        self.error_label: Gtk.Label | None = None
        self.page = 0

        layout = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=24)
        for side in ("top", "bottom", "start", "end"):
            getattr(layout, f"set_margin_{side}")(32)
        self.set_child(layout)

        self.steps = Gtk.Box(spacing=32, halign=Gtk.Align.CENTER)
        layout.append(self.steps)
        if backend.is_placeholder:
            layout.append(self._notice())
        self.body = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL, spacing=16, vexpand=True,
            valign=Gtk.Align.CENTER, halign=Gtk.Align.CENTER, width_request=560,
        )
        layout.append(self.body)
        footer = Gtk.Box(spacing=8, halign=Gtk.Align.CENTER)
        self.power_buttons = [button("Starta om", backend.restart, "quiet"),
                              button("Stäng av", backend.power_off, "quiet")]
        for item in self.power_buttons:
            footer.append(item)
        layout.append(footer)

        # Not full screen: Sway would keep Moonlight hidden behind it. A lone window without
        # borders fills the screen anyway.
        self.work(self.flow.begin, self.show_screen)

    @staticmethod
    def _notice() -> Gtk.Widget:
        notice = label("Testversion utan anslutningsdelen, så det går inte att ansluta.",
                       "notice")
        notice.set_halign(Gtk.Align.CENTER)
        return notice

    # Work in the background

    def work(self, action, then, failed=None) -> None:
        """Run a slow action outside the UI thread, then continue in it.

        The answer is dropped if the user has left the screen in the meantime.
        """
        page = self.page
        for widget in self.busy_widgets:
            widget.set_sensitive(False)

        def finish(callback, value):
            if page == self.page:
                for widget in self.busy_widgets:
                    widget.set_sensitive(True)
                callback(value)
            return GLib.SOURCE_REMOVE

        def run():
            try:
                result = action()
            except BackendError as error:
                GLib.idle_add(finish, failed or self.show_error, str(error))
            except Exception as error:  # a kiosk must never end on a dead screen
                GLib.idle_add(finish, failed or self.show_error, f"Oväntat fel: {error}")
            else:
                GLib.idle_add(finish, then, result)

        threading.Thread(target=run, daemon=True).start()

    # Building blocks

    def start_page(self, screen: Screen, title: str, text: str = "") -> None:
        self.page += 1
        self.busy_widgets = []
        while child := self.steps.get_first_child():
            self.steps.remove(child)
        current = STEP_OF.get(screen, 3)
        for number, name in enumerate(STEPS):
            state = "now" if number == current else "done" if number < current else "later"
            self.steps.append(label(("✓ " if state == "done" else "") + name, "step", state))
        while child := self.body.get_first_child():
            self.body.remove(child)
        # On a page without buttons the focus would land on "Starta om", where one Enter too
        # many restarts the computer. add_actions makes them reachable from the keyboard again.
        for item in self.power_buttons:
            item.set_focusable(False)
        self.body.append(label(title, "title"))
        if text:
            self.body.append(label(text, "text"))
        self.error_label = label("", "error")
        self.error_label.set_visible(False)

    def show_error(self, message: str) -> None:
        self.error_label.set_label(message)
        self.error_label.set_visible(True)
        for widget in self.busy_widgets:
            if isinstance(widget, (Gtk.PasswordEntry, Gtk.Entry)):
                widget.grab_focus()
                break

    def add_entry(self, name: str, secret: bool = False, text: str = "") -> Gtk.Editable:
        self.body.append(label(name))
        entry = Gtk.PasswordEntry(show_peek_icon=True) if secret else Gtk.Entry()
        entry.set_text(text)
        entry.update_property([Gtk.AccessibleProperty.LABEL], [name])
        self.body.append(entry)
        self.busy_widgets.append(entry)
        return entry

    def add_actions(self, *buttons: Gtk.Button) -> None:
        self.body.append(self.error_label)
        row = Gtk.Box(spacing=12, margin_top=8)
        for item in buttons:
            row.append(item)
            self.busy_widgets.append(item)
        self.body.append(row)
        for item in self.power_buttons:
            item.set_focusable(True)

    def add_spinner(self) -> None:
        self.body.append(Gtk.Spinner(spinning=True, width_request=40, height_request=40,
                                     halign=Gtk.Align.START))

    def form(self, entries, submit) -> None:
        """Enter goes to the next field, and submits from the last one."""
        for entry, following in zip(entries, entries[1:]):
            entry.connect("activate", lambda _, f=following: f.grab_focus())
        entries[-1].connect("activate", lambda _: submit())
        entries[0].grab_focus()

    # Screens

    def show_screen(self, screen: Screen) -> None:
        getattr(self, f"_show_{screen.value}")()

    def _show_login(self) -> None:
        self.start_page(Screen.LOGIN, "Logga in",
                        "Lösenordet låser upp dina sparade nätverk och nycklar.")
        password = self.add_entry("Lösenord", secret=True)

        def submit():
            if password.get_text():
                self.work(lambda: self.backend.login(password.get_text()), self._logged_in)

        self.add_actions(button("Logga in", submit, "primary"),
                         button("Glömt lösenordet", self._show_forgotten, "quiet"))
        self.form([password], submit)

    def _show_forgotten(self) -> None:
        self._create_page(
            "Börja om med nytt lösenord",
            "Ett glömt lösenord kan inte återställas. Sparade nätverk, SwitchBot-uppgifter och "
            "ihopparningen med datorn raderas från USB-minnet när du fortsätter.",
            "Radera och börja om", replace=True)

    def _show_create_login(self) -> None:
        self._create_page(
            "Välj ett lösenord",
            "Det krypterar nätverk och nycklar på USB-minnet. Skriv ner det, för det kan inte "
            "återställas.", "Skapa inloggning", replace=False)

    def _create_page(self, title, text, action, replace) -> None:
        self.start_page(Screen.CREATE_LOGIN, title, text)
        first = self.add_entry("Lösenord, minst 8 tecken", secret=True)
        second = self.add_entry("Samma lösenord igen", secret=True)

        def submit():
            password = first.get_text()
            if len(password) < 8:
                self.show_error("Lösenordet måste ha minst 8 tecken.")
            elif password != second.get_text():
                self.show_error("Lösenorden är inte likadana.")
            else:
                self.work(lambda: self.backend.create_login(password, replace), self._logged_in)

        actions = [button(action, submit, "danger" if replace else "primary")]
        if replace:
            actions.append(button("Tillbaka", self._show_login, "quiet"))
        self.add_actions(*actions)
        self.form([first, second], submit)

    def _show_temporary(self) -> None:
        self.start_page(
            Screen.TEMPORARY, "Inget kan sparas den här gången",
            "Systemet hittar inget ledigt utrymme på USB-minnet det startade från. Du kan "
            "fortsätta, men nätverk och nycklar glöms när datorn stängs av.")
        go = button("Fortsätt utan att spara",
                    lambda: self.work(self.backend.use_temporary, self._logged_in), "primary")
        self.add_actions(go)
        go.grab_focus()

    def _logged_in(self, _result=None) -> None:
        self.start_page(Screen.NETWORK, "Letar efter nätverk")
        self.add_spinner()
        self.work(self.flow.after_login, self.show_screen)

    def _show_network(self) -> None:
        self.start_page(Screen.NETWORK, "Anslut till wifi", "Söker efter nätverk …")
        self.add_spinner()
        self.work(lambda: (self.backend.has_wifi(), self.backend.wifi_networks()),
                  lambda found: self._show_wifi_list(*found))

    def _show_wifi_list(self, has_wifi: bool, networks: list[Wifi]) -> None:
        text = "Du kan också koppla in en nätverkskabel."
        if not has_wifi:
            text = "Ingen wifi-krets hittades. Koppla in en nätverkskabel och sök igen."
        elif not networks:
            text = "Inga nätverk hittades. Flytta datorn närmare routern eller använd en kabel."
        self.start_page(Screen.NETWORK, "Anslut till wifi", text)
        rows = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        for wifi in networks:
            lock = "öppet" if wifi.is_open else "låst"
            row = button("", lambda w=wifi: self._show_wifi_password(w))
            line = Gtk.Box(spacing=12)
            name = Gtk.Label(label=wifi.ssid, xalign=0, hexpand=True,
                             ellipsize=Pango.EllipsizeMode.END)
            line.append(name)
            details = Gtk.Label(label=f"{lock} · {wifi.signal} %")
            details.add_css_class("text")
            line.append(details)
            row.set_child(line)
            rows.append(row)
            self.busy_widgets.append(row)
        # Room for the outline of the focused row.
        for side in ("top", "bottom", "start", "end"):
            getattr(rows, f"set_margin_{side}")(6)
        self.body.append(Gtk.ScrolledWindow(
            child=rows, propagate_natural_height=True, max_content_height=380,
            hscrollbar_policy=Gtk.PolicyType.NEVER, visible=bool(networks)))
        again = button("Sök igen", self._logged_in)
        self.add_actions(again)
        (rows.get_first_child() or again).grab_focus()

    def _show_wifi_password(self, wifi: Wifi) -> None:
        def connect(password):
            self.work(lambda: self.backend.wifi_connect(wifi, password), self._logged_in)

        self.start_page(Screen.NETWORK, wifi.ssid,
                        "Nätverket är öppet, utan lösenord." if wifi.is_open else "")
        back = button("Tillbaka", self._show_network, "quiet")
        if wifi.is_open:
            go = button("Anslut", lambda: connect(""), "primary")
            self.add_actions(go, back)
            go.grab_focus()
            return
        password = self.add_entry("Wifi-lösenord", secret=True)
        self.add_actions(button("Anslut", lambda: connect(password.get_text()), "primary"), back)
        self.form([password], lambda: connect(password.get_text()))

    def _show_mode(self) -> None:
        self.start_page(Screen.MODE, "Hur vill du använda datorn?")
        choices = {
            Mode.VR: ("Tillsammans med VR",
                      "Skärmarna syns i headsetet. Mus och tangentbord på den här datorn styr."),
            Mode.DIRECT: ("Direktanslutning",
                          "Skärmarna visas på den här datorn. Inget headset behövs."),
        }
        widgets = {}
        for mode, (title, text) in choices.items():
            choice = button("", lambda m=mode: self.show_screen(self.flow.choose_mode(m)), "choice")
            content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
            content.append(label(title, "choice-title"))
            content.append(label(text, "text"))
            choice.set_child(content)
            self.body.append(choice)
            widgets[mode.value] = choice
        self.add_actions(button("Byt nätverk", self._show_network, "quiet"))
        widgets.get(self.backend.setting("last_mode"), widgets["vr"]).grab_focus()

    def _show_checking(self) -> None:
        self.start_page(Screen.CHECKING, "Kollar om datorn är på",
                        "Är den avstängd tar det omkring 20 sekunder att vara säker.")
        self.add_spinner()
        self.work(self.flow.check, self.show_screen)

    def _show_pair(self) -> None:
        self.start_page(
            Screen.PAIR, "Para ihop med datorn",
            "Det här görs bara en gång. Datorn måste vara på. Öppna värdappen där och skriv in "
            "koden som den visar.")
        code = self.add_entry("Kod, 10 siffror")
        server = self.add_entry("Serveradress. Behövs bara om datorn är på ett annat nätverk")

        def submit():
            if digits := "".join(code.get_text().split()):
                address = server.get_text().strip()
                self.work(lambda: self.backend.pair(digits, address),
                          lambda _: self.show_screen(Screen.CHECKING))

        self.add_actions(button("Para ihop", submit, "primary"),
                         button("Tillbaka", self._show_mode, "quiet"))
        self.form([code, server], submit)

    def _show_host_off(self) -> None:
        self._host_page(
            Screen.HOST_OFF, "Datorn verkar vara avstängd",
            "Den svarar inte. En dator som är på men saknar internet, eller där värdappen inte är "
            "igång, ser likadan ut. Då kan ett tryck på startknappen stänga av den.",
            button("Starta datorn", self._show_starting, "primary"),
            button("Kolla igen", self._show_checking))

    def _show_host_unreachable(self) -> None:
        self._host_page(
            Screen.HOST_UNREACHABLE, "Datorn är på men går inte att nå",
            self.backend.check_reason
            or "Datorn kan hålla på att starta. Annars behöver värdappen öppnas på den.",
            button("Kolla igen", self._show_checking, "primary"),
            button("Vänta på den", lambda: self._show_waiting(self.flow.wait_for_host)),
            button("Byt nätverk", self._show_network))

    def _show_host_unknown(self) -> None:
        self._host_page(
            Screen.HOST_UNKNOWN, "Det går inte att avgöra om datorn är på",
            self.backend.check_reason
            or "Den svarar inte. Kontrollera att den här datorn har internet.",
            button("Kolla igen", self._show_checking, "primary"),
            button("Starta datorn", self._show_confirm_off),
            button("Byt nätverk", self._show_network))

    def _show_confirm_off(self) -> None:
        self._host_page(
            Screen.HOST_UNKNOWN, "Är datorn säkert avstängd?",
            "Är den på kan ett tryck på startknappen stänga av den, och då kan osparat arbete gå "
            "förlorat.",
            button("Kolla igen", self._show_checking),
            button("Ja, den är av. Starta den",
                   lambda: self._show_waiting(lambda: self.flow.start_host(assume_off=True)),
                   "primary"))

    def _show_host_silent(self) -> None:
        self._host_page(
            Screen.HOST_SILENT, "Datorn svarar inte än",
            "Tre minuter har gått. Titta om datorn har startat och om den väntar på inloggning i "
            "Windows. Startknappen trycks aldrig en gång till av sig själv.",
            button("Fortsätt vänta", lambda: self._show_waiting(self.flow.wait_for_host),
                   "primary"),
            button("Kolla igen", self._show_checking))

    def _show_failed(self) -> None:
        self._host_page(Screen.FAILED, "Det gick inte", self.flow.error,
                        button("Försök igen", self._show_checking, "primary"),
                        button("SwitchBot-uppgifter", self._show_switchbot_setup))

    def _host_page(self, screen, title, text, *buttons) -> None:
        self.start_page(screen, title, text)
        self.add_actions(*buttons, button("Tillbaka", self._show_mode, "quiet"))
        buttons[0].grab_focus()

    def _show_starting(self) -> None:
        self._show_waiting(self.flow.start_host)

    def _show_waiting(self, action) -> None:
        self.start_page(Screen.STARTING, "Väntar på datorn",
                        "Det kan ta upp till tre minuter. Anslutningen öppnas av sig själv.")
        self.add_spinner()

        def cancel():
            self.flow.cancel()
            self._show_mode()

        stop = button("Avbryt", cancel)
        self.body.append(self.error_label)
        self.body.append(stop)
        stop.set_halign(Gtk.Align.START)
        self.work(action, self.show_screen)

    def _show_switchbot_setup(self) -> None:
        self.start_page(
            Screen.SWITCHBOT_SETUP, "SwitchBot",
            "I SwitchBot-appen: Profil, Inställningar, Om, tryck tio gånger på appversionen och "
            "välj Utvecklaralternativ. Uppgifterna sparas krypterat på USB-minnet.")
        token = self.add_entry("Token", secret=True)
        secret = self.add_entry("Secret", secret=True)

        def submit():
            account = [e.get_text().strip() for e in (token, secret)]
            if not all(account):
                self.show_error("Fyll i båda fälten.")
                return
            self.work(lambda: self.backend.bots(*account),
                      lambda bots: self._show_bots(account, bots))

        self.add_actions(button("Fortsätt", submit, "primary"),
                         button("Tillbaka", self._show_mode, "quiet"))
        self.form([token, secret], submit)

    def _show_bots(self, account, bots) -> None:
        self.start_page(Screen.SWITCHBOT_SETUP, "Vilken Bot sitter på datorns startknapp?")

        def choose(device):
            # Back to the check, not straight to a press: the user decides that.
            self.work(lambda: self.backend.configure_switchbot(*account, device),
                      lambda _: self.show_screen(Screen.CHECKING))

        rows = [button(name, lambda d=device: choose(d)) for device, name in bots]
        for row in rows:
            self.body.append(row)
            self.busy_widgets.append(row)
        self.add_actions(button("Tillbaka", self._show_switchbot_setup, "quiet"))
        rows[0].grab_focus()

    def _show_connecting(self) -> None:
        self.start_page(Screen.CONNECTING, "Anslutning öppen",
                        "Tryck Ctrl + Alt + Shift + Q för att koppla från.")
        news = label("", "text")
        self.body.append(news)
        self.body.append(self.error_label)
        page = self.page

        def update():
            if page != self.page:
                return GLib.SOURCE_REMOVE
            news.set_label(self.backend.client_lines())
            return GLib.SOURCE_CONTINUE

        GLib.timeout_add(1000, update)
        self.work(self.flow.connect, self.show_screen)


def main(backend) -> int:
    app = Gtk.Application(application_id="se.vrcu.Start")

    def activate(_):
        style = Gtk.CssProvider()
        style.load_from_data(CSS, -1)
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(), style, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        Gtk.Settings.get_default().set_property("gtk-application-prefer-dark-theme", True)
        Window(app, backend).present()

    app.connect("activate", activate)
    return app.run([])
