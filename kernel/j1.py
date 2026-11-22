#!/usr/bin/env python3
"""ampliacion.md, J1: the host's side of kernel/j1.sh (Hélix's browser), with the standard library
only.

  j1.py serve <system> <serial log> <capture.pcap> <events.json> <pki folder>
      The machine outside, in the builder container, while one system boots (QEMU's user network:
      the guest is 10.0.2.15, reaches the container's own 127.0.0.1 at 10.0.2.2, and QEMU's DNS at
      10.0.2.3 asks the container's resolver, which kernel/j1.sh makes this one):
      - HTTPS on 127.0.0.1: port 443 with a good certificate for helix-prueba.lan, 8443 with one of
        another name (otro-nombre.lan) and 9443 with one of helix-prueba.lan that expired; every
        TLS handshake (done, or cut and how) and every HTTP request, by port;
      - the pages: / ("Hélix: página de prueba", a link "Siguiente" to /segunda, with a ping that
        must never come), /segunda ("Hélix: segunda página", a link to /descarga) and /descarga,
        256 KiB of fixed bytes as an attachment (helix-prueba.bin);
      - DNS on 127.0.0.1:53/udp, as N15's: helix-prueba.lan is 10.0.2.2, any other name NXDOMAIN;
        every question noted;
      - the serial log, watched: the host's time of the lines that matter, and how far the capture
        had got at each (J1.4's phases).
      What it saw goes to events.json, at every change; it ends at SIGTERM.
  j1.py inject <qmp socket> <serial log> <screenshots prefix> [seconds [QEMU's pid]]
      The person, through QEMU's QMP: each time the boot says "J1 shot N", the screenshot
      PREFIX-N.ppm, then the next step's input with the keyboard and the tablet (the address bar
      with Ctrl+L, a click on a link or a button, the pointer to a neutral place after each
      click), then F11 (F12 after the last, and F12 again after shot 10: the end waits for it).
      And whenever Hélix says "HELIX-J1: approve N",
      Ctrl+Alt+H, A and Esc at the person's console.
  j1.py judge <hélix serial> <hélix events> <hélix pcap> <hélix prefix> <linux serial> <linux events> <linux pcap> <linux prefix>
      J1.1 to J1.4: a line "J1 J1.n ...: PASS|FAIL (...)" each, and whether every line "J1 ..." of
      the steps is the same on both. Exits with 0 only if all of them pass.
  j1.py pages <folder>
      The pages and the file, as served, for kernel/j1-host.py.
"""
import hashlib
import json
import os
import signal
import socket
import ssl
import struct
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n15 import dns_answer, read_pcap  # noqa: E402

NAME = "helix-prueba.lan"
GUEST = "10.0.2.15"
GATEWAY = "10.0.2.2"
QEMU_DNS = "10.0.2.3"
GUEST_MAC = bytes.fromhex("525400123456")
PORTS = {443: "good", 8443: "other", 9443: "expired"}
DNS_PORT = 53
BASE = f"https://{NAME}/"
WRONG_NAME = f"https://{NAME}:8443/"
EXPIRED = f"https://{NAME}:9443/"
TITLE1 = "Hélix: página de prueba"
TITLE2 = "Hélix: segunda página"
WARNING = "Conexión no segura"
OFFLINE = "Sin conexión"
DOWNLOAD_NAME = "helix-prueba.bin"
DOWNLOAD_SIZE = 256 << 10
# Where the links are on both pages, in the page (the CSS below): the same box.
LINK = (48, 200, 240, 48)
# Where the pointer waits after each click: the screen's ground, outside every window.
NEUTRAL = (6, 794)

STYLE = ("<style>html,body{margin:0;background:#fdfaf3;color:#1d2735;font-family:sans-serif}"
         "h1{position:absolute;left:48px;top:40px;margin:0;font-size:28px}"
         "p{position:absolute;left:48px;top:96px;margin:0;width:560px;font-size:16px;line-height:24px}"
         "a.big{position:absolute;left:48px;top:200px;width:240px;height:48px;line-height:48px;background:#2d6cdf;"
         "color:#ffffff;text-align:center;text-decoration:none;font-size:18px}</style>")
