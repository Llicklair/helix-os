#!/usr/bin/env python3
"""ampliacion.md, J1, on the host (kernel/j1-host.sh runs it in a container): helix-web on
helix-display, against the HTTPS servers of kernel/j1.py, without QEMU. The screen is a file
(HELIX_DISPLAY_FB_FILE) and the keyboard and the mouse a FIFO (HELIX_DISPLAY_INPUT), as in
kernel/c1-host.py; the screenshots go to OUT as PNG files.

  j1-host.py HELIX-DISPLAY HELIX-WEB PKI-FOLDER OUT-FOLDER [offline]

With "offline" (a container without a network: no default route) it only opens the address and
looks for «Sin conexión». Each check says one line, "J1-HOST name: ok|NO — what it saw"; it exits
with 0 only if all are ok.
"""
import hashlib
import os
import struct
import subprocess
import sys
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import j1  # noqa: E402

W, H = 1280, 800
RUN = "/tmp/j1run"
FB = "/tmp/j1fb"
FIFO = "/tmp/j1in"
LOG = "/tmp/j1display.log"
WEB_LOG = "/tmp/j1web.log"
HOME = "/tmp/home"
KEYS = {c: k for k, c in enumerate("1234567890-", 2)}
KEYS.update({c: k for k, c in enumerate("qwertyuiop", 16)})
KEYS.update({c: k for k, c in enumerate("asdfghjkl;", 30)})
KEYS.update({c: k for k, c in enumerate("zxcvbnm,./", 44)})
SHIFTED = {":": ";"}
SHIFT, CTRL, ENTER, F11 = 42, 29, 28, 87

passed = []


def check(name, ok, detail):
    print(f"J1-HOST {name}: {'ok' if ok else 'NO'} — {detail}", flush=True)
    passed.append(bool(ok))


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def wait_for(path, text, count=1, seconds=60):
    end = time.time() + seconds
    while time.time() < end:
        if read(path).count(text) >= count:
            return True
        time.sleep(0.2)
    return False


def png(path):
    with open(FB, "rb") as f:
        data = f.read(W * H * 4)
    rows = b"".join(b"\0" + bytes(c for i in range(W) for c in (data[(y * W + i) * 4 + 2], data[(y * W + i) * 4 + 1],
                                                                     data[(y * W + i) * 4])) for y in range(H))

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


