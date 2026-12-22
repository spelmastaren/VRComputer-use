#!/usr/bin/env python3
"""Tests the connection between separate networks, on one Linux computer.

    sudo python3 tests/network.py        (needs iproute2 and iptables,
                                          and miniupnpd-iptables to test UPnP)

Builds this with network namespaces, and runs the real server and the real vrcu-link program:

    host -- home router (NAT) --+-- server
                                |
    headset -- router A (NAT) --+
          \\--- router B (NAT) --+

Build both programs with `cargo build --release` first.
"""
import json, os, shutil, socket, statistics, struct, subprocess, sys, tempfile, threading, time
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
LINK = HERE / "target/release/vrcu-link"
SERVER = HERE.parent.parent / "server/target/release/vrcu-server"
# Ordinary public addresses, because routers refuse UPnP on reserved ones. Nothing leaves the namespaces.
SERVER_IP = "5.6.7.10"
# miniupnpd changes the legacy tables, so everything else has to use them too.
IPT = "iptables-legacy" if shutil.which("iptables-legacy") else "iptables"
NAMES = ["net", "srv", "home", "ra", "rb", "host", "vr"]


def sh(command, check=True):
    return subprocess.run(command, shell=True, check=check, capture_output=True, text=True).stdout


def ns(name, command, check=True):
    return sh(f"ip netns exec vt-{name} {command}", check)


def cable(a, a_if, a_ip, b, b_if, b_ip=None):
    sh(f"ip link add {a_if} netns vt-{a} type veth peer name {b_if} netns vt-{b}")
    for name, dev, ip in ((a, a_if, a_ip), (b, b_if, b_ip)):
        if ip:
            ns(name, f"ip addr add {ip} dev {dev}")
        ns(name, f"ip link set {dev} up")


def router(name, public, lan):
    """A home router: hides its network, and lets nothing in that was not asked for."""
    ns(name, "sysctl -qw net.ipv4.ip_forward=1")
    ns(name, "ip route add default via 5.6.7.1")
    ns(name, f"{IPT} -t nat -A POSTROUTING -s {lan} -o wan -j MASQUERADE")
    # Drop, like real routers. An answer would make conntrack give the other device a new port.
    ns(name, f"{IPT} -A INPUT -i wan -m conntrack ! --ctstate ESTABLISHED,RELATED -j DROP")
    ns(name, f"{IPT} -P FORWARD DROP")
    ns(name, f"{IPT} -A FORWARD -s {lan} -j ACCEPT")
    ns(name, f"{IPT} -A FORWARD -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT")


def build():
    clean()
    for name in NAMES:
        sh(f"ip netns add vt-{name}")
        ns(name, "ip link set lo up")
    ns("net", "ip link add br0 type bridge")
    ns("net", "ip addr add 5.6.7.1/24 dev br0")
    ns("net", "ip link set br0 up")
    for name, ip in (("srv", SERVER_IP), ("home", "5.6.7.20"), ("ra", "5.6.7.30"), ("rb", "5.6.7.40")):
        cable(name, "wan", f"{ip}/24", "net", f"p-{name}")
        ns("net", f"ip link set p-{name} master br0")
    cable("home", "lan", "192.168.1.1/24", "host", "eth0", "192.168.1.50/24")
    cable("ra", "lan", "192.168.1.1/24", "vr", "wifi", "192.168.1.77/24")
    cable("rb", "lan", "10.20.0.1/24", "vr", "wifi2")
    router("home", "5.6.7.20", "192.168.1.0/24")
    router("ra", "5.6.7.30", "192.168.1.0/24")
    router("rb", "5.6.7.40", "10.20.0.0/24")
    ns("host", "ip route add default via 192.168.1.1")
    ns("vr", "ip route add default via 192.168.1.1")


def clean():
    for name in NAMES:
        for pid in sh(f"ip netns pids vt-{name}", check=False).split():
            sh(f"kill {pid}", check=False)
        sh(f"ip netns del vt-{name}", check=False)