PAGE1 = ("<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\"><title>" + TITLE1 + "</title>" + STYLE
         + "</head><body><h1>Una página de prueba</h1><p>Servida por HTTPS desde fuera de la máquina, con un certificado "
           "de la autoridad de prueba.</p><a class=\"big\" id=\"next\" href=\"/segunda\" ping=\"/ping\">Siguiente</a>"
           "</body></html>").encode()
PAGE2 = ("<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\"><title>" + TITLE2 + "</title>" + STYLE
         + "</head><body><h1>La segunda página</h1><p>Has llegado con un enlace. Atrás y Adelante la vuelven a "
           "traer.</p><a class=\"big\" id=\"file\" href=\"/descarga\">Descargar el fichero</a></body></html>").encode()


def download_bytes():
    """256 KiB from a fixed seed: the same bytes every time, anywhere."""
    out = bytearray()
    n = 0
    while len(out) < DOWNLOAD_SIZE:
        out += hashlib.sha256(b"helix J1 download %d" % n).digest()
        n += 1
    return bytes(out[:DOWNLOAD_SIZE])


DOWNLOAD = download_bytes()
DOWNLOAD_SHA256 = hashlib.sha256(DOWNLOAD).hexdigest()


def page_for(path):
    """(status, headers, body) for a GET of `path`."""
    if path == "/":
        return 200, [("Content-Type", "text/html; charset=utf-8")], PAGE1
    if path == "/segunda":
        return 200, [("Content-Type", "text/html; charset=utf-8")], PAGE2
    if path == "/descarga":
        return 200, [("Content-Type", "application/octet-stream"),
                     ("Content-Disposition", f"attachment; filename=\"{DOWNLOAD_NAME}\"")], DOWNLOAD
    return 404, [("Content-Type", "text/plain; charset=utf-8")], b"not here\n"


# --- the machine outside -------------------------------------------------------------------


class Outside:
    """What the machine outside saw, written to events.json at every change."""

    def __init__(self, system, serial, pcap, out):
        self.system, self.serial, self.pcap, self.out = system, serial, pcap, out
        self.lock = threading.Lock()
        self.stop = threading.Event()
        self.state = {"system": system, "started": time.time(), "events": {}, "tls": [], "requests": [], "dns": []}

    def save(self):
        # One at a time, write and rename (two at once lost the file, and the connection whose
        # thread was saving: on the host, it reset a page's load); never fatal to a connection.
        with self.lock:
            text = json.dumps(self.state, indent=1)
            tmp = self.out + ".tmp"
            try:
                with open(tmp, "w", encoding="utf-8") as f:
                    f.write(text)
                os.replace(tmp, self.out)
            except OSError as e:
                print(f"[j1] {self.system}: could not save {self.out}: {e}", flush=True)

    def pcap_size(self):
        try:
            return os.path.getsize(self.pcap)
        except OSError:
            return 0

    def event(self, name, line=None):
        """The first time `name` happens: the host's time, and how far the capture had got."""
        with self.lock:
            if name in self.state["events"]:
                return
            self.state["events"][name] = {"t": time.time(), "pcap": self.pcap_size(), "line": line}
        print(f"[j1] {self.system}: {name}" + (f": {line}" if line else ""), flush=True)
        self.save()

    def note(self, key, value):
        with self.lock:
            self.state[key].append(value)
        self.save()

    def watch(self):
        """The serial log, every 20 ms: the lines that mark J1.4's phases, with the host's time."""
        offset, partial = 0, b""
        while not self.stop.is_set():
            if os.path.exists(self.serial):
                self.event("qemu")
                # A read can fail while QEMU writes (ENODATA, on Docker Desktop's shared folder in the
                # first boot): it is tried again, from where it was.
                try:
                    with open(self.serial, "rb") as f:
                        f.seek(offset)
                        data = f.read()
                except OSError:
                    time.sleep(0.05)
                    continue
                offset += len(data)
                *lines, partial = (partial + data).split(b"\n")
                for raw in lines:
                    line = raw.strip(b"\r").decode("utf-8", "replace")
                    if "HELIX-KERNEL" in line or "HELIX-J1-LINUX" in line:
                        self.event("kernel", line)
                    if "HELIX-J1: approve 1" in line or "HELIX-J1-LINUX: turning the network on" in line:
                        self.event("network on", line)
                    if line == "J1 mark quiet from":
                        self.event("quiet from", line)
                    if line == "J1 mark quiet to":
                        self.event("quiet to", line)
                    if line.startswith("HELIX-KERNEL: PASS") or line.startswith("HELIX-KERNEL: FAIL") or "HELIX-J1-LINUX: done" in line:
                        self.event("verdict", line)
            time.sleep(0.02)

    def dns(self, sock):
        sock.settimeout(0.5)
        while not self.stop.is_set():
            try:
                query, peer = sock.recvfrom(2048)
            except socket.timeout:
                continue
            except OSError:
                return
            reply, name, qtype, rcode = dns_answer(query)
            if reply is not None:
                sock.sendto(reply, peer)
            self.note("dns", {"t": time.time(), "name": name, "type": qtype, "rcode": rcode})


