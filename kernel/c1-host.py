#!/usr/bin/env python3
"""ampliacion.md, C1, on the host (kernel/c1-host.sh runs it in a container): helix-display with
Ubuntu's Wayland programs, used with its test input, and its screen read back pixel by pixel.

  c1-host.py HELIX-DISPLAY UI-FOLDER OUT-FOLDER

Each check says one line, "C1-HOST name: ok|NO — what it saw"; it exits with 0 only if all
are ok. The frame's numbers and colors are wm.rs's and deco.rs's.
"""
import json
import os
import signal
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request

W, H = 1280, 800
RUN = "/tmp/c1run"
FB = "/tmp/c1fb"
FIFO = "/tmp/c1in"
LOG = "/tmp/c1display.log"
PORT = 8099
TITLE, BORDER, BUTTON_W = 28, 1, 36
BAR_FOCUS, BAR_BLUR = 0x1D2735, 0x121821
EDGE_FOCUS, EDGE_BLUR = 0x4FC3A1, 0x2D3644
GROUND = 0x04070C
WEV = (0x666666, 0xEEEEEE)
BLUE = 0x3366CC
KEY_TAB, KEY_LEFTALT, KEY_F4 = 15, 56, 62

GTK_WINDOW = r'''
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gtk
w = Gtk.Window(title="Ventana GTK")
w.set_default_size(420, 300)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
button = Gtk.Button(label="Menu")
menu = Gtk.Menu()
for t in ("Uno", "Dos", "Tres"):
    item = Gtk.MenuItem(label=t)
    item.connect("activate", lambda i: print("chosen", i.get_label(), flush=True))
    menu.append(item)
menu.show_all()
button.connect("clicked", lambda b: menu.popup_at_widget(b, Gdk.Gravity.SOUTH_WEST, Gdk.Gravity.NORTH_WEST, None))
w.connect("configure-event", lambda win, e: print("size", e.width, e.height, flush=True) and False)
w.connect("destroy", Gtk.main_quit)
box.pack_start(button, False, False, 0)
box.pack_start(Gtk.Label(label="Hola desde GTK"), True, True, 0)
w.add(box)
w.show_all()
Gtk.main()
'''

FAKE_DESKTOP = r'''
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GLib, Gtk
GLib.set_prgname("helix-desktop")
w = Gtk.Window(title="Escritorio")
css = Gtk.CssProvider()
css.load_from_data(b"window { background: #3366cc; }")
Gtk.StyleContext.add_provider_for_screen(w.get_screen(), css, 600)
w.add_events(Gdk.EventMask.BUTTON_PRESS_MASK)
w.connect("button-press-event", lambda *a: print("desktop click", flush=True) and False)
w.fullscreen()
w.show_all()
Gtk.main()
'''

passed = []


def check(name, ok, detail):
    print(f"C1-HOST {name}: {'ok' if ok else 'NO'} — {detail}")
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
        if not os.path.exists(FIFO):
            os.mkfifo(FIFO)
        self.env = dict(os.environ, XDG_RUNTIME_DIR=RUN, WAYLAND_DISPLAY="wayland-0")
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

    def click(self, x, y, settle=0.4):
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

    def spawn(self, argv, name, debug=False):
        env = dict(self.env)
        if debug:
            env["WAYLAND_DEBUG"] = "1"
        return subprocess.Popen(argv, stdout=open(f"/tmp/{name}.out", "w"), stderr=open(f"/tmp/{name}.err", "w"), env=env)


