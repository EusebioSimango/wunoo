#!/usr/bin/python3 -I
"""Makes this computer a wireless display called "Wunoo", for one phone, until you close the window.

    sudo python3 -I display.py [--fresh] [--catch]

The phone needs nothing: "Wireless DeX" on a Samsung, or what is called Cast, Smart View or Wireless display on others.

What it changes, and puts back at the end (also after Ctrl+C):
- tells the running Wi-Fi service to say "I am a display" (gone after a restart in any case)
- a direct Wi-Fi link to the one phone you say yes to, made by NetworkManager, never used for the internet
- one firewall rule, for direct links only
With --fresh it first restarts the Wi-Fi driver and service, so the Wi-Fi of this computer is away for up to a minute.
That helps if phones no longer find it. With --catch it begins with the mouse of the phone.
It installs nothing, and changes no file of the system.
"""

import ipaddress, os, pwd, re, shutil, signal, socket, struct, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
try:
    FOUND = sorted(n for n in os.listdir("/run/wpa_supplicant") if n.startswith("p2p-dev-"))
except OSError:
    FOUND = []
RTP, LIMIT, LINK = 41028, 900, "Wunoo display"
WFD = "000600111c44012c"  # a display, free, listens to port 7236
if os.geteuid() != 0:
    sys.exit("Start it with sudo.")
if not FOUND:
    sys.exit(
        "This computer has no Wi-Fi that can link directly, or it is off, or does not use wpa_supplicant. Nothing was changed."
    )
IF = FOUND[0]
CTRL = f"/run/wpa_supplicant/{IF}"
for program in ("nmcli", "iptables"):
    if not shutil.which(program):
        sys.exit(f"The program {program} is missing. Nothing was changed.")
user = pwd.getpwnam(os.environ.get("SUDO_USER") or sys.exit("Start it with sudo from your own account."))
if user.pw_uid == 0:
    sys.exit("Start it with sudo from your own account.")
if "--fresh" in sys.argv:
    driver = os.path.basename(os.path.realpath(f"/sys/class/net/{IF[8:]}/device/driver/module"))
    if not re.fullmatch(r"\w+", driver) or driver == "module":
        sys.exit("The driver of the Wi-Fi is not known. Nothing was changed.")
    print("Restarting the Wi-Fi driver, the Wi-Fi is away for up to a minute.", flush=True)
    signal.signal(signal.SIGINT, signal.SIG_IGN)  # not to be stopped halfway, without Wi-Fi
    try:
        subprocess.run(["modprobe", "-r", driver], check=True)
        time.sleep(1)
        subprocess.run(["systemctl", "restart", "wpa_supplicant"], check=True)
    except subprocess.CalledProcessError as e:
        print("That did not go as planned:", e, flush=True)
    finally:
        subprocess.run(["modprobe", driver])
        signal.signal(signal.SIGINT, signal.default_int_handler)
    for i in range(120):
        time.sleep(0.5)
        up = subprocess.run(
            ["nmcli", "-g", "GENERAL.STATE", "device", "show", IF[8:]], capture_output=True, text=True
        ).stdout
        if i > 5 and up.startswith("100") and os.path.exists(CTRL):
            print("The Wi-Fi is back.", flush=True)
            break
    else:
        sys.exit(
            "The Wi-Fi is not back after a minute. Turn Wi-Fi off and on in the menu of the computer; if that does not help, restart the computer."
        )
if not os.path.exists(CTRL):
    sys.exit(f"The Wi-Fi service has no {CTRL}. Nothing was changed.")
tmp = tempfile.mkdtemp(prefix="wunoo-display-", dir="/run")
undo, kids = [("temporary folder", lambda: shutil.rmtree(tmp, True))], []


class Wifi:
    def __init__(self, name):
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.s.bind(f"{tmp}/{name}")
        self.s.connect(CTRL)
        self.s.settimeout(3)
        self.events = []

    def ask(self, cmd):
        self.s.send(cmd.encode())
        while True:
            r = self.s.recv(8192).decode(errors="replace")
            if not r.startswith("<"):
                return r.strip()
            self.events.append(r)

    def must(self, cmd):
        r = self.ask(cmd)
        if "FAIL" in r or "UNKNOWN" in r:
            raise RuntimeError(
                f"the Wi-Fi service refused {cmd.split()[0]} {cmd.split()[1] if ' ' in cmd else ''}: {r}"
            )
        return r

    def event(self, wait):
        if self.events:
            return self.events.pop(0)
        self.s.settimeout(wait)
        try:
            return self.s.recv(8192).decode(errors="replace")
        except TimeoutError:
            return ""
        finally:
            self.s.settimeout(3)


def run(*c):
    subprocess.run(c, check=True, stdin=subprocess.DEVNULL)