def read_request(conn):
    """One HTTP request off a TLS connection: (method, path, headers) or None when it closes."""
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = conn.recv(4096)
        if not chunk:
            return None
        data += chunk
        if len(data) > 65536:
            return None
    head, rest = data.split(b"\r\n\r\n", 1)
    lines = head.decode("latin-1").split("\r\n")
    parts = lines[0].split(" ")
    if len(parts) < 3:
        return None
    headers = {}
    for line in lines[1:]:
        if ":" in line:
            k, v = line.split(":", 1)
            headers[k.strip().lower()] = v.strip()
    need = int(headers.get("content-length", "0") or 0)
    while len(rest) < need:
        chunk = conn.recv(4096)
        if not chunk:
            break
        rest += chunk
    return parts[0], parts[1], headers


def serve_https(outside, port, cert, key, ready):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("127.0.0.1", port))
    sock.listen(16)
    sock.settimeout(0.5)
    ready.set()

    def one(raw):
        raw.settimeout(60)
        conn = ctx.wrap_socket(raw, server_side=True, do_handshake_on_connect=False)
        try:
            conn.do_handshake()
        except (ssl.SSLError, OSError) as e:
            outside.note("tls", {"t": time.time(), "port": port, "done": False, "why": f"{type(e).__name__}: {e}"})
            raw.close()
            return
        outside.note("tls", {"t": time.time(), "port": port, "done": True, "version": conn.version(),
                             "cipher": (conn.cipher() or ("",))[0]})
        try:
            while True:
                req = read_request(conn)
                if req is None:
                    break
                method, path, headers = req
                status, extra, body = page_for(path) if method in ("GET", "HEAD") else (405, [], b"")
                outside.note("requests", {"t": time.time(), "port": port, "method": method, "path": path, "status": status,
                                          "agent": headers.get("user-agent", ""), "ping": headers.get("ping-to", "")})
                head = [f"HTTP/1.1 {status} {'OK' if status == 200 else 'No'}", f"Content-Length: {len(body)}",
                        "Cache-Control: no-store"] + [f"{k}: {v}" for k, v in extra]
                conn.sendall(("\r\n".join(head) + "\r\n\r\n").encode("latin-1") + (body if method == "GET" else b""))
                if headers.get("connection", "").lower() == "close":
                    break
        except (ssl.SSLError, OSError):
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    while not outside.stop.is_set():
        try:
            raw, _ = sock.accept()
        except socket.timeout:
            continue
        except OSError:
            return
        threading.Thread(target=one, args=(raw,), daemon=True).start()
    sock.close()


