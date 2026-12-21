#!/usr/bin/python3
"""Start the finished image as a USB stick in a virtual PC and log in twice.

    vm.py <image.iso> <folder for pictures>

Needs qemu-system-x86_64, OVMF and disk space for one copy of the
image. The password is typed on the virtual keyboard, like a person would. A
root shell on the serial port, enabled only for this start, checks the result.
"""

import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

KVM = os.access("/dev/kvm", os.W_OK)
SLOW = 1 if KVM else 8
PASSWORD = "testlosen1"
FIRMWARE = [("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
            ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd")]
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
    def __init__(self, disk, work, pictures):
        self.pictures = pictures
        code, variables = next(f for f in FIRMWARE if Path(f[0]).exists())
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

    def type(self, text):
        for key in [{"\n": "ret", "\t": "tab"}.get(c, c) for c in text]:
            self.command("send-key", keys=[{"type": "qcode", "data": key}])
            time.sleep(0.15 * SLOW)

    def picture(self, name):
        self.command("screendump", filename=str(self.pictures / f"{name}.png"), format="png")

    def power_off(self):
        self.serial.sendall(b"systemctl poweroff\n")
        self.process.wait(timeout=90 * SLOW)


def expect(condition, message, details=""):
    print(("ok   " if condition else "FEL  ") + message, flush=True)
    if not condition:
        raise SystemExit(details or 1)


def main():
    image, pictures = Path(sys.argv[1]), Path(sys.argv[2]).resolve()
    pictures.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=os.environ.get("VM_DIR")) as folder:
        work = Path(folder)
        disk = work / "stick.img"
        shutil.copy(image, disk)
        with disk.open("r+b") as file:
            file.truncate(image.stat().st_size + 1024**3)

        first = Machine(disk, work, pictures)
        try:
            run_first(first)
            second = Machine(disk, work, pictures)
            try:
                run_second(second)
            finally:
                second.process.kill()
        finally:
            first.process.kill()


def run_first(vm):
    vm.wait_for_start()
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
    vm.power_off()


if __name__ == "__main__":
    main()