def http(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")


def by_app(ws, app):
    return next((w for w in ws if w["app_id"] == app), None)


def main():
    binary, ui, out = sys.argv[1], sys.argv[2], sys.argv[3]
    d = Display(binary)

    # 1. Two programs, two windows, each with its frame; the last one has the focus.
    wev = d.spawn(["wev"], "wev")
    ok1 = wait_for(LOG, "window wev at 32,32, 640x480")
    touch = d.spawn(["weston-simple-touch"], "touch")
    ok2 = wait_for(LOG, "window simple-touch at 80,80, 600x500")
    time.sleep(0.5)
    seen = {"wev border": px(31, 300), "wev bar": px(40, 10), "touch border": px(79, 300), "touch bar": px(200, 60),
            "wev content": px(40, 40), "ground": px(1000, 700)}
    ws = d.windows()
    check("frames", ok1 and ok2 and seen["wev border"] == EDGE_BLUR and seen["wev bar"] == BAR_BLUR
          and seen["touch border"] == EDGE_FOCUS and seen["touch bar"] == BAR_FOCUS and seen["wev content"] in WEV
          and seen["ground"] == GROUND and [w["app_id"] for w in ws] == ["simple-touch", "wev"] and ws[0]["focused"],
          f"placed as N12 ({ok1}, {ok2}); {', '.join(f'{k} {v:06x}' for k, v in seen.items())}; list {ws}")

    # 2. A click on the one below raises it and gives it the focus.
    d.click(40, 300)
    ws = d.windows()
    check("click to focus", ws and ws[0]["app_id"] == "wev" and ws[0]["focused"] and px(31, 300) == EDGE_FOCUS
          and px(40, 10) == BAR_FOCUS and px(79, 300) in WEV,
          f"list {ws}; wev's border {px(31, 300):06x}, its bar {px(40, 10):06x}; over simple-touch's border {px(79, 300):06x}")

    # 3. Dragged by its title, 200 to the right and down.
    d.drag((300, 18), (500, 218))
    check("move", px(231, 400) == EDGE_FOCUS and px(300, 218) == BAR_FOCUS and px(300, 18) == GROUND,
          f"the border at 231,400 {px(231, 400):06x}, the bar at 300,218 {px(300, 218):06x}, where it was {px(300, 18):06x}")

    # 4. simple-touch's close button: it goes, and the focus is wev's.
    d.click(662, 66)
    try:
        touch.wait(timeout=5)
        gone = True
    except subprocess.TimeoutExpired:
        gone = False
    ws = d.windows()
    check("close", gone and [w["app_id"] for w in ws] == ["wev"] and ws[0]["focused"],
          f"simple-touch ended ({gone}); list {ws}")

    # 5. A GTK 3 window: KDE's decoration, so helix-display's frame; resized; its menu.
    script = "/tmp/c1gtk.py"
    open(script, "w").write(GTK_WINDOW)
    gtk = d.spawn(["python3", script], "gtk", debug=True)
    ok = wait_for(LOG, "window c1gtk.py at 128,128, 420x300", seconds=30)
    time.sleep(0.5)
    kde = "org_kde_kwin_server_decoration" in read("/tmp/gtk.err") and "request_mode(2)" in read("/tmp/gtk.err")
    check("GTK, framed by the server", ok and kde and px(127, 200) == EDGE_FOCUS and px(200, 114) == BAR_FOCUS,
          f"mapped ({ok}); asked for the server's decoration ({kde}); border {px(127, 200):06x}, bar {px(200, 114):06x}")
    d.drag((549, 250), (649, 250))
    sized = wait_for("/tmp/gtk.out", "size 520 300", seconds=5)
    time.sleep(0.3)
    # (Not where the pointer is: the resize cursor is there.)
    # Past it, wev (at 232,232 now, under it).
    check("resize", sized and px(648, 350) == EDGE_FOCUS and px(649, 350) in WEV,
          f"GTK drew itself 520x300 ({sized}); the right border at 648 {px(648, 350):06x}, and past it {px(649, 350):06x}")
    d.click(148, 140)
    menu = wait_for(LOG, "a menu at", seconds=5)
    time.sleep(0.5)
    d.click(171, 203)
    chosen = wait_for("/tmp/gtk.out", "chosen Dos", seconds=5)
    d.click(148, 140)
    again = wait_for(LOG, "a menu at", count=2, seconds=5)
    time.sleep(0.5)
    d.click(1100, 700)
    dismissed = wait_for("/tmp/gtk.err", "popup_done", seconds=5)
    check("menus", menu and chosen and again and dismissed,
          f"the menu opened ({menu}), «Dos» chosen in it ({chosen}), again ({again}), closed by a click outside ({dismissed})")

    # 6. Maximize, back by a double click on the title, minimize, and back from the list.
    gid = by_app(d.windows(), "c1gtk.py")["id"]
    d.click(648 - 2 * BUTTON_W + 18, 114)
    maxed = wait_for("/tmp/gtk.out", f"size {W} {H - TITLE}", seconds=5)
    time.sleep(0.4)
    state = by_app(d.windows(), "c1gtk.py")["state"]
    bar = px(5, 5)
    d.click(300, 14, settle=0.05)
    d.click(300, 14)
    back = wait_for("/tmp/gtk.out", "size 520 300", count=2, seconds=5)
    time.sleep(0.4)
    d.click(648 - 3 * BUTTON_W + 18, 114)
    ws = d.windows()
    minimized = by_app(ws, "c1gtk.py")["state"] == "minimized" and by_app(ws, "wev")["focused"]
    restored = d.ctl(f"focus {gid}") == ["ok"]
    ws = d.windows()
    check("maximize, minimize", maxed and state == "maximized" and bar == BAR_FOCUS and back and minimized and restored
          and ws[0]["app_id"] == "c1gtk.py" and ws[0]["focused"] and ws[0]["state"] == "normal",
          f"maximized to {W}x{H - TITLE} ({maxed}, {state}, its bar at the top {bar:06x}); back by a double click ({back}); "
          f"minimized, wev with the focus ({minimized}); back by `focus` ({restored}): {ws}")

    # 7. Alt+Tab, and Alt+F4.
    d.key(KEY_LEFTALT, True)
    d.key(KEY_TAB, True)
    d.key(KEY_TAB, False)
    first = [w["app_id"] for w in d.windows() if w["focused"]]
    d.key(KEY_TAB, True)
    d.key(KEY_TAB, False)
    second = [w["app_id"] for w in d.windows() if w["focused"]]
    d.key(KEY_LEFTALT, False)
    d.key(KEY_LEFTALT, True)
    d.key(KEY_F4, True)
    d.key(KEY_F4, False)
    d.key(KEY_LEFTALT, False)
    asked = wait_for(LOG, "asked to close", count=2, seconds=3)
    check("Alt+Tab, Alt+F4", first == ["wev"] and second == ["c1gtk.py"] and asked,
          f"the focus went to {first}, then {second}; Alt+F4 asked the window to close ({asked})")
    try:
        gtk.wait(timeout=5)
    except subprocess.TimeoutExpired:
        gtk.kill()

    # 8. The desktop: at the bottom, the whole screen, no frame, not listed; its regions over windows.
    script = "/tmp/c1desktop.py"
    open(script, "w").write(FAKE_DESKTOP)
    desk = d.spawn(["python3", script], "desktop")
    ok = wait_for(LOG, f"window helix-desktop at 0,0, {W}x{H}", seconds=30)
    time.sleep(1)
    ws = d.windows()
    # wev is at 232,232 now (640x480): over the desktop. (The pixels looked at are left of where
    # the pointer clicks: the cursor is drawn there.)
    under = px(290, 300)
    seen = px(1100, 700)
    region = d.ctl("top 260 260 200 80") == ["ok"]
    time.sleep(0.3)
    over = px(290, 300)
    d.click(300, 300)
    clicked = wait_for("/tmp/desktop.out", "desktop click", seconds=5)
    focused = [w for w in d.windows() if w["focused"]]
    d.ctl("top")
    time.sleep(0.3)
    check("the desktop", ok and [w["app_id"] for w in ws] == ["wev"] and seen == BLUE and under in WEV and region
          and over == BLUE and clicked and not focused and px(290, 300) in WEV,
          f"mapped at 0,0 ({ok}); listed: {[w['app_id'] for w in ws]}; it shows {seen:06x} and wev over it {under:06x}; "
          f"its region over wev {over:06x}, clicked there ({clicked}), no window focused ({not focused}); the region gone {px(290, 300):06x}")

    # 9. Frame callbacks: at most 60 a second; a minimized window gets none, and so does not draw.
    shm = d.spawn(["weston-simple-shm"], "shm", debug=True)
    wait_for(LOG, "simple-shm at", seconds=10)
    time.sleep(0.5)
    def commits():
        return read("/tmp/shm.err").count(".commit()")

    a = commits()
    time.sleep(2)
    b = commits()
    sid = by_app(d.windows(), "org.freedesktop.weston.simple-shm")["id"]
    d.ctl(f"minimize {sid}")
    time.sleep(0.5)
    c = commits()
    time.sleep(1)
    e = commits()
    d.ctl(f"focus {sid}")
    time.sleep(1)
    f = commits()
    check("frame callbacks", 20 <= b - a <= 2 * 65 and e - c <= 1 and f - e >= 10,
          f"{b - a} frames in 2 s; minimized, {e - c} in 1 s; back, {f - e} in 1 s")
    shm.kill()

    # 10. serve.py: the windows, the applications, launching.
    apps = "/tmp/c1apps"
    os.makedirs(apps, exist_ok=True)
    entries = {
        "helix-wev.desktop": "[Desktop Entry]\nType=Application\nName=Events\nName[es]=Eventos de Wayland\nExec=wev %U\n",
        "hidden.desktop": "[Desktop Entry]\nType=Application\nName=Hidden\nExec=wev\nNoDisplay=true\n",
        "gone.desktop": "[Desktop Entry]\nType=Application\nName=Gone\nExec=wev\nHidden=true\n",
        "term.desktop": "[Desktop Entry]\nType=Application\nName=Term\nExec=wev\nTerminal=true\n",
        "missing.desktop": "[Desktop Entry]\nType=Application\nName=Missing\nExec=nothing-here\nTryExec=nothing-here\n",
    }
    for n, text in entries.items():
        open(os.path.join(apps, n), "w").write(text)
    serve = subprocess.Popen([sys.executable, os.path.join(ui, "serve.py"), "--state-dir", "/tmp/c1ui", "--port", str(PORT),
                              "--apps-dir", apps], env=d.env, stdout=open("/tmp/serve.out", "w"), stderr=subprocess.STDOUT)
    wait_for("/tmp/serve.out", "Hélix shell", seconds=10)
    time.sleep(0.5)
    code, listed = http("GET", "/windows")
    same = listed and [w["id"] for w in listed["windows"]] == [w["id"] for w in d.windows()]
    code2, apps_list = http("GET", "/apps")
    names = [a["name"] for a in apps_list["apps"]] if apps_list else []
    count = read(LOG).count("window wev at")
    launched, _ = http("POST", "/launch", {"id": "helix-wev"})
    appeared = wait_for(LOG, "window wev at", count=count + 1, seconds=10)
    refused = [http("POST", "/launch", {"id": i})[0] for i in ("gone", "term", "nope", "missing")]
    ws = d.windows()
    new = ws[0]
    m, _ = http("POST", f"/windows/{new['id']}/minimize")
    _, after = http("GET", "/windows")
    state = next((w["state"] for w in after["windows"] if w["id"] == new["id"]), None)
    named = next((w["name"] for w in after["windows"] if w["id"] == new["id"]), None)
    nobody, _ = http("POST", "/windows/999/focus")
    version = after["version"]
    later = threading.Timer(1.0, lambda: http("POST", f"/windows/{new['id']}/focus"))
    later.start()
    t0 = time.time()
    _, waited = http("GET", f"/windows?wait={version}")
    took = time.time() - t0
    check("serve.py", code == 200 and listed["available"] and same and code2 == 200 and names == ["Eventos de Wayland"]
          and apps_list["can_launch"] and launched == 200 and appeared and refused == [404, 404, 404, 404]
          and m == 200 and state == "minimized" and named == "Eventos de Wayland" and nobody == 404
          and waited["version"] != version and 0.5 < took < 5,
          f"/windows as `list` ({same}); /apps {names}; /launch started wev ({launched}, {appeared}), and refused "
          f"Hidden, Terminal, unknown and missing TryExec ({refused}); minimize ({m}, {state}), named by its .desktop "
          f"({named!r}); an unknown window {nobody}; ?wait answered when it changed, after {took:.1f} s")

    # 11. The control connection's watch.
    watch = subprocess.Popen([binary, "ctl", "watch"], env=d.env, stdout=subprocess.PIPE, text=True)
    time.sleep(0.3)
    d.ctl(f"minimize {new['id']}")
    got = []
    t = threading.Thread(target=lambda: got.extend([watch.stdout.readline(), watch.stdout.readline()]), daemon=True)
    t.start()
    t.join(3)
    watch.kill()
    check("watch", len(got) == 2 and got[0].strip() == "ok" and got[1].startswith("changed "), f"it said {got}")

    # The end: SIGTERM, every window asked to close.
    serve.terminate()
    desk.kill()
    d.p.send_signal(signal.SIGTERM)
    ended = wait_for(LOG, "helix-display: ended", seconds=5)
    check("ends", ended, "SIGTERM: it ended")
    for p in (wev,):
        p.kill()
    with open(os.path.join(out, "c1-host-display.log"), "w") as f:
        f.write(read(LOG))
    print(f"C1-HOST: {sum(passed)} of {len(passed)} checks ok")
    return 0 if all(passed) else 1


if __name__ == "__main__":
    sys.exit(main())