def start_servers(outside, pki, dns=True):
    started = []
    for port, which in PORTS.items():
        ready = threading.Event()
        threading.Thread(target=serve_https, args=(outside, port, f"{pki}/{which}.pem", f"{pki}/{which}.key", ready),
                         daemon=True).start()
        started.append(ready)
    for r in started:
        r.wait(10)
    if dns:
        udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        udp.bind(("127.0.0.1", DNS_PORT))
        threading.Thread(target=outside.dns, args=(udp,), daemon=True).start()


def serve(system, serial, pcap, out, pki):
    outside = Outside(system, serial, pcap, out)
    start_servers(outside, pki)
    threading.Thread(target=outside.watch, daemon=True).start()
    signal.signal(signal.SIGTERM, lambda *_: outside.stop.set())
    signal.signal(signal.SIGINT, lambda *_: outside.stop.set())
    outside.save()
    print(f"[j1] {system}: listening: HTTPS on 127.0.0.1:443 (good), 8443 (another name), 9443 (expired); DNS on "
          f"127.0.0.1:{DNS_PORT}/udp ({NAME} is {GATEWAY}); the download's SHA-256 {DOWNLOAD_SHA256}", flush=True)
    while not outside.stop.wait(0.5):
        pass
    outside.event("exit")
    outside.save()
    return 0


# --- the person, through QMP ---------------------------------------------------------------


QCODES = {":": ["shift", "semicolon"], "/": ["slash"], ".": ["dot"], "-": ["minus"]}


def type_text(q, keys, text):
    for c in text:
        keys(q, QCODES.get(c, [c]))


def j1_lines(path):
    out = []
    try:
        data = open(path, "rb").read()
    except OSError:
        return out
    for raw in data.split(b"\n"):
        line = raw.strip(b"\r").decode("utf-8", "replace")
        if line.startswith("J1 "):
            out.append(line)
    return out


def where(lines):
    """The screen's size, the browser's last window (x, y, w, h) and its last geometry (a dict of
    name -> (x, y, w, h), in the window)."""
    size, win, geometry = None, None, {}
    for line in lines:
        if "helix-display: ready on" in line and "the screen " in line:
            size = tuple(map(int, line.split("the screen ")[1].split(",")[0].strip().split("x")))
        if "helix-display: window helix-web at " in line:
            at, wh = line.split(" at ")[1].split(", ")
            x, y = map(int, at.split(","))
            w, h = map(int, wh.split("x"))
            win = (x, y, w, h)
        if "helix-web: geometry: " in line:
            geometry = {}
            for part in line.split("helix-web: geometry: ")[1].split("; "):
                name, xy, wh = part.split(" ")
                x, y = map(int, xy.split(","))
                w, h = map(int, wh.split("x"))
                geometry[name] = (x, y, w, h)
    return size, win, geometry