def nm(*c, wait=10):
    p = subprocess.run(["nmcli", "-w", str(wait), *c], stdin=subprocess.DEVNULL, capture_output=True, text=True)
    return p.returncode, (p.stdout + p.stderr).strip()


def quietly(*c):
    subprocess.run(c, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def as_user(*c):
    env = {
        "HOME": user.pw_dir,
        "USER": user.pw_name,
        "PATH": "/usr/bin:/bin",
        "DISPLAY": os.environ.get("DISPLAY", ":1"),
        "XDG_RUNTIME_DIR": f"/run/user/{user.pw_uid}",
        "XAUTHORITY": os.environ.get("XAUTHORITY", f"/run/user/{user.pw_uid}/gdm/Xauthority"),
    }
    k = subprocess.Popen(
        c,
        stdin=subprocess.DEVNULL,
        env=env,
        cwd="/",
        user=user.pw_uid,
        group=user.pw_gid,
        extra_groups=os.getgrouplist(user.pw_name, user.pw_gid),
    )
    kids.append(k)
    return k


def nl80211(cmd, index):
    """Asks the kernel about a wireless interface: 5 looks, 8 removes. 0 if that went well."""

    def attr(kind, data):
        return struct.pack("HH", 4 + len(data), kind) + data + b"\0" * (-len(data) % 4)

    def call(s, family, flags, cmd, version, data):
        s.send(struct.pack("IHHII", 20 + len(data), family, flags, 1, 0) + struct.pack("BBH", cmd, version, 0) + data)
        return s.recv(65536)

    with socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 16) as s:
        s.settimeout(3)
        s.bind((0, 0))
        a = call(s, 16, 1, 3, 1, attr(2, b"nl80211\0"))
        at, family = 20, None
        while at + 4 <= len(a) and family is None:
            size, kind = struct.unpack_from("HH", a, at)
            family = struct.unpack_from("H", a, at + 4)[0] if kind == 1 else None
            at += max(4, (size + 3) & ~3)
        a = call(s, family, 5 if cmd == 8 else 1, cmd, 0, attr(3, struct.pack("I", index)))
        return struct.unpack_from("i", a, 16)[0] if struct.unpack_from("H", a, 4)[0] == 2 else 0


def leftovers():
    return [n for n in os.listdir("/sys/class/net") if n.startswith(IF.replace("p2p-dev-", "p2p-") + "-")]


def tidy():
    for n in leftovers():
        nl80211(8, socket.if_nametoindex(n))
        time.sleep(0.5)


def clean(text):
    return re.sub(r"[^\w .,()+-]", "", text)[:40] or "A phone without a name"


def stop(*_):
    raise KeyboardInterrupt


signal.signal(signal.SIGTERM, stop)
signal.signal(signal.SIGHUP, stop)


