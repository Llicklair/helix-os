#!/usr/bin/env python3
"""ampliacion.md, X1, on the host (kernel/x1-host.sh runs it in a container): helix-display as the
window manager of Ubuntu's Xwayland, with xterm, xeyes and xev, each with an X server of its own
(`helix-display x11`), opened by ui/serve.py as Inicio does; the input from its FIFO and its screen
read back pixel by pixel.

  x1-host.py HELIX-DISPLAY UI-FOLDER APPS-FOLDER OUT-FOLDER

Each check says one line, "X1-HOST name: ok|NO — what it saw"; it exits with 0 only if all are
ok. The frame's numbers and colors are wm.rs's and deco.rs's (as kernel/c1-host.py's).
"""
import json
import os
import signal
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

W, H = 1280, 800
RUN = "/tmp/x1run"
HOME = "/tmp/x1home"
FB = "/tmp/x1fb"
FIFO = "/tmp/x1in"
LOG = "/tmp/x1display.log"
PORT = 8098
TITLE, BUTTON_W = 28, 36
BAR_FOCUS, BAR_BLUR = 0x1D2735, 0x121821
EDGE_FOCUS, EDGE_BLUR = 0x4FC3A1, 0x2D3644
GROUND = 0x04070C
WHITE = 0xFFFFFF
# evdev's codes.
KEY = {"e": 18, "c": 46, "h": 35, "o": 24, "l": 38, "a": 30, "x": 45, "t": 20, "1": 2, " ": 57, ".": 52,
       "/": 53, "`": 41, "\n": 28}
SHIFTED = {">": ".", "~": "`"}
KEY_LEFTSHIFT, KEY_LEFTCTRL = 42, 29

passed = []


def check(name, ok, detail):
    print(f"X1-HOST {name}: {'ok' if ok else 'NO'} — {detail}")
    passed.append(bool(ok))


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def wait_for(path, text, count=1, seconds=15):
    end = time.time() + seconds
    while time.time() < end:
        if read(path).count(text) >= count:
            return True
        time.sleep(0.1)
    return False


def px(x, y):
    with open(FB, "rb") as f:
        f.seek((y * W + x) * 4)
        b = f.read(4)
    return b[0] | b[1] << 8 | b[2] << 16


