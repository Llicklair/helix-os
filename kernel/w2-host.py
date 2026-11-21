#!/usr/bin/env python3
"""ampliacion.md, W2, on the host (kernel/w2-host.sh runs it in a container, as root): Ubuntu's
Wine 9.0 with its Wayland driver on helix-display, the two programs of Inicio opened by serve.py
as Inicio opens them (POST /launch), used with the test input of the FIFO, and the screen read
back from its file. The person is user 1000 (helix), at home in /wine, as on Hélix's disk.

  w2-host.py HELIX-DISPLAY UI-FOLDER APPS-FOLDER [--strace TRACE-FILE]

With --strace, serve.py and everything it starts run under strace -f (lab/wine/w2.sh: what the
programs of W2 open, for the disk's tree). Each check says one line, "W2-HOST name: ok|NO — what
it saw"; it exits with 0 only if all are ok.
"""
import json
import os
import pwd
import re
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

W, H = 1280, 800
RUN = "/tmp/run"
FB = "/tmp/w2fb"
FIFO = "/tmp/w2in"
LOG = "/tmp/w2display.log"
SERVE_LOG = "/tmp/w2serve.log"
PORT = 8099
GROUND = 0x04070C
BLUE = 0x3366CC
KEYS = {"enter": 28, "ctrl": 29, "shift": 42, "alt": 56, "f4": 62}
LETTERS = {c: k for c, k in zip("qwertyuiop", range(16, 26))}
LETTERS.update({c: k for c, k in zip("asdfghjkl", range(30, 39))})
LETTERS.update({c: k for c, k in zip("zxcvbnm", range(44, 51))})
LETTERS["."] = 52

passed = []


def check(name, ok, detail):
    print(f"W2-HOST {name}: {'ok' if ok else 'NO'} — {detail}", flush=True)
    passed.append(bool(ok))


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


# Under strace (--strace) everything is several times slower.
SLOW = 6 if "--strace" in sys.argv else 1


def wait_until(test, seconds):
    end = time.time() + seconds * SLOW
    while time.time() < end:
        got = test()
        if got:
            return got
        time.sleep(0.2)
    return test()


def window_at(app, count=1, seconds=180):
    """The count-th "window APP at X,Y, WxH" of helix-display: (x, y, w, h), or None."""
    def found():
        m = re.findall(rf"window {re.escape(app)} at (\d+),(\d+), (\d+)x(\d+)", read(LOG))
        return tuple(int(v) for v in m[count - 1]) if len(m) >= count else None
    return wait_until(found, seconds)


def px(x, y):
    with open(FB, "rb") as f:
        f.seek((y * W + x) * 4)
        b = f.read(4)
    return b[0] | b[1] << 8 | b[2] << 16