def main():
    if old := leftovers():
        tidy()
        print(
            (
                "Left over from the last time, removed now:"
                if not leftovers()
                else "Left over from the last time, could not be removed:"
            ),
            *old,
        )
    w = Wifi("c")
    undo.append(("listening for events", lambda: w.ask("DETACH")))
    w.must("ATTACH")
    undo.append(
        (
            "name of the display",
            lambda: (w.ask("SET device_name " + socket.gethostname()), w.ask("SET device_type 1-0050F204-1")),
        )
    )
    undo.append(("being a display", lambda: (w.ask("WFD_SUBELEM_SET 0 "), w.ask("SET wifi_display 0"))))
    undo.append(("being found", lambda: (w.ask("P2P_STOP_FIND"), w.ask("P2P_EXT_LISTEN"))))
    # A tap on the phone is enough then. Otherwise it asks for a PIN.
    ways = w.ask("GET config_methods")
    undo.append(("ways to connect", lambda: w.ask("SET config_methods " + ("" if "FAIL" in ways else ways))))
    w.must("SET config_methods virtual_push_button")
    w.must("SET device_name Wunoo")
    w.must("SET device_type 7-0050F204-1")
    w.must("SET wifi_display 1")
    w.must("WFD_SUBELEM_SET 0 " + WFD)
    w.ask("P2P_CANCEL")
    print(
        'This computer is a wireless display called "Wunoo" now.\nOn a Samsung: swipe down, hold "DeX", choose the wireless one, and tap "Wunoo".\nOn others: look for Cast or Wireless display in the settings.\nCtrl+C ends it.\n',
        flush=True,
    )
    end, who, turn, until, seen = time.time() + LIMIT, None, 0, 0, {}
    while time.time() < end and not who:
        if time.time() > until:
            # Phones look on channel 1, 6 and 11. Searching and only listening take turns.
            channel, only = (1, 6, 11)[turn // 2 % 3], turn % 2
            w.ask("P2P_STOP_FIND")
            one = w.ask(f"P2P_SET listen_channel {channel}")
            two = w.ask("P2P_LISTEN 7" if only else "P2P_FIND 12")
            if turn % 4 == 0 or "FAIL" in one + two:
                print(
                    time.strftime("%T"),
                    f"visible, channel {channel} ({one}, {two}), phones seen: {', '.join(seen.values()) or 'none yet'}",
                    flush=True,
                )
            turn += 1
            until = time.time() + (7 if only else 12)
        e = w.event(1)
        if m := re.search(r"P2P-DEVICE-FOUND ([0-9a-f:]{17}).* pri_dev_type=10-.*? name='([^']*)'", e):
            seen[m[1]] = clean(m[2])
        if m := re.search(r"P2P-(PROV-DISC-PBC-REQ|PROV-DISC-SHOW-PIN|GO-NEG-REQUEST) ([0-9a-f:]{17})", e):
            print(time.strftime("%T"), "asked:", m[1], flush=True)
            who = m[2]
    if not who:
        print("No phone asked.")
        return
    name = clean((re.search(r"^device_name=(.*)$", w.ask("P2P_PEER " + who), re.M) or [0, ""])[1])
    if input(f'"{name}" ({who}) wants to show its screen here. Let it? [y/N] ').strip().lower() != "y":
        print("No, then.")
        w.ask("P2P_REJECT " + who)
        return
    rule = ["INPUT", "-i", IF.replace("p2p-dev-", "p2p-")[:12] + "+", "-j", "ACCEPT"]
    undo.append(("firewall rule", lambda: quietly("iptables", "-D", *rule)))
    run("iptables", "-I", *rule)
    # NetworkManager closes direct links that it has not made itself.
    undo.append(("direct interface", lambda: (time.sleep(1), tidy())))
    undo.append(("direct link", lambda: (nm("connection", "down", LINK), nm("connection", "delete", LINK))))
    bad, out = nm(
        "connection",
        "add",
        "save",
        "no",
        "type",
        "wifi-p2p",
        "ifname",
        IF,
        "con-name",
        LINK,
        "autoconnect",
        "no",
        "wifi-p2p.peer",
        who,
        "wifi-p2p.wfd-ies",
        "0x" + WFD,
        "ipv4.method",
        "auto",
        "ipv4.never-default",
        "yes",
        "ipv4.ignore-auto-dns",
        "yes",
        "ipv6.method",
        "disabled",
    )
    if bad:
        raise RuntimeError(out[:200])
    w.ask("P2P_STOP_FIND")
    print(time.strftime("%T"), "connecting, this can take a minute", flush=True)
    bad, out = nm("connection", "up", LINK, wait=75)
    print(time.strftime("%T"), out[:200], flush=True)
    while w.event(0.1):
        pass
    if bad:
        return
    dev, own = (nm("-g", "GENERAL.IP-IFACE,IP4.ADDRESS", "device", "show", IF)[1].splitlines() + ["", ""])[:2]
    if not re.fullmatch(r"p2p-[\w-]{1,11}", dev) or not re.fullmatch(r"[\d.]+/\d+", own):
        raise RuntimeError(f"no address for the link: {clean(dev)} {clean(own)}")
    host = str(ipaddress.ip_interface(own).network[1])
    phone = host if own.split("/")[0] != host else None
    print(f"linked directly over {dev}, this computer is {own}, {'the guest' if phone else 'the host'}", flush=True)
    for _ in range(60):
        if phone:
            break
        time.sleep(0.5)
        leases = f"/var/lib/NetworkManager/dnsmasq-{dev}.leases"
        if os.path.exists(leases) and (l := open(leases).read().split()):
            phone = l[2]
    if not phone:
        print("The phone did not take an address.")
        return
    print("the phone is at", phone, flush=True)
    more = [a for a in sys.argv[1:] if a == "--catch"]
    print(
        "Mouse and keyboard work in the window. F9 changes between the quick mouse and the one of the phone. F11 fills the screen. Closing the window ends it.",
        flush=True,
    )
    as_user("python3", "-I", f"{HERE}/view.py", phone, "7236", str(RTP), "0", *more).wait()


try:
    main()
except KeyboardInterrupt:
    print("\nStopped.")
except Exception as e:
    print("It did not work:", e)
finally:
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    for k in kids:
        if k.poll() is None:
            k.terminate()
    for what, f in reversed(undo):
        try:
            f()
        except Exception as e:
            print(f"could not undo ({what}): {e}")
    left = leftovers() + (
        ["the connection in NetworkManager"] if LINK in nm("-g", "NAME", "connection")[1].splitlines() else []
    )
    print("Still there: " + ", ".join(left) if left else "Checked: nothing of it is left.")