class Display:
    def __init__(self, binary):
        self.binary = binary
        os.makedirs(RUN, mode=0o700, exist_ok=True)
        os.makedirs(HOME, exist_ok=True)
        if not os.path.exists(FIFO):
            os.mkfifo(FIFO)
        # serve.py finds `helix-display x11` along PATH, as on the disk (/usr/bin).
        path = os.path.dirname(os.path.abspath(binary)) + ":" + os.environ.get("PATH", "/usr/bin:/bin")
        self.env = dict(os.environ, XDG_RUNTIME_DIR=RUN, WAYLAND_DISPLAY="wayland-0", HOME=HOME, SHELL="/bin/sh", PATH=path)
        env = dict(self.env, HELIX_DISPLAY_FB_FILE=f"{FB}:{W}x{H}", HELIX_DISPLAY_INPUT=FIFO)
        self.p = subprocess.Popen([binary], stdout=open(LOG, "w"), stderr=subprocess.STDOUT, env=env)
        if not wait_for(LOG, "ready on"):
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

    def button(self, down, code=0x110):
        self.ev(1, code, 1 if down else 0)
        self.syn()

    def click(self, x, y, settle=0.5):
        self.move(x, y)
        self.button(True)
        self.button(False)
        time.sleep(settle)

    def drag(self, a, b, steps=5):
        self.move(*a)
        self.button(True)
        for i in range(1, steps + 1):
            self.move(a[0] + (b[0] - a[0]) * i // steps, a[1] + (b[1] - a[1]) * i // steps)
            time.sleep(0.1)
        self.button(False)
        time.sleep(0.5)

    def key(self, code, down):
        self.ev(1, code, 1 if down else 0)
        self.syn()

    def type(self, text):
        for ch in text:
            shift = ch in SHIFTED
            code = KEY[SHIFTED.get(ch, ch)]
            if shift:
                self.key(KEY_LEFTSHIFT, True)
            self.key(code, True)
            self.key(code, False)
            if shift:
                self.key(KEY_LEFTSHIFT, False)

    def ctl(self, order):
        r = subprocess.run([self.binary, "ctl", *order.split()], env=self.env, capture_output=True, text=True, timeout=10)
        return r.stdout.splitlines()

    def windows(self):
        out = []
        for line in self.ctl("list"):
            w = line.split(" ")
            if w[0] == "window":
                out.append({"id": int(w[1]), "state": w[2], "focused": w[3] == "focused", "app_id": w[4], "title": w[5]})
        return out


def http(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")


def x(display, *argv):
    """An X11 program of x11-utils on `display`, and what it wrote."""
    r = subprocess.run(list(argv), env=dict(os.environ, DISPLAY=display), capture_output=True, text=True, timeout=20)
    return r.stdout


def xwindow(display, name):
    """The id of the top window of `display` whose line in xwininfo's tree names `name`."""
    for line in x(display, "xwininfo", "-root", "-tree").splitlines():
        if name in line and line.strip().startswith("0x"):
            return line.split()[0]
    return None


def geometry(display, wid):
    """Where xwininfo says window `wid` is: (x, y, w, h), in the root's coordinates."""
    out = x(display, "xwininfo", "-id", wid)
    get = lambda key: int(next((ln.split(":")[1] for ln in out.splitlines() if key in ln), "-1"))  # noqa: E731
    return get("Absolute upper-left X"), get("Absolute upper-left Y"), get("Width"), get("Height")


def pids():
    r = subprocess.run(["pidof", "Xwayland"], capture_output=True, text=True)
    return r.stdout.split()


def main():
    binary, ui, apps, out = sys.argv[1:5]
    d = Display(binary)
    serve = subprocess.Popen([sys.executable, os.path.join(ui, "serve.py"), "--state-dir", "/tmp/x1ui", "--port", str(PORT),
                              "--apps-dir", "/usr/share/applications", "--apps-dir", apps],
                             env=d.env, stdout=open("/tmp/x1serve.out", "w"), stderr=subprocess.STDOUT)
    wait_for("/tmp/x1serve.out", "Hélix shell", seconds=20)

    # 1. Inicio: XTerm (Ubuntu's .desktop) and Ojos (ours) are programs of X11; wev is not.
    code, listed = http("GET", "/apps")
    by_name = {a["name"]: a for a in (listed or {}).get("apps", [])}
    check("Inicio", code == 200 and by_name.get("XTerm", {}).get("x11") and by_name.get("Ojos", {}).get("x11"),
          f"/apps: {[(a['name'], a['x11']) for a in by_name.values()]}")

    # 2. Opened as Inicio opens them: each with its own Xwayland, each a window with its frame.
    c1, a1 = http("POST", "/launch", {"id": "debian-xterm"})
    ok1 = wait_for(LOG, "window XTerm at 32,32, 484x316", seconds=30)
    c2, a2 = http("POST", "/launch", {"id": "helix-xeyes"})
    ok2 = wait_for(LOG, "window XEyes at 80,80, 150x100", seconds=30)
    time.sleep(1)
    seen = {"xterm border": px(31, 300), "xterm bar": px(300, 10), "xeyes border": px(79, 150), "xeyes bar": px(100, 60),
            "xterm content": px(400, 300), "ground": px(1000, 700)}
    ws = d.windows()
    check("two windows", c1 == 200 and a1.get("x11") == ":1" and c2 == 200 and a2.get("x11") == ":2" and ok1 and ok2
          and seen["xterm border"] == EDGE_BLUR and seen["xterm bar"] == BAR_BLUR and seen["xeyes border"] == EDGE_FOCUS
          and seen["xeyes bar"] == BAR_FOCUS and seen["xterm content"] == WHITE and seen["ground"] == GROUND
          and [w["app_id"] for w in ws] == ["XEyes", "XTerm"] and ws[0]["focused"],
          f"launched {a1}, {a2}; placed ({ok1}, {ok2}); {', '.join(f'{k} {v:06x}' for k, v in seen.items())}; list {ws}")
    code, wins = http("GET", "/windows")
    names = sorted(w["name"] for w in (wins or {}).get("windows", []))
    check("the taskbar's list", code == 200 and names == ["Ojos", "XTerm"], f"GET /windows names {names}")

    # 3. X1.4: each its own server; one does not see the other's window.
    t1, t2 = x(":1", "xwininfo", "-root", "-tree"), x(":2", "xwininfo", "-root", "-tree")
    alone = '"XTerm"' in t1 and '"XEyes"' not in t1 and '"XEyes"' in t2 and '"XTerm"' not in t2
    servers = pids()
    links = sorted(os.listdir("/tmp/.X11-unix"))
    check("one server each", alone and len(servers) == 2 and links == ["X1", "X2"]
          and all(os.path.realpath(f"/tmp/.X11-unix/{n}") == f"{RUN}/x11/{n}" for n in links),
          f"xterm's tree only on :1, xeyes' only on :2 ({alone}); Xwayland {servers}; /tmp/.X11-unix {links}")

    # 4. The focus: a click on xterm; its X server gets the input focus, the other none.
    d.click(300, 200)
    ws = d.windows()
    xterm = xwindow(":1", '"XTerm"')
    active1 = x(":1", "xprop", "-root", "_NET_ACTIVE_WINDOW")
    active2 = x(":2", "xprop", "-root", "_NET_ACTIVE_WINDOW")
    focus1 = next((ln.strip() for ln in x(":1", "xdpyinfo").splitlines() if ln.startswith("focus:")), "")
    check("focus", ws and ws[0]["app_id"] == "XTerm" and ws[0]["focused"] and px(31, 300) == EDGE_FOCUS
          and xterm and xterm in active1 and "0x0" in active2 and focus1.startswith(f"focus:  window {xterm}"),
          f"list {ws}; xterm's border {px(31, 300):06x}; :1 {active1.strip()} (xterm {xterm}), {focus1!r}; :2 {active2.strip()}")

    # 5. Keys to xterm: the shell writes the file.
    d.type("echo hola > ~/x1.txt\n")
    written = False
    for _ in range(50):
        if read(f"{HOME}/x1.txt").strip() == "hola":
            written = True
            break
        time.sleep(0.1)
    check("keys", written, f"{HOME}/x1.txt says {read(f'{HOME}/x1.txt')!r}")

    # 6. Moved by its title: its X window is where its content is on the screen.
    d.drag((300, 18), (600, 318))
    time.sleep(0.5)
    g = geometry(":1", xterm)
    check("move", g[:2] == (332, 332) and px(331, 600) == EDGE_FOCUS and px(700, 318) == BAR_FOCUS,
          f"xwininfo says {g}; the border at 331 {px(331, 600):06x}, the bar {px(700, 318):06x}")

    # 7. A menu of X11 (override-redirect): xterm's, with Ctrl and the left button held.
    menus = read(LOG).count("a menu at")
    d.move(500, 500)
    d.key(KEY_LEFTCTRL, True)
    d.button(True)
    opened = wait_for(LOG, "a menu at", count=menus + 1, seconds=5)
    time.sleep(0.5)
    line = [ln for ln in read(LOG).splitlines() if "a menu at" in ln][-1:] or [""]
    d.move(1200, 780)
    d.button(False)
    d.key(KEY_LEFTCTRL, False)
    time.sleep(0.5)
    try:
        at, size = line[0].split(" at ")[1].split(", ")
        mx, my = map(int, at.split(","))
        mw, mh = map(int, size.split("x"))
        under = mx <= 500 < mx + mw and my <= 500 < my + mh
    except (IndexError, ValueError):
        under = False
    check("menu", opened and under, f"opened ({opened}), under the pointer ({under}): {line[0]}")

    # 8. Maximized with its button, and back.
    d.click(332 + 484 - BUTTON_W - BUTTON_W // 2, 332 - TITLE // 2)
    time.sleep(1)
    gm = geometry(":1", xterm)
    state = next((w["state"] for w in d.windows() if w["app_id"] == "XTerm"), None)
    d.click(W - BUTTON_W - BUTTON_W // 2, TITLE // 2)
    time.sleep(1)
    gb = geometry(":1", xterm)
    check("maximize", gm == (0, TITLE, W, H - TITLE) and state == "maximized" and gb == (332, 332, 484, 316),
          f"maximized: {gm} ({state}); back: {gb}")

    # 9. Closed by its button: WM_DELETE_WINDOW; xeyes ends, and with it its Xwayland.
    d.click(80 + 150 - BUTTON_W // 2, 80 - TITLE // 2)
    asked = wait_for(LOG, "x11: :2 asked XEyes to close (WM_DELETE_WINDOW)", seconds=5)
    gone = False
    for _ in range(100):
        if len(pids()) == 1 and not os.path.lexists("/tmp/.X11-unix/X2"):
            gone = True
            break
        time.sleep(0.1)
    ws = d.windows()
    check("close", asked and gone and [w["app_id"] for w in ws] == ["XTerm"] and ws[0]["focused"],
          f"WM_DELETE_WINDOW ({asked}); xeyes, its Xwayland and its link gone ({gone}, {pids()}); list {ws}")

    # 10. xev, through the helper by hand (its events go to a file): the pointer, a click and keys.
    xev_out = open("/tmp/x1xev.out", "w")
    xev = subprocess.Popen([binary, "x11", "xev"], env=d.env, stdout=xev_out, stderr=open("/tmp/x1xev.err", "w"))
    placed = wait_for(LOG, "window xev at", seconds=30)
    time.sleep(1)
    at = [ln for ln in read(LOG).splitlines() if "window xev at" in ln][-1:] or [""]
    try:
        xy = at[0].split(" at ")[1].split(",")
        ex, ey = int(xy[0]), int(xy[1])
    except (IndexError, ValueError):
        ex, ey = 80, 80
    d.move(ex + 40, ey + 40)
    d.move(ex + 60, ey + 50)
    d.click(ex + 60, ey + 50)
    d.type("hola")
    time.sleep(1)
    events = read("/tmp/x1xev.out")
    # Each event a block; the keys pressed, by their keysym's name.
    blocks = events.split("\n\n")
    keys = [b.split("(keysym ")[1].split(")")[0].split(", ")[1] for b in blocks if b.startswith("KeyPress event") and "(keysym " in b]
    check("xev", placed and "ButtonPress event" in events and "ButtonRelease event" in events
          and "MotionNotify event" in events and keys == ["h", "o", "l", "a"],
          f"placed ({placed}: {at[0]}); its keys {keys}; "
          f"{events.count('MotionNotify')} motions, {events.count('ButtonPress')} presses")
    xev.terminate()

    # The end: SIGTERM, and each program loses its server.
    serve.terminate()
    d.p.send_signal(signal.SIGTERM)
    ended = wait_for(LOG, "helix-display: ended", seconds=10)
    time.sleep(2)
    check("ends", ended, f"SIGTERM: it ended; Xwayland left: {pids()}")
    with open(os.path.join(out, "x1-host-display.log"), "w") as f:
        f.write(read(LOG))
    with open(os.path.join(out, "x1-host-xev.log"), "w") as f:
        f.write(read("/tmp/x1xev.out"))
    print(f"X1-HOST: {sum(passed)} of {len(passed)} checks ok")
    return 0 if all(passed) else 1


if __name__ == "__main__":
    sys.exit(main())