class Program:
    """vrcu-link, driven by JSON lines."""

    def __init__(self, where, mode, folder, name):
        self.process = subprocess.Popen(
            ["ip", "netns", "exec", f"vt-{where}", str(LINK), mode, "--dir", str(folder), "--name", name],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(f"{folder}.log", "a"), text=True,
            env={**os.environ, "RUST_LOG": os.environ.get("RUST_LOG", "vrcu_link=debug")})
        self.hello = json.loads(self.process.stdout.readline())

    def ask(self, **command):
        self.process.stdin.write(json.dumps(command) + "\n")
        self.process.stdin.flush()
        answer = json.loads(self.process.stdout.readline())
        if isinstance(answer, dict) and "error" in answer:
            raise RuntimeError(answer["error"])
        return answer

    def status(self):
        return self.ask(cmd="status")[0]

    def wait(self, seconds=20, **want):
        start = time.time()
        while time.time() - start < seconds:
            status = self.status()
            if all(status[k] == v for k, v in want.items()):
                return time.time() - start
            time.sleep(0.05)
        raise AssertionError(f"wanted {want}, got {status}")

    def kill(self):
        self.process.kill()
        self.process.wait()


def inside(name, function):
    """Runs function in a thread that lives in another network namespace."""
    def run():
        fd = os.open(f"/run/netns/vt-{name}", os.O_RDONLY)
        os.setns(fd, os.CLONE_NEWNET)
        function()
    thread = threading.Thread(target=run, daemon=True)
    thread.start()
    return thread


def host_services():
    """Stand-ins for the control channel (echoes) and Sunshine (sends video when asked)."""
    tcp = socket.create_server(("127.0.0.1", 47800))

    def echo(conn):
        while data := conn.recv(4096):
            conn.sendall(data)

    def accept():
        while True:
            threading.Thread(target=echo, args=(tcp.accept()[0],), daemon=True).start()
    threading.Thread(target=accept, daemon=True).start()
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 4 << 20)
    udp.bind(("127.0.0.1", 48109))
    while True:
        request, viewer = udp.recvfrom(2048)
        mbit, seconds = struct.unpack("!dd", request)
        threading.Thread(target=video, args=(udp, viewer, mbit, seconds), daemon=True).start()


def video(udp, viewer, mbit, seconds, fps=90, size=1040):
    """Frames in bursts, as a game stream sends them."""
    per_frame = max(1, round(mbit * 1e6 / 8 / fps / size))
    start, number = time.time(), 0
    for frame in range(int(seconds * fps)):
        time.sleep(max(0, start + frame / fps - time.time()))
        for _ in range(per_frame):
            udp.sendto(struct.pack("!Id", number, time.time()).ljust(size, b"v"), viewer)
            number += 1


class Viewer:
    """Runs in the headset's network, like Moonlight and the control channel."""

    def __init__(self):
        self.pings, self.packets, self.errors = [], [], []

    def play(self, mbit, seconds, during=None):
        self.pings, self.packets, self.errors = [], [], []
        threads = [inside("vr", lambda: self.watch(mbit, seconds)), inside("vr", lambda: self.ping(seconds))]
        if during:
            time.sleep(seconds / 3)
            during()
        for thread in threads:
            thread.join()
        delays = sorted(d for _, _, d in self.packets)
        sent = max(1, round(mbit * 1e6 / 8 / 90 / 1040)) * int(seconds * 90)
        times = [t for t, _, _ in self.packets]
        return {
            "video_received": round(len(self.packets) / sent, 4),
            "video_delay_ms_median": round(1000 * statistics.median(delays), 2),
            "video_delay_ms_99": round(1000 * delays[int(len(delays) * .99)], 2),
            "longest_video_gap_ms": round(1000 * max(b - a for a, b in zip(times, times[1:]))),
            "input_round_trip_ms_median": round(1000 * statistics.median(self.pings), 2),
            "input_round_trip_ms_max": round(1000 * max(self.pings)),
            "control_channel_errors": self.errors,
        }

    def watch(self, mbit, seconds):
        udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        udp.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8 << 20)
        udp.settimeout(0.5)
        udp.sendto(struct.pack("!dd", mbit, seconds), ("127.0.0.1", 48109))
        end = time.time() + seconds + 0.7
        while time.time() < end:
            try:
                number, sent = struct.unpack("!Id", udp.recv(2048)[:12])
                now = time.time()
                self.packets.append((now, number, now - sent))
            except TimeoutError:
                pass

    def ping(self, seconds):
        """One TCP connection for the whole time: it must survive everything."""
        try:
            tcp = socket.create_connection(("127.0.0.1", 47800))
            tcp.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            tcp.settimeout(15)
            end = time.time() + seconds
            while time.time() < end:
                start = time.time()
                tcp.sendall(b"x" * 32)
                got = 0
                while got < 32:
                    data = tcp.recv(32)
                    if not data:
                        raise ConnectionError("closed")
                    got += len(data)
                self.pings.append(time.time() - start)
                time.sleep(0.008)
        except OSError as e:
            self.errors.append(repr(e))