class Display:
    def __init__(self, binary):
        self.binary = binary
        os.makedirs(RUN, mode=0o700, exist_ok=True)
        if not os.path.exists(FIFO):
            os.mkfifo(FIFO)
        self.env = dict(os.environ, XDG_RUNTIME_DIR=RUN, WAYLAND_DISPLAY="wayland-0")
        env = dict(self.env, HELIX_DISPLAY_FB_FILE=f"{FB}:{W}x{H}", HELIX_DISPLAY_INPUT=FIFO)
        self.p = subprocess.Popen([binary], stdout=open(LOG, "w"), stderr=subprocess.STDOUT, env=env)
        if not wait_for(LOG, "ready on", seconds=15):
            raise SystemExit("helix-display did not start: " + read(LOG))
        self.fifo = open(FIFO, "wb", buffering=0)

    def ev(self, kind, code, value):
        self.fifo.write(struct.pack("<qqHHi", 0, 0, kind, code, value))

    def syn(self):
        self.ev(0, 0, 0)
        time.sleep(0.04)

    def move(self, x, y):
        self.ev(3, 0, -(-x * 32768 // W))
        self.ev(3, 1, -(-y * 32768 // H))
        self.syn()

    def click(self, x, y):
        self.move(x, y)
        for down in (1, 0):
            self.ev(1, 0x110, down)
            self.syn()
        time.sleep(0.3)

    def key(self, code, down):
        self.ev(1, code, 1 if down else 0)
        self.syn()

    def tap(self, *codes):
        for c in codes:
            self.key(c, True)
        for c in reversed(codes):
            self.key(c, False)

    def type(self, text):
        for c in text:
            if c in SHIFTED:
                self.tap(SHIFT, KEYS[SHIFTED[c]])
            else:
                self.tap(KEYS[c])

    def ctl(self, order):
        r = subprocess.run([self.binary, "ctl", *order.split()], env=self.env, capture_output=True, text=True, timeout=10)
        return r.stdout.splitlines()


def lines_from(path, start):
    return read(path).splitlines()[start:]


def main():
    display, web, pki, out = sys.argv[1:5]
    offline = len(sys.argv) > 5 and sys.argv[5] == "offline"
    os.makedirs(out, exist_ok=True)
    with open("/etc/hosts", "a") as f:
        f.write(f"127.0.0.1 {j1.NAME}\n")
    outside = j1.Outside("host", "/nonexistent", "/nonexistent", f"{out}/events.json")
    j1.start_servers(outside, pki, dns=False)
    d = Display(display)
    os.makedirs(f"{HOME}/.config/helix-web", exist_ok=True)
    with open(f"{pki}/ca.pem", "rb") as a, open(f"{HOME}/.config/helix-web/anchors.pem", "wb") as b:
        b.write(a.read())
    env = dict(d.env, HOME=HOME, HELIX_WEB_TEST="1", HELIX_WEB_LOG=WEB_LOG, TZ="UTC")
    p = subprocess.Popen([web], stdout=subprocess.DEVNULL, stderr=open(f"{out}/web.err", "w"), env=env)
    ready = wait_for(WEB_LOG, "helix-web: ready", seconds=60) and wait_for(LOG, "window helix-web at", seconds=10)
    time.sleep(2)
    png(f"{out}/1-start.png")
    check("start", ready, f"{read(LOG).count('window helix-web at')} window; {[l for l in read(WEB_LOG).splitlines()][:8]}")
    d.move(*j1.NEUTRAL)

    def go(url, wait, name, shot):
        n = len(read(WEB_LOG).splitlines())
        d.tap(CTRL, KEYS["l"])
        time.sleep(0.3)
        d.type(url)
        d.tap(ENTER)
        ok = wait_for(WEB_LOG, wait, seconds=60)
        time.sleep(2)
        png(f"{out}/{shot}.png")
        check(name, ok, f"{[l for l in lines_from(WEB_LOG, n)][:12]}")
        return ok

    if offline:
        go(j1.BASE, f"loaded: {j1.BASE} | {j1.OFFLINE}", "offline", "2-offline")
    else:
        go(j1.BASE, f"loaded: {j1.BASE} | {j1.TITLE1}", "page", "4-page")
        listed = d.ctl("list")
        check("title", any(j1.TITLE1.replace(" ", "%20") in l for l in listed), f"{listed}")
        _, win, geometry = j1.where(read(LOG).splitlines() + read(WEB_LOG).splitlines())
        view = geometry["view"]
        link = (win[0] + view[0] + j1.LINK[0] + j1.LINK[2] // 2, win[1] + view[1] + j1.LINK[1] + j1.LINK[3] // 2)

        def press(at, wait, count, name, shot):
            n = len(read(WEB_LOG).splitlines())
            d.click(*at)
            d.move(*j1.NEUTRAL)
            ok = wait_for(WEB_LOG, wait, count=count, seconds=60)
            time.sleep(2)
            png(f"{out}/{shot}.png")
            check(name, ok, f"{[l for l in lines_from(WEB_LOG, n)][:10]}")

        def center(box):
            return win[0] + box[0] + box[2] // 2, win[1] + box[1] + box[3] // 2

        press(link, f"loaded: {j1.BASE}segunda | {j1.TITLE2}", 1, "link", "5-link")
        press(center(geometry["back"]), f"loaded: {j1.BASE} | {j1.TITLE1}", 2, "back", "6-back")
        press(center(geometry["forward"]), f"loaded: {j1.BASE}segunda | {j1.TITLE2}", 2, "forward", "7-forward")
        press(link, "download finished:", 1, "download", "8-download")
        path = f"{HOME}/Descargas/{j1.DOWNLOAD_NAME}"
        sha = hashlib.sha256(open(path, "rb").read()).hexdigest() if os.path.exists(path) else None
        check("downloaded", sha == j1.DOWNLOAD_SHA256, f"{path}: {sha}")
        go(j1.WRONG_NAME, f"loaded: {j1.WRONG_NAME} | {j1.WARNING}", "wrong name", "9-wrongname")
        go(j1.EXPIRED, f"loaded: {j1.EXPIRED} | {j1.WARNING}", "expired", "10-expired")
        for port in (8443, 9443):
            tls = [t for t in outside.state["tls"] if t["port"] == port]
            reqs = [r for r in outside.state["requests"] if r["port"] == port]
            check(f"port {port}", tls and not reqs and not any(t["done"] for t in tls), f"tls {tls}, requests {reqs}")
        pings = [r for r in outside.state["requests"] if r["path"] == "/ping"]
        check("no ping", not pings, f"{pings}")
        print("J1-HOST requests: " + ", ".join(f"{r['port']} {r['path']}" for r in outside.state["requests"]))
    p.terminate()
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
    d.p.terminate()
    with open(f"{out}/web.log", "w") as f:
        f.write(read(WEB_LOG))
    with open(f"{out}/display.log", "w") as f:
        f.write(read(LOG))
    outside.save()
    print(f"J1-HOST {sum(passed)} of {len(passed)} ok")
    return 0 if all(passed) else 1


if __name__ == "__main__":
    sys.exit(main())
