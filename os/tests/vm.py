#!/usr/bin/python3
"""Start the finished image as a USB stick in a virtual PC and log in twice.

    vm.py <image.iso> <folder for pictures> [--host <folder>]

The folder holds vrcu-host and vrcu-server built for this computer. With them
the virtual PC also pairs with a pretend host and controls it.

Needs qemu-system-x86_64, OVMF and disk space for one copy of the
image. The password is typed on the virtual keyboard, like a person would. A
root shell on the serial port, enabled only for this start, checks the result.
"""

import argparse
import datetime
import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import tempfile
import time
import zoneinfo
from pathlib import Path

KVM = os.access("/dev/kvm", os.W_OK)
SLOW = 1 if KVM else 8
PASSWORD = "testlosen1"
FIRMWARE = [("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
            ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd")]
SWEDEN = zoneinfo.ZoneInfo("Europe/Stockholm")
KERNEL_EXTRA = "systemd.debug_shell=ttyS0"


def connect(path):
    for _ in range(100):
        try:
            sock = socket.socket(socket.AF_UNIX)
            sock.connect(str(path))
            return sock
        except OSError:
            time.sleep(0.1)
    raise SystemExit("QEMU startade inte")


class Machine:
    def __init__(self, disk, internal, work, pictures):
        self.pictures = pictures
        code, variables = next(f for f in FIRMWARE if Path(f[0]).exists())
        if not (work / "vars.fd").exists():
            shutil.copy(variables, work / "vars.fd")
        for name in ("qmp", "serial"):
            (work / name).unlink(missing_ok=True)
        self.process = subprocess.Popen([
            "qemu-system-x86_64", "-machine", "q35", "-m", "4096", "-smp", "4",
            *(["-enable-kvm", "-cpu", "host"] if KVM else ["-cpu", "max"]),
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={work / 'vars.fd'}",
            "-device", "qemu-xhci", "-device", "usb-storage,drive=stick,removable=on,bootindex=0",
            "-drive", f"if=none,id=stick,format=raw,file={disk}",
            "-drive", f"if=none,id=internal,format=raw,file={internal}",
            "-device", "nvme,drive=internal,serial=internal",
            # Like Windows, the computer keeps its clock in local time.
            "-rtc", f"base={datetime.datetime.now(SWEDEN):%Y-%m-%dT%H:%M:%S}",
            "-device", "usb-kbd", "-vga", "none", "-device", "virtio-vga,xres=1280,yres=800",
            "-nic", "user,model=virtio-net-pci", "-display", "none",
            "-smbios", f"type=11,value=io.systemd.boot.kernel-cmdline-extra={KERNEL_EXTRA}",
            "-qmp", f"unix:{work / 'qmp'},server,nowait",
            "-serial", f"unix:{work / 'serial'},server,nowait",
        ])
        self.serial = connect(work / "serial")
        self.qmp = connect(work / "qmp").makefile("rw")
        self.qmp.readline()
        self.command("qmp_capabilities")
        self.count = 0
        self.log = b""

    def command(self, name, **arguments):
        self.qmp.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
        self.qmp.flush()
        while True:
            answer = json.loads(self.qmp.readline())
            if "error" in answer:
                raise RuntimeError(answer)
            if "return" in answer:
                return answer["return"]

    def shell(self, script, timeout=60):
        """Run a command as root and return (exit code, output)."""
        self.count += 1
        mark = f"END{self.count}"
        self.serial.sendall(f"{script}; echo {mark[:3]}''{self.count}:$?:\n".encode())
        output = self.read_until(rf"{mark}:(\d+):", timeout * SLOW)
        return int(output.group(1)), output.string[:output.start()].replace("\r", "")

    def read_until(self, pattern, timeout):
        self.serial.settimeout(1)
        text, end = "", time.monotonic() + timeout
        while time.monotonic() < end:
            try:
                data = self.serial.recv(65536)
            except TimeoutError:
                continue
            self.log += data
            text += data.decode(errors="replace")
            if match := re.search(pattern, text):
                return match
        raise SystemExit(f"Väntade förgäves på {pattern}. Sista raderna:\n{text[-3000:]}")

    def wait_for(self, script, wanted, timeout=60):
        end = time.monotonic() + timeout * SLOW
        while time.monotonic() < end:
            _, output = self.shell(script)
            if wanted in output:
                return output
            time.sleep(1)
        self.picture("fel")
        print(self.shell("export SYSTEMD_COLORS=0; systemctl list-jobs --no-pager; "
                         "systemctl --failed --no-pager; journalctl -b -p notice -n 60 --no-pager; "
                         "cat /run/user/1000/sway.log")[1])
        raise SystemExit(f"{script!r} gav aldrig {wanted!r}. Sista svaret:\n{output}")

    def wait_for_start(self):
        self.read_until(r"sh-[\d.]+#|\]#|bash-[\d.]+#", 180 * SLOW)
        self.wait_for("pgrep -f bin/vrcu-start && echo UI-''UPPE", "UI-UPPE", 120)
        time.sleep(5 * SLOW)

    def press(self, *keys):
        self.command("send-key", keys=[{"type": "qcode", "data": key} for key in keys])
        time.sleep(0.15 * SLOW)

    def type(self, text):
        special = {"\n": ["ret"], ".": ["dot"], ":": ["shift", "dot"], "-": ["slash"]}
        for char in text:
            self.press(*special.get(char, [char]))

    def picture(self, name):
        self.command("screendump", filename=str(self.pictures / f"{name}.png"), format="png")

    def power_off(self):
        self.serial.sendall(b"systemctl poweroff\n")
        self.process.wait(timeout=90 * SLOW)


class PretendHost:
    """The real host app in mock mode and the real server, on this computer."""

    def __init__(self, programs, work):
        self.programs, self.data = programs.resolve(), work / "host"
        self.log_file = work / "host.log"
        # The address of this computer, as seen from both itself and the virtual PC.
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.connect(("192.0.2.1", 9))
            address = probe.getsockname()[0]
        environment = os.environ | {"VRCU_ADDRESS": address, "VRCU_DATA": str(work / "server")}
        (work / "server").mkdir()
        self.server = subprocess.Popen([self.programs / "vrcu-server"], env=environment)
        self.host = None
        self.start()
        self.run("server", work / "server" / "setup-code")

    def start(self):
        with self.log_file.open("a") as log:
            self.host = subprocess.Popen(
                [self.programs / "vrcu-host", "run", "--mock", "--data-dir", self.data],
                stdout=log, stderr=log)
        time.sleep(3)

    def run(self, command, *arguments):
        return subprocess.run(
            [self.programs / "vrcu-host", command, "--data-dir", self.data, *arguments],
            check=True, capture_output=True, text=True).stdout

    def pairing(self):
        out = self.run("pair")
        print(out, flush=True)
        return re.search(r"Code: ([\d ]+\d)", out).group(1), re.search(r"Server: (\S+)", out).group(1)

    def connected(self):
        return any(d["connected"] for d in json.loads(self.run("status"))["devices"])

    def wait_until(self, condition, message, timeout=60):
        end = time.monotonic() + timeout * SLOW
        while time.monotonic() < end:
            if condition():
                expect(True, message)
                return
            time.sleep(1)
        expect(False, message, self.log_file.read_text()[-4000:])

    def stop_host(self):
        self.host.terminate()
        self.host.wait(10)

    def stop(self):
        for process in (self.host, self.server):
            process.kill()


def expect(condition, message, details=""):
    print(("ok   " if condition else "FEL  ") + message, flush=True)
    if not condition:
        raise SystemExit(details or 1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("image", type=Path)
    parser.add_argument("pictures", type=Path)
    parser.add_argument("--host", type=Path)
    arguments = parser.parse_args()
    image, pictures = arguments.image, arguments.pictures.resolve()
    pictures.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=os.environ.get("VM_DIR")) as folder:
        work = Path(folder)
        disk = work / "stick.img"
        shutil.copy(image, disk)
        with disk.open("r+b") as file:
            file.truncate(image.stat().st_size + 1024**3)

        internal = make_internal_disk(work)
        untouched = checksum(internal)

        first = Machine(disk, internal, work, pictures)
        try:
            run_first(first)
            second = Machine(disk, internal, work, pictures)
            try:
                run_second(second)
                if arguments.host:
                    host = PretendHost(arguments.host, work)
                    try:
                        run_connection(second, host)
                    finally:
                        host.stop()
                second.power_off()
                expect(checksum(internal) == untouched, "datorns egen disk är exakt som före")
            finally:
                second.process.kill()
        finally:
            first.process.kill()


def make_internal_disk(work):
    """A disk like one with an installed system: a file system and swap."""
    path = work / "internal.img"
    with path.open("wb") as file:
        file.truncate(256 * 1024**2)
    layout = "label: gpt\nsize=128M, type=L\ntype=S\n"
    subprocess.run(["sfdisk", "-q", path], input=layout, text=True, check=True)
    subprocess.run(["mkfs.ext4", "-q", "-F", "-E", f"offset={1024**2}", path, "120M"], check=True)
    swap = work / "swap.img"
    with swap.open("wb") as file:
        file.truncate(100 * 1024**2)
    subprocess.run(["mkswap", "-q", swap], check=True)
    with path.open("r+b") as file:
        file.seek(129 * 1024**2)
        file.write(swap.read_bytes())
    return path


def checksum(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def firmware_settings(vm):
    _, output = vm.shell("cd /sys/firmware/efi/efivars; ls Boot0*; "
                         "sha256sum $(ls | grep -v ^Loader) | sha256sum")
    expect("Boot0000" in output, "datorns startmeny går att läsa", output)
    return re.search(r"\b[0-9a-f]{64}\b", output).group()


def check_no_trace(vm):
    _, disks = vm.shell("lsblk -o NAME,FSTYPE,RO,MOUNTPOINTS")
    code, _ = vm.shell("dd if=/dev/zero of=/dev/nvme0n1p1 bs=4096 count=1 conv=fsync")
    expect(code != 0, "det går inte att skriva till datorns egen disk", disks)
    code, _ = vm.shell("test -b /dev/nvme0n1p2 && ! grep nvme /proc/mounts /proc/swaps")
    expect(code == 0, "datorns disk och växlingsutrymme används inte", disks)
    code, _ = vm.shell("touch /sys/firmware/efi/efivars/Test-8be4df61-93ca-11d2-aa0d-00e098032b8c")
    expect(code != 0, "datorns startmeny och BIOS-inställningar är skrivskyddade")
    # Bit 64 is STA_UNSYNC. Without it the kernel writes the time to the computer's clock.
    _, clock = vm.shell("python3 -c \"import ctypes; b = (ctypes.c_long * 64)(); "
                        "ctypes.CDLL(None).adjtimex(b); print('flag', bool(b[5] & 64))\"; "
                        "timedatectl; cat /sys/class/rtc/rtc0/time")
    expect("flag True" in clock, "datorns klocka skrivs inte om", clock)
    rtc = re.findall(r"^(\d\d):(\d\d):\d\d\s*$", clock, re.M)[-1]
    now = datetime.datetime.now(SWEDEN)
    behind = (now.hour * 60 + now.minute - int(rtc[0]) * 60 - int(rtc[1])) % 1440
    expect(min(behind, 1440 - behind) <= 2, "datorns klocka visar fortfarande svensk tid", clock)
    _, local = vm.shell("date +shown-%H")
    expect(f"shown-{now:%H}" in local or now.minute >= 58, "systemet visar rätt tid", local)


def run_first(vm):
    vm.wait_for_start()
    settings = firmware_settings(vm)
    check_no_trace(vm)
    vm.picture("1-valj-losenord")
    answer = vm.shell("vrcu-helper status; lsblk")[1]
    expect('"none"' in answer, "nytt USB-minne: ingen inloggning finns", answer)
    expect("input" in vm.shell("id vr")[1], "användaren vr får läsa mus och tangentbord")
    failed = vm.shell("systemctl --failed --no-legend --plain")[1]
    expect(".service" not in failed.split("\n", 1)[-1], f"inga tjänster har misslyckats {failed!r}")

    vm.type(PASSWORD + "\n" + PASSWORD + "\n")
    vm.wait_for("vrcu-helper status", '"unlocked"', 90)
    expect(True, "lösenordet skrevs in och lagringen skapades")
    code, _ = vm.shell("cryptsetup isLuks /dev/disk/by-partlabel/vrcu-data")
    expect(code == 0, "partitionen är krypterad")
    code, _ = vm.shell("findmnt /etc/NetworkManager/system-connections")
    expect(code == 0, "wifi-lösenord hamnar på den krypterade partitionen")
    _, listing = vm.shell("stat -c 'mode-%a-%U' /var/lib/vrcu/data/user")
    expect("mode-700-vr" in listing, "bara vr kan läsa sina nycklar")
    code, _ = vm.shell("sudo -u vr sudo -n /usr/bin/id")
    expect(code != 0, "vr kan inte köra andra kommandon som root")
    time.sleep(12 * SLOW)
    vm.picture("2-lage")
    expect(settings == firmware_settings(vm), "datorns startinställningar är oförändrade")
    vm.shell("echo kvar > /var/lib/vrcu/data/user/marker; sync")
    vm.power_off()


def run_second(vm):
    vm.wait_for_start()
    vm.picture("3-logga-in")
    expect('"locked"' in vm.shell("vrcu-helper status")[1], "nästa start: inloggningen är låst")
    _, answer = vm.shell("printf fel-losen | vrcu-helper unlock")
    expect("Fel l" in answer and '"error"' in answer, "fel lösenord nekas")
    vm.type(PASSWORD + "\n")
    vm.wait_for("vrcu-helper status", '"unlocked"', 60)
    expect("kvar" in vm.shell("cat /var/lib/vrcu/data/user/marker")[1], "sparade uppgifter finns kvar")
    time.sleep(12 * SLOW)
    vm.type("\n")
    vm.wait_for("cat /var/lib/vrcu/data/user/config/vrcu-os/settings.json", '"last_mode": "vr"', 20)
    expect(True, "läget Tillsammans med VR valdes med Enter")
    time.sleep(5 * SLOW)
    vm.picture("4-datorn")


def run_connection(vm, host):
    # Without a paired host the mode screen has led to the pairing screen.
    as_vr = "sudo -u vr env XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 "
    code, server = host.pairing()
    vm.type(code.replace(" ", "") + "\n" + server)
    vm.picture("5-para-ihop")
    vm.type("\n")
    try:
        host.wait_until(host.connected, "ihopparad och ansluten till värden")
    except SystemExit:
        vm.picture("fel")
        print(vm.shell("cat /var/lib/vrcu/data/user/state/vrcu-client.log")[1])
        raise
    time.sleep(3 * SLOW)
    vm.picture("6-ansluten")
    vm.press("h")
    host.wait_until(lambda: "scancode: 35" in host.log_file.read_text(),
                    "en tangent på klienten kommer fram till värden", 15)
    vm.press("ctrl", "alt", "shift", "q")
    host.wait_until(lambda: not host.connected(), "Ctrl+Alt+Shift+Q kopplar från", 20)
    time.sleep(3 * SLOW)
    vm.picture("7-tillbaka")

    host.stop_host()
    vm.type("\n")
    time.sleep(35 * SLOW)
    vm.picture("8-vard-avstangd")
    host.start()
    vm.press("tab")
    vm.press("ret")
    host.wait_until(host.connected, "ansluter utan ny parkoppling när värden är igång igen")
    vm.press("ctrl", "alt", "shift", "q")
    host.wait_until(lambda: not host.connected(), "kopplar från igen", 20)

    vm.shell(f"{{ {as_vr} QT_QPA_PLATFORM=wayland SDL_VIDEODRIVER=wayland "
             "moonlight >/tmp/moonlight.log 2>&1 & }")
    time.sleep(12 * SLOW)
    vm.picture("9-moonlight")
    _, windows = vm.shell(f"{as_vr} swaymsg -s $(ls /run/user/1000/sway-ipc.*) -t get_tree"
                          " | grep -A60 -i 'app_id.*moonlight' | grep '\"visible\"'")
    expect('"visible": true' in windows, "Moonlight, som visar bilden, syns på skärmen",
           windows + vm.shell("cat /tmp/moonlight.log")[1])
    vm.shell("pkill -x moonlight")


if __name__ == "__main__":
    main()