def inject(qmp, serial, prefix, seconds=7200, qemu=None):
    from n12 import Qmp, keys, wait_for  # noqa: E402
    from n13 import click, pointer  # noqa: E402
    from p1 import press  # noqa: E402

    q = Qmp(qmp)
    end = time.time() + seconds
    approved = 0

    def gone():
        """Whether QEMU ended (a guest that panicked, say): nothing more will come."""
        if qemu is None:
            return False
        try:
            os.kill(qemu, 0)
        except OSError:
            return True
        return False

    def look():
        nonlocal approved
        try:
            text = open(serial, "rb").read().decode("utf-8", "replace")
        except OSError:
            return
        if f"HELIX-J1: approve {approved + 1}" in text:
            time.sleep(1)
            press(q, "ctrl", "alt", "h")
            for key in ("a", "esc"):
                press(q, key)
            approved += 1
            print(f"[j1] the person approved proposal {approved} at her console", flush=True)

    def center(box, at=(0, 0)):
        x, y, w, h = box
        return at[0] + x + w // 2, at[1] + y + h // 2

    def address(size, url, last=False):
        keys(q, ["ctrl", "l"])
        time.sleep(0.5)
        type_text(q, keys, url)
        keys(q, ["ret"])
        time.sleep(1)
        keys(q, ["f12" if last else "f11"])

    for n in range(1, 11):
        said = None
        while time.time() < end and not said and not gone():
            look()
            said = wait_for(serial, f"J1 shot {n}", 2) or wait_for(serial, "HELIX-KERNEL: PASS", 0.1) \
                or wait_for(serial, "HELIX-KERNEL: FAIL", 0.1) or wait_for(serial, "HELIX-J1-LINUX: done", 0.1)
        if not said or not said.startswith("J1 shot"):
            print(f"[j1] the boot never said \"J1 shot {n}\" ({said or 'it did not end either'})")
            return 1
        q.call("screendump", filename=f"{prefix}-{n}.ppm")
        time.sleep(1)
        size, win, geometry = where(j1_lines(serial))
        if not size or not win or "view" not in geometry:
            print(f"[j1] the boot did not say where the screen, the window and the page are ({size}, {win}, {geometry})")
            return 1
        at = win[:2]
        view = geometry["view"]
        link = center((view[0] + LINK[0], view[1] + LINK[1], LINK[2], LINK[3]), at)
        did = ""
        if n in (1, 3):
            pointer(q, size, *NEUTRAL)
            address(size, BASE)
            did = f"Ctrl+L, {BASE}, Enter"
        elif n in (4, 7):
            pointer(q, size, *link)
            click(q)
            time.sleep(0.5)
            pointer(q, size, *NEUTRAL)
            keys(q, ["f11"])
            did = f"a click on the link at {link}"
        elif n in (5, 6):
            button = center(geometry["back" if n == 5 else "forward"], at)
            pointer(q, size, *button)
            click(q)
            time.sleep(0.5)
            pointer(q, size, *NEUTRAL)
            keys(q, ["f11"])
            did = f"a click on {'Atrás' if n == 5 else 'Adelante'} at {button}"
        elif n == 8:
            address(size, WRONG_NAME)
            did = f"Ctrl+L, {WRONG_NAME}, Enter"
        elif n == 9:
            address(size, EXPIRED, last=True)
            did = f"Ctrl+L, {EXPIRED}, Enter"
        elif n == 10:
            keys(q, ["f12"])
            did = "F12"
        print(f"[j1] shot {n} taken" + (f"; {did}" if did else ""), flush=True)
    return 0


# --- the judge -----------------------------------------------------------------------------


def classify(frame):
    """What a frame is, for J1.4: dhcp, arp, dns (to QEMU's DNS), https (to 10.0.2.2:443, 8443 or
    9443), ipv6, or other (with what it is)."""
    d = frame.data
    try:
        etype = struct.unpack(">H", d[12:14])[0]
        if etype == 0x0806:
            return "arp", "ARP"
        if etype == 0x86DD:
            return "ipv6", "IPv6"
        if etype != 0x0800:
            return "other", f"EtherType {etype:#06x}"
        ihl = (d[14] & 0x0F) * 4
        proto = d[23]
        src, dst = socket.inet_ntoa(d[26:30]), socket.inet_ntoa(d[30:34])
        l4 = d[14 + ihl:]
        remote = dst if frame.from_guest else src
        if proto == 17:
            sport, dport = struct.unpack(">HH", l4[0:4])
            if {sport, dport} == {67, 68}:
                return "dhcp", "DHCP"
            rport = dport if frame.from_guest else sport
            if remote == QEMU_DNS and rport == DNS_PORT:
                return "dns", f"DNS {src}:{sport} > {dst}:{dport}"
            return "other", f"UDP {src}:{sport} > {dst}:{dport}"
        if proto == 6:
            sport, dport = struct.unpack(">HH", l4[0:4])
            rport = dport if frame.from_guest else sport
            if remote == GATEWAY and rport in PORTS:
                return "https", f"TCP to {GATEWAY}:{rport}"
            return "other", f"TCP {src}:{sport} > {dst}:{dport}"
        if proto == 1:
            return "other", f"ICMP type {l4[0]} {src} > {dst}"
        return "other", f"IP protocol {proto} {src} > {dst}"
    except (IndexError, struct.error, OSError):
        return "other", "too short to read"