def start_viewer(folder, host):
    vr = Program("vr", "connect", f"{folder}/vr", "Quest")
    vr.ask(cmd="forward", peer=host.hello["id"], proto="tcp", port=47800)
    vr.ask(cmd="forward", peer=host.hello["id"], proto="udp", port=48109)
    return vr


def server_bytes():
    """Everything that has passed the server's network card."""
    return sum(int(ns("srv", f"cat /sys/class/net/wan/statistics/{way}_bytes")) for way in ("rx", "tx"))


def session(folder):
    build()
    server = subprocess.Popen(["ip", "netns", "exec", "vt-srv", str(SERVER)], stdout=subprocess.PIPE, text=True,
                              env={**os.environ, "VRCU_ADDRESS": SERVER_IP, "VRCU_DATA": f"{folder}/server"})
    assert "Ready" in server.stdout.readline()
    code = Path(f"{folder}/server/setup-code").read_text().strip()
    ns("host", f"{LINK} server {code} --dir {folder}/host")
    host = Program("host", "host", f"{folder}/host", "Speldatorn")
    for port in (47800,):
        host.ask(cmd="expose", proto="tcp", port=port)
    host.ask(cmd="expose", proto="udp", port=48109)
    inside("host", host_services)
    shown = host.ask(cmd="open_pairing", extra={"token": "abc"})
    assert shown["problem"] is None, shown
    paired = json.loads(ns("vr", f"{LINK} pair {shown['server']} {shown['code']} --dir {folder}/vr --name Quest"))
    assert paired["extra"] == {"token": "abc"}
    vr = start_viewer(folder, host)
    vr.wait(connected=True)
    return server, host, vr


def change_wifi():
    """The headset leaves one network and joins another: new address, new router."""
    ns("vr", "ip addr flush dev wifi")
    ns("vr", "ip link set wifi down")
    ns("vr", "ip addr add 10.20.0.9/24 dev wifi2")
    ns("vr", "ip route add default via 10.20.0.1")


def new_lease():
    """The same network hands out another address."""
    ns("vr", "ip addr flush dev wifi")
    ns("vr", "ip addr add 192.168.1.88/24 dev wifi")
    ns("vr", "ip route add default via 192.168.1.1")


def new_host_lease():
    ns("host", "ip addr flush dev eth0")
    ns("host", "ip addr add 192.168.1.61/24 dev eth0")
    ns("host", "ip route add default via 192.168.1.1")


def difficult_routers():
    """Every connection gets a new, unpredictable public port, so the server's answer is no help."""
    for name, lan in (("home", "192.168.1.0/24"), ("ra", "192.168.1.0/24")):
        ns(name, f"{IPT} -t nat -F POSTROUTING")
        ns(name, f"{IPT} -t nat -A POSTROUTING -s {lan} -o wan -j MASQUERADE --random-fully")


def open_port_at_home():
    """What the user sets in the home router, once."""
    ns("home", f"{IPT} -t nat -A PREROUTING -i wan -p udp --dport 47801 -j DNAT --to 192.168.1.50:47801")
    ns("home", f"{IPT} -A FORWARD -i wan -p udp -d 192.168.1.50 --dport 47801 -j ACCEPT")


def upnp_at_home(folder):
    """A home router with UPnP turned on. Needs miniupnpd."""
    for table, parent in (("nat", "PREROUTING"), ("filter", "FORWARD")):
        ns("home", f"{IPT} -t {table} -N MINIUPNPD")
        ns("home", f"{IPT} -t {table} -I {parent} -i wan -j MINIUPNPD")
    ns("home", f"{IPT} -t nat -N MINIUPNPD-POSTROUTING")
    ns("home", f"{IPT} -t nat -I POSTROUTING -o wan -j MINIUPNPD-POSTROUTING")
    Path(f"{folder}/upnp.conf").write_text(
        "ext_ifname=wan\nlistening_ip=lan\nenable_natpmp=yes\nenable_upnp=yes\n"
        "secure_mode=yes\nuuid=00000000-0000-0000-0000-000000000001\n"
        "allow 1024-65535 192.168.1.0/24 1024-65535\ndeny 0-65535 0.0.0.0/0 0-65535\n")
    log = open(f"{folder}/upnp.log", "w")
    subprocess.Popen(["ip", "netns", "exec", "vt-home", "miniupnpd", "-d", "-f", f"{folder}/upnp.conf",
                      "-P", f"{folder}/upnp.pid"], stdout=log, stderr=log)
    time.sleep(1)


def report(title, result):
    print(f"\n{title}")
    for key, value in result.items():
        print(f"  {key}: {value}")
    sys.stdout.flush()