class Input:
    def __init__(self):
        self.fifo = open(FIFO, "wb", buffering=0)

    def ev(self, kind, code, value):
        self.fifo.write(struct.pack("<qqHHi", 0, 0, kind, code, value))

    def syn(self):
        self.ev(0, 0, 0)
        time.sleep(0.05)

    def move(self, x, y):
        self.ev(3, 0, -(-x * 32768 // W))
        self.ev(3, 1, -(-y * 32768 // H))
        self.syn()

    def click(self, x, y):
        self.move(x, y)
        for v in (1, 0):
            self.ev(1, 0x110, v)
            self.syn()
        time.sleep(0.3)

    def key(self, code, down):
        self.ev(1, code, 1 if down else 0)
        self.syn()

    def tap(self, code):
        self.key(code, True)
        self.key(code, False)

    def type(self, text):
        for ch in text:
            self.tap(LETTERS[ch])
        time.sleep(0.3)

    def combo(self, mod, code):
        self.key(KEYS[mod], True)
        self.tap(code)
        self.key(KEYS[mod], False)
        time.sleep(0.3)


def http(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")


def wine_left(uid):
    """The names of the Wine processes of user `uid` (by their program, /usr/lib/wine/...)."""
    names = []
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            status = read(f"/proc/{d}/status")
            if not re.search(rf"^Uid:\s+{uid}\s", status, re.M):
                continue
            exe = os.readlink(f"/proc/{d}/exe")
        except OSError:
            continue
        if exe.startswith("/usr/lib/wine/"):
            comm = read(f"/proc/{d}/comm").strip()
            names.append("wineserver" if comm.startswith("wineserver") else comm)
    return sorted(names)


def main():
    binary, ui, apps = sys.argv[1:4]
    trace = sys.argv[sys.argv.index("--strace") + 1] if "--strace" in sys.argv else None
    person = pwd.getpwnam("helix")
    uid, home = person.pw_uid, person.pw_dir

    def as_person():
        os.setgid(person.pw_gid)
        os.setgroups([])
        os.setuid(uid)

    for p in (RUN,):
        os.makedirs(p, mode=0o700, exist_ok=True)
        os.chown(p, uid, person.pw_gid)
    if not os.path.exists(FIFO):
        os.mkfifo(FIFO)
    os.chown(FIFO, uid, person.pw_gid)
    env = {"HOME": home, "PATH": "/usr/bin:/bin", "XDG_RUNTIME_DIR": RUN, "WAYLAND_DISPLAY": "wayland-0", "TZ": "UTC"}
    display = subprocess.Popen([binary], stdout=open(LOG, "w"), stderr=subprocess.STDOUT, preexec_fn=as_person,
                               env=dict(env, HELIX_DISPLAY_FB_FILE=f"{FB}:{W}x{H}", HELIX_DISPLAY_INPUT=FIFO))
    if not wait_until(lambda: "ready on" in read(LOG), 15):
        raise SystemExit("helix-display did not start: " + read(LOG))
    inp = Input()
    state = "/tmp/w2ui"
    os.makedirs(state, exist_ok=True)
    with open(os.path.join(state, "setup.local.json"), "w") as f:
        f.write('{"done": true}')
    os.system(f"chown -R {uid} {state}")
    serve = [sys.executable, "-u", os.path.join(ui, "serve.py"), "--state-dir", state, "--apps-dir", apps, "--port", str(PORT)]
    if trace:
        serve = ["strace", "-f", "-y", "-z", "-o", trace] + serve
    server = subprocess.Popen(serve, stdout=open(SERVE_LOG, "w"), stderr=subprocess.STDOUT, preexec_fn=as_person,
                              env=env, cwd=home)
    if not wait_until(lambda: "Hélix shell:" in read(SERVE_LOG), 30):
        raise SystemExit("serve.py did not start: " + read(SERVE_LOG))

    # Inicio lists the two.
    code, listed = http("GET", "/apps")
    names = {a["id"]: a["name"] for a in (listed or {}).get("apps", [])}
    check("inicio", names.get("helix-notepad") == "Bloc de notas" and names.get("helix-windows-check") == "Prueba de Windows",
          f"GET /apps: {names}")

    # W2.1: the Notepad, from Inicio; "hola", saved as hola.txt in Documentos.
    code, said = http("POST", "/launch", {"id": "helix-notepad"})
    at = window_at("helix-notepad", 1, 300)
    check("notepad opens", code == 200 and at is not None, f"POST /launch {code} {said}; its window {at}")
    if at is None:
        print(read(LOG)[-3000:], read(f"{RUN}/helix-wine-notepad.log")[-3000:])
        return 1
    time.sleep(3)
    x, y, w, h = at
    bar = px(x + 10, y - 10) if y >= 10 else GROUND
    sock = [n for n in os.listdir(RUN) if n.startswith("helix-app-")]
    check("its own frame", bar == GROUND and "frame program, app helix-notepad" in read(LOG),
          f"above its window, the ground (#{bar:06x}), no frame of helix-display's; its display socket {sock}")
    code, ws = http("GET", "/windows")
    named = [win.get("name") for win in (ws or {}).get("windows", [])]
    check("the taskbar's name", "Bloc de notas" in named, f"GET /windows: {named}")
    inp.type("hola")
    inp.combo("ctrl", LETTERS["s"])
    dialog = window_at("helix-notepad", 2, 120)
    check("save as", dialog is not None, f"its dialog at {dialog}")
    time.sleep(2)
    inp.type("hola.txt")
    inp.tap(KEYS["enter"])
    saved = os.path.join(home, "Documentos", "hola.txt")
    content = wait_until(lambda: os.path.exists(saved) and read(saved), 30)
    check("W2.1 hola.txt", content == "hola", f"{saved}: {content!r}")
    time.sleep(1)
    inp.combo("alt", KEYS["f4"])
    nlog = f"{RUN}/helix-wine-notepad.log"
    ended = wait_until(lambda: "helix-wine: notepad ended with" in read(nlog), 60)
    check("notepad closes", "notepad ended with 0" in read(nlog), f"Alt+F4: {read(nlog).strip().splitlines()[-1:]}")

    # W2.2: our own window of Win32: its rectangle and text, and the click and the key it gets.
    code, said = http("POST", "/launch", {"id": "helix-windows-check"})
    at = window_at("helix-windows-check", 1, 300)
    plog = f"{RUN}/helix-wine-windows-check.log"
    got = wait_until(lambda: re.search(r"client: \d+x\d+ at (\d+),(\d+)", read(plog)) and
                     re.search(r"close: (\d+),(\d+)", read(plog)), 60)
    check("the program opens", code == 200 and at is not None and got, f"its window {at}; it says {read(plog).splitlines()}")
    if not (at and got):
        print(read(LOG)[-3000:])
        return 1
    x, y, w, h = at
    cx, cy = (int(v) for v in re.search(r"client: \d+x\d+ at (\d+),(\d+)", read(plog)).groups())
    bx, by = (int(v) for v in re.search(r"close: (\d+),(\d+)", read(plog)).groups())
    inp.move(1200, 760)
    time.sleep(2)
    blue = px(x + cx + 100, y + cy + 70)
    dark = sum(1 for i in range(0, 260) for j in range(0, 22) if px(x + cx + 20 + i, y + cy + 140 + j) < 0x606060)
    check("W2.2 painted", (w, h) == (420, 300) and blue == BLUE and dark > 50,
          f"{w}x{h}; the rectangle #{blue:06x}; {dark} dark pixels of its text")
    if os.path.isdir("/out"):
        with open(FB, "rb") as f, open("/out/w2-host-window.fb", "wb") as o:
            o.write(f.read())
    inp.click(x + cx + 50, y + cy + 50)
    inp.tap(LETTERS["h"])
    lines = wait_until(lambda: "WM_CHAR" in read(plog) and read(plog), 30)
    events = [l for l in read(plog).splitlines() if l.startswith("WM_")]
    check("W2.2 click and key", events == ["WM_LBUTTONDOWN 50,50", "WM_KEYDOWN 0x48", "WM_CHAR 'h' U+0068"],
          f"it said {events}")

    # W2.3: its frame's close button: WM_CLOSE, it ends with 0, and of the person's Wine only
    # wineserver stays, which goes by itself.
    inp.click(x + bx, y + by)
    wait_until(lambda: "windows-check ended with" in read(plog), 60)
    events = [l for l in read(plog).splitlines() if l.startswith("WM_")]
    check("W2.3 WM_CLOSE", events[-1:] == ["WM_CLOSE"] and "windows-check ended with 0" in read(plog),
          f"it said {read(plog).splitlines()[-2:]}")
    seen = wait_until(lambda: (lambda left: (left,) if left in (["wineserver"], []) else None)(wine_left(uid)), 60)
    only = seen[0] if seen else wine_left(uid)
    t0 = time.time()
    wait_until(lambda: wine_left(uid) == [], 60)
    check("W2.3 nothing left", only in (["wineserver"], []) and wine_left(uid) == [],
          f"left after it ended: {only}; then {wine_left(uid)} {time.time() - t0:.1f} s later")
    sock = [n for n in os.listdir(RUN) if n.startswith("helix-app-")]
    check("sockets gone", sock == [], f"display sockets left: {sock}")

    server.terminate()
    display.terminate()
    server.wait(10)
    display.wait(10)
    return 0 if all(passed) else 1


if __name__ == "__main__":
    sys.exit(main())