def tally(frames):
    seen = {}
    for f in frames:
        kind, detail = classify(f)
        key = detail if kind == "other" else kind
        seen[key] = seen.get(key, 0) + 1
    return ", ".join(f"{k} {v}" for k, v in sorted(seen.items())) or "none"


class System:
    def __init__(self, name, serial, events, pcap, prefix):
        self.name, self.prefix = name, prefix
        self.lines = j1_lines(serial)
        try:
            self.all = [r.strip(b"\r").decode("utf-8", "replace") for r in open(serial, "rb").read().split(b"\n")]
        except OSError:
            self.all = []
        try:
            with open(events, encoding="utf-8") as f:
                self.state = json.load(f)
        except (OSError, ValueError):
            self.state = {}
        self.events = self.state.get("events", {})
        self.frames = read_pcap(pcap)

    def steps(self):
        """The lines of each step: those before "J1 shot 1", between it and "J1 shot 2"..."""
        out, cur = [], []
        for line in self.lines:
            if line.startswith("J1 shot "):
                out.append(cur)
                cur = []
            else:
                cur.append(line)
        out.append(cur)
        return out

    def loaded(self):
        """The pages helix-web said it loaded, in order: (uri, title)."""
        out = []
        for line in self.lines:
            if "helix-web: loaded: " in line:
                uri, _, title = line.split("helix-web: loaded: ", 1)[1].partition(" | ")
                out.append((uri, title))
        return out

    def shot(self, n):
        from n12 import ppm  # noqa: E402
        path = f"{self.prefix}-{n}.ppm"
        return ppm(path) if os.path.exists(path) else None

    def content(self, n):
        """Screenshot n cut to the page (helix-web's view, where its window was then)."""
        shot = self.shot(n)
        steps = self.steps()
        if shot is None or n > len(steps):
            return None
        _, win, geometry = where([l for s in steps[:n] for l in s])
        if not win or "view" not in geometry:
            return None
        w, h, px = shot
        x0, y0 = win[0] + geometry["view"][0], win[1] + geometry["view"][1]
        vw, vh = geometry["view"][2], geometry["view"][3]
        rows = []
        for y in range(max(0, y0), min(h, y0 + vh)):
            a = (y * w + max(0, x0)) * 3
            rows.append(px[a:a + (min(w, x0 + vw) - max(0, x0)) * 3])
        return b"".join(rows)

    def phases(self):
        """J1.4's phases of the capture, the guest's frames only: off (from the kernel's first line
        to when the network is turned on), on (to the quiet's start), the quiet (the browser opened
        again with the network on and its blank page), and the pages (the rest). Before the kernel's
        first line, the firmware's."""
        def at(name):
            return self.events.get(name, {}).get("pcap")
        guest = [f for f in (self.frames or []) if f.from_guest]
        kernel, on, start, stop = at("kernel") or 24, at("network on"), at("quiet from"), at("quiet to")
        firmware = [f for f in guest if f.end <= kernel]
        off = [f for f in guest if kernel < f.end <= (on or 1 << 62)]
        if on is None or start is None or stop is None:
            return firmware, off, None, None, None
        return (firmware, off, [f for f in guest if on < f.end <= start], [f for f in guest if start < f.end <= stop],
                [f for f in guest if f.end > stop])