def main():
    only = sys.argv[1:]
    failures = []

    def check(ok, text):
        print(f"  {'ok' if ok else 'FAILED'}: {text}", flush=True)
        if not ok:
            failures.append(text)

    with tempfile.TemporaryDirectory(prefix="vt", delete=not os.environ.get("KEEP")) as tmp:
        if not only or "direct" in only:
            folder = f"{tmp}/a"; os.mkdir(folder)
            server, host, vr = session(folder)
            status = vr.status()
            print(f"connected to {status['address']}, {status['rtt_ms']:.2f} ms")
            check(status["address"].startswith("5.6.7.20:"), "the headset is connected to the home router itself")
            before = server_bytes()
            viewer = Viewer()
            result = viewer.play(60, 6)
            report("60 Mbit/s between two home networks", result)
            check(result["video_received"] > .995 and not result["control_channel_errors"], "video and input arrive")
            used = server_bytes() - before
            check(used < 100_000, f"the server saw {used} bytes while the session moved 45 million")
            for title, change in (("same wifi, new address", new_lease), ("another wifi", change_wifi),
                                  ("the host gets a new address", new_host_lease)):
                if "host" in only and change is not new_host_lease:
                    continue
                result = viewer.play(30, 15, during=change)
                report(f"IP change in the middle of a session: {title}", result)
                check(not result["control_channel_errors"] and viewer.packets[-1][0] - viewer.packets[0][0] > 14,
                      "the same session continues")
                try:
                    vr.wait(connected=True, seconds=15)
                    check(True, "connected again")
                except AssertionError as e:
                    check(False, f"connected again: {e}")
            result = viewer.play(30, 45, during=server.kill)
            report("The server is stopped in the middle of a session", result)
            check(result["video_received"] > .99 and not result["control_channel_errors"],
                  "a running session does not need the server")
            clean()
        if not only or "difficult" in only:
            folder = f"{tmp}/d"; os.mkdir(folder)
            server, host, vr = session(folder)
            vr.kill()
            ns("ra", f"{IPT} -I FORWARD -p udp -j DROP")
            vr = start_viewer(folder, host)
            seconds = vr.wait(problem="udp_blocked", seconds=30)
            check(not vr.status()["connected"], f"a network without UDP: clear error after {seconds:.0f} s")
            vr.kill(); host.kill()
            ns("ra", f"{IPT} -D FORWARD -p udp -j DROP")
            difficult_routers()
            host = Program("host", "host", f"{folder}/host", "Speldatorn")
            vr = start_viewer(folder, host)
            seconds = vr.wait(problem="no_direct_path", seconds=60)
            check(vr.status()["presence"] == "online", f"both routers change ports: clear error after {seconds:.0f} s")
            if shutil.which("miniupnpd"):
                host.kill(); vr.kill()
                upnp_at_home(folder)
                host = Program("host", "host", f"{folder}/host", "Speldatorn")
                vr = start_viewer(folder, host)
                try:
                    check(True, f"UPnP in the home router: connected after {vr.wait(connected=True, seconds=30):.1f} s")
                except AssertionError as e:
                    check(False, f"UPnP in the home router: {e}")
                host.kill(); vr.kill()
                for pid in sh("ip netns pids vt-home").split():
                    sh(f"kill {pid}")
                ns("home", f"{IPT} -t nat -F MINIUPNPD")
                ns("home", f"{IPT} -t nat -F MINIUPNPD-POSTROUTING")
                ns("home", f"{IPT} -F MINIUPNPD")
                host = Program("host", "host", f"{folder}/host", "Speldatorn")
                vr = start_viewer(folder, host)
            open_port_at_home()
            check(True, f"one open port in the home router: connected after {vr.wait(connected=True, seconds=30):.1f} s")
            clean()
        if not only or "power" in only:
            folder = f"{tmp}/p"; os.mkdir(folder)
            server, host, vr = session(folder)
            ns("host", "ip link set eth0 down")  # Like pulling the power cord: no goodbye.
            print(f"\nlost power: offline after {vr.wait(presence='offline', seconds=60):.0f} s")
            ns("host", "ip link set eth0 up")
            ns("host", "ip route add default via 192.168.1.1", check=False)
            print(f"back: online after {vr.wait(connected=True, seconds=30):.1f} s")
            check(True, "off and on again")
            clean()
    print("\nFAILED: " + "; ".join(failures) if failures else "\nAll network tests passed")
    return bool(failures)


if __name__ == "__main__":
    try:
        sys.exit(main())
    finally:
        clean()