def verdict(n, title, good, detail):
    print(f"J1 J1.{n} {title}: {'PASS' if good else 'FAIL'} ({detail})")
    return good


def windows_title(system, step):
    """The browser's title as helix-display's list said it in a step."""
    for line in system.steps()[step - 1] if step <= len(system.steps()) else []:
        if line.startswith("J1 list: window ") and " helix-web " in line:
            return line.split(" helix-web ", 1)[1].replace("%20", " ")
    return None


def judge(hs, he, hp, hx, ls, le, lp, lx):
    h, l = System("Hélix", hs, he, hp, hx), System("Linux", ls, le, lp, lx)
    fine = True
    # The steps' lines, the same on both.
    same_lines = h.lines == l.lines and len(h.lines) > 0
    first = next((i for i, (a, b) in enumerate(zip(h.lines, l.lines)) if a != b), min(len(h.lines), len(l.lines)))
    print(f"J1 lines: the {len(h.lines)} lines \"J1 ...\" of Hélix and the {len(l.lines)} of Linux are the same: "
          f"{'yes' if same_lines else 'NO'}")
    if not same_lines:
        print(f"J1 lines:   first difference, line {first + 1}: Hélix {h.lines[first] if first < len(h.lines) else '(none)'!r}, "
              f"Linux {l.lines[first] if first < len(l.lines) else '(none)'!r}")
    whole = {n: h.shot(n) is not None and h.shot(n) == l.shot(n) for n in range(1, 11)}
    page = {n: h.content(n) is not None and h.content(n) == l.content(n) for n in range(1, 11)}
    print(f"J1 shots: the page (cut) the same on both: {[n for n in page if page[n]]}; the whole screen the same: "
          f"{[n for n in whole if whole[n]]}")

    # J1.1
    hl, ll = h.loaded(), l.loaded()
    first_page = (BASE, TITLE1)
    t1h, t1l = windows_title(h, 4), windows_title(l, 4)
    c1 = first_page in hl and first_page in ll and t1h == TITLE1 and t1l == TITLE1 and page[4]
    fine &= verdict(1, "a page", c1, f"loaded {BASE} with the title {TITLE1!r} on Hélix: {first_page in hl}, on Linux: "
                    f"{first_page in ll}; the window's title, from helix-display: Hélix {t1h!r}, Linux {t1l!r}; screenshot 4 "
                    f"cut to the page the same: {page[4]} (the whole screen: {whole[4]})")

    # J1.2: the page each of the steps page, link, back and forward ended on (screenshots 4 to 7).
    def titles(s):
        out = []
        for step in s.steps()[3:7]:
            pages = [l.split(" | ", 1)[1] for l in step if "helix-web: loaded: " in l and " | " in l]
            out.append(pages[-1] if pages else None)
        return out
    want = [TITLE1, TITLE2, TITLE1, TITLE2]
    th, tl = titles(h), titles(l)

    def got(s):
        for line in s.lines:
            if line.startswith("J1 download: ") and DOWNLOAD_NAME in line:
                return line.split("J1 download: ", 1)[1]
        return ""
    dh, dl = got(h), got(l)
    right = f"{DOWNLOAD_SHA256}  " in dh and f"{DOWNLOAD_SHA256}  " in dl
    c2 = th == want and tl == want and right
    fine &= verdict(2, "browsing", c2, f"the titles in order, Hélix {th}, Linux {tl} (want {want}); in ~/Descargas, "
                    f"Hélix {dh!r}, Linux {dl!r} (want {DOWNLOAD_SHA256})")

    # J1.3
    def warned(s, uri):
        return (uri, WARNING) in s.loaded()

    def port_saw(s, port):
        tls = [t for t in s.state.get("tls", []) if t["port"] == port]
        reqs = [r for r in s.state.get("requests", []) if r["port"] == port]
        return len([t for t in tls if not t["done"]]), len([t for t in tls if t["done"]]), len(reqs)

    parts = []
    good3 = True
    for s in (h, l):
        for uri, port, why in ((WRONG_NAME, 8443, "bad-identity"), (EXPIRED, 9443, "expired")):
            cut, done, reqs = port_saw(s, port)
            said = any(f"helix-web: tls error: {uri}: " in x and why in x for x in s.lines)
            ok = warned(s, uri) and said and cut >= 1 and reqs == 0
            good3 &= ok
            parts.append(f"{s.name} {port}: the warning {warned(s, uri)}, it said {why} {said}, handshakes cut {cut}, "
                         f"done {done}, HTTP requests {reqs}")
    c3 = good3 and page[9] and page[10]
    fine &= verdict(3, "a bad certificate", c3, "; ".join(parts) + f"; screenshots 9 and 10 cut to the page the same: "
                    f"{page[9]}, {page[10]}")

    # J1.4
    detail = []
    good4 = h.frames is not None
    if h.frames is not None:
        firmware, off, on, quiet, pages = h.phases()
        said_off = next((x for x in h.all if "HELIX-J1: before the network was on" in x), "")
        quiet_bad = [f for f in (quiet or []) if classify(f)[0] not in ("dhcp", "arp")]
        on_bad = [f for f in (on or []) if classify(f)[0] not in ("dhcp", "arp")]
        pages_bad = [f for f in (pages or []) if classify(f)[0] not in ("dhcp", "arp", "dns", "https")]
        offline = (BASE, OFFLINE) in h.loaded()
        good4 &= offline and not off and on is not None and not on_bad and not quiet_bad and not pages_bad \
            and "sent 0 frames" in said_off
        detail.append(f"«{OFFLINE}» with the network not approved: {offline}; from the kernel's start to the approval, "
                      f"frames from the guest: {len(off)} ({tally(off)}; the kernel: {said_off.split(': ', 1)[-1] or 'nothing said'}); "
                      f"then until the browser opened again: {tally(on or [])}; with the browser and its blank page, "
                      f"the network on: {tally(quiet or [])}" + (" (NOT only DHCP and ARP)" if quiet_bad else "")
                      + f"; with the pages: {tally(pages or [])}" + (" (NOT only DNS, HTTPS, DHCP, ARP)" if pages_bad else "")
                      + f"; the firmware's, not judged: {len(firmware)}")
    names = sorted({d["name"] for s in (h, l) for d in s.state.get("dns", [])})
    pings = [r for s in (h, l) for r in s.state.get("requests", []) if r["path"] == "/ping"]
    good4 &= names == [NAME] and not pings
    detail.append(f"names the DNS outside heard: {names}; the link's ping reached the server: {len(pings)} time(s)")
    if l.frames is not None:
        lf, loff, lon, lquiet, lpages = l.phases()
        detail.append(f"Linux, not judged: off {tally(loff)}; quiet {tally(lquiet or [])}; pages {tally(lpages or [])}")
    fine &= verdict(4, "no network, nothing", good4, "; ".join(detail))
    fine &= same_lines
    return 0 if fine else 1


def pages(folder):
    os.makedirs(folder, exist_ok=True)
    for name, data in (("index.html", PAGE1), ("segunda.html", PAGE2), (DOWNLOAD_NAME, DOWNLOAD)):
        with open(os.path.join(folder, name), "wb") as f:
            f.write(data)
    print(f"[j1] {folder}: the pages, and {DOWNLOAD_NAME} ({DOWNLOAD_SHA256})")
    return 0


def main():
    a = sys.argv
    if len(a) == 7 and a[1] == "serve":
        return serve(*a[2:])
    if len(a) >= 5 and a[1] == "inject":
        return inject(a[2], a[3], a[4], int(a[5]) if len(a) > 5 else 7200, int(a[6]) if len(a) > 6 else None)
    if len(a) == 10 and a[1] == "judge":
        return judge(*a[2:])
    if len(a) == 3 and a[1] == "pages":
        return pages(a[2])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
