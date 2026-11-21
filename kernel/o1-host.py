#!/usr/bin/env python3
"""ampliacion.md, O1, on the host (kernel/o1-host.sh runs it in a container): helix-display with
GNOME's calculator and text editor, the session bus, and a GTK 3 window, used with the test's
input through the FIFO.

  o1-host.py schemas APPS-FOLDER     (as root) kernel/apps's .gschema.override beside the
                                     schemas, compiled, as n13-build.sh does for the disk
  o1-host.py HELIX-DISPLAY HELIX-SESSION OUT-FOLDER   (as the person, 1000) the checks

Each check says one line, "O1-HOST name: ok|NO — what it saw"; it exits with 0 only if all are
ok. The bus is helix-session's (`helix-session --bus`, the same code the session runs).
"""
import glob
import os
import shutil
import signal
import struct
import subprocess
import sys
import time

W, H = 1280, 800
RUN = "/tmp/run-1000"
HOME = "/tmp/home"
FB = "/tmp/o1fb"
FIFO = "/tmp/o1in"
LOG = "/tmp/o1display.log"
BUS = f"{RUN}/bus"

# evdev's key codes.
KEY = {"1": 2, "2": 3, "3": 4, "4": 5, "5": 6, "8": 9, "h": 35, "o": 24, "l": 38, "a": 30, "t": 20, "x": 45,
       "s": 31, "c": 46, "v": 47, ".": 52, "enter": 28, "ctrl": 29, "shift": 42, "esc": 1}

GTK3_WINDOW = r'''
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk
GLib.set_prgname("helix-o1-gtk3")
w = Gtk.Window(title="Ventana GTK 3")
w.set_default_size(300, 80)
e = Gtk.Entry()
e.set_text("gtk3")
e.connect("changed", lambda x: print("text", x.get_text(), flush=True))
w.add(e)
w.connect("destroy", Gtk.main_quit)
w.show_all()
Gtk.main()
'''

passed = []


def check(name, ok, detail):
    print(f"O1-HOST {name}: {'ok' if ok else 'NO'} — {detail}")
    passed.append(bool(ok))


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def wait_for(path, text, count=1, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if read(path).count(text) >= count:
            return True
        time.sleep(0.1)
    return False


def wait_file(path, want, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if read(path) == want:
            return True
        time.sleep(0.2)
    return False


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

    def click(self, x, y, settle=0.6):
        self.move(x, y)
        self.ev(1, 0x110, 1)
        self.syn()
        self.ev(1, 0x110, 0)
        self.syn()
        time.sleep(settle)

    def key(self, name, down):
        self.ev(1, KEY[name], 1 if down else 0)
        self.syn()

    def tap(self, name):
        self.key(name, True)
        self.key(name, False)
        time.sleep(0.08)

    def type(self, text):
        for ch in text:
            if ch == "*":
                self.key("shift", True)
                self.tap("8")
                self.key("shift", False)
            else:
                self.tap(ch)
        time.sleep(0.3)

    def combo(self, name):
        """Ctrl+name."""
        self.key("ctrl", True)
        self.tap(name)
        self.key("ctrl", False)
        time.sleep(0.6)

    def ctl(self, order):
        r = subprocess.run([self.binary, "ctl", *order.split()], env=self.env, capture_output=True, text=True, timeout=10)
        return r.stdout.splitlines()

    def selection(self):
        lines = self.ctl("selection")
        return lines[0] if lines else ""


def placed(name):
    """Where helix-display put a window of app_id `name`: (x, y, w, h)."""
    for line in read(LOG).splitlines():
        if line.startswith(f"helix-display: window {name} at "):
            at, wh = line.split(" at ")[1].split(", ")
            x, y = map(int, at.split(","))
            w, h = map(int, wh.split("x"))
            return x, y, w, h
    return None


def schemas(apps):
    """The schemas as the disk has them: with O1's override (R9: the calculator downloads nothing)."""
    for f in glob.glob(os.path.join(apps, "*.gschema.override")):
        shutil.copy(f, "/usr/share/glib-2.0/schemas/90_helix-" + os.path.basename(f))
    subprocess.run(["glib-compile-schemas", "/usr/share/glib-2.0/schemas"], check=True)
    return 0


def main():
    if sys.argv[1] == "schemas":
        return schemas(sys.argv[2])
    binary, session, out = sys.argv[1], sys.argv[2], sys.argv[3]
    os.makedirs(HOME, exist_ok=True)
    # The test's own setting, as kernel/o1-steps.sh's: a text cursor that does not blink.
    os.makedirs(f"{HOME}/.config/glib-2.0/settings", exist_ok=True)
    with open(f"{HOME}/.config/glib-2.0/settings/keyfile", "w", encoding="utf-8") as f:
        f.write("[org/gnome/desktop/interface]\ncursor-blink=false\nenable-animations=false\n")
    d = Display(binary)
    # kernel/o1-debs.sh: every file O1's programs open, traced (O1_PROBE, a folder), for its list.
    probe = os.environ.get("O1_PROBE")

    def traced(argv, name, calls="openat,execve"):
        if not probe:
            return argv
        return ["strace", "-f", "-qq", "-e", f"trace={calls}", "-o", f"{probe}/{name}.trace"] + argv

    # The bus, as the session starts it (helix-session's bus.rs).
    bus = subprocess.Popen(traced([session, "--bus"], "bus"), stdout=open("/tmp/o1bus.log", "w"),
                           stderr=subprocess.STDOUT, env=dict(d.env, HOME=HOME))
    up = wait_for("/tmp/o1bus.log", "the session bus at", seconds=30)
    st = os.stat(BUS) if os.path.exists(BUS) else None
    folder = os.stat(RUN)
    mode = oct(st.st_mode & 0o777) if st else "none"
    check("the bus", up and mode == "0o700" and st.st_uid == os.getuid() and oct(folder.st_mode & 0o777) == "0o700",
          f"{read('/tmp/o1bus.log').strip()!r}; {BUS}: {mode}, uid {st.st_uid if st else '-'}; "
          f"{RUN}: {oct(folder.st_mode & 0o777)}, uid {folder.st_uid}")
    env = dict(d.env, HOME=HOME, DBUS_SESSION_BUS_ADDRESS=f"unix:path={BUS}", GSK_RENDERER="cairo", GTK_A11Y="none",
               GSETTINGS_BACKEND="keyfile")

    def start(argv, name, trace=False):
        if trace and not probe:
            argv = ["strace", "-f", "-qq", "-e", "trace=connect", "-o", f"/tmp/{name}.trace"] + argv
        elif probe and name != "gtk3":
            # (The GTK 3 window stands for the desktop, whose files are N13's.)
            argv = traced(argv, name, "openat,execve,connect")
        return subprocess.Popen(argv, stdout=open(f"/tmp/{name}.out", "w"), stderr=open(f"/tmp/{name}.err", "w"),
                                env=env, cwd=HOME)

    # 1. The calculator: 12*34 and Enter, and its copy of what it shows.
    calc = start(["gnome-calculator"], "calc", trace=True)
    if probe:
        # Its trace is the probe's; its connects are in it.
        os.symlink(f"{probe}/calc.trace", "/tmp/calc.trace")
    ok = wait_for(LOG, "window org.gnome.Calculator at", seconds=30)
    time.sleep(3)
    d.type("12*34")
    d.tap("enter")
    time.sleep(1.5)
    shutil.copy(FB, os.path.join(out, "calculator.raw"))
    d.combo("c")
    time.sleep(0.5)
    said = d.selection()
    check("the calculator", ok and said == "selection 408", f"placed at {placed('org.gnome.Calculator')}; ctl selection: {said!r}")

    # 2. The editor: hola, Ctrl+S, o1.txt (its completion's menu, made anew, too) and Enter.
    editor = start(["gnome-text-editor"], "editor")
    ok = wait_for(LOG, "window org.gnome.TextEditor at", seconds=30)
    time.sleep(3)
    d.type("hola")
    d.combo("s")
    dialog = wait_for(LOG, "window ", count=3, seconds=15)
    time.sleep(2)
    # The dialog selects the name but not its ".txt": all of it, then the name.
    d.combo("a")
    d.type("o1.txt")
    time.sleep(1)
    d.tap("enter")
    saved = wait_file(f"{HOME}/o1.txt", "hola\n")
    alive = editor.poll() is None
    check("the editor saves", ok and dialog and saved and alive,
          f"placed at {placed('org.gnome.TextEditor')}; the dialog {dialog}; ~/o1.txt {read(f'{HOME}/o1.txt')!r}; "
          f"files {sorted(glob.glob(HOME + '/*'))}; still there {alive}")

    # 3. The calculator's result, to the editor: a click on its header, Ctrl+C; a click in the
    #    editor, Ctrl+A, Ctrl+V, Ctrl+S.
    cx, cy, cw, ch = placed("org.gnome.Calculator") or (32, 32, 360, 490)
    ex, ey, ew, eh = placed("org.gnome.TextEditor") or (80, 80, 700, 520)
    d.click(cx + 120, cy + 22)
    d.combo("c")
    d.click(ex + ew // 2, ey + eh // 2)
    d.combo("a")
    d.combo("v")
    d.combo("s")
    pasted = wait_file(f"{HOME}/o1.txt", "408\n")
    check("calculator to editor", pasted, f"~/o1.txt {read(f'{HOME}/o1.txt')!r}")

    # 4. The editor to GTK 3 (as the desktop's kiosk is), and back.
    gtk3 = start(["python3", "-c", GTK3_WINDOW], "gtk3")
    wait_for(LOG, "window helix-o1-gtk3 at", seconds=30)
    time.sleep(2)
    d.click(ex + ew // 2, ey + eh // 2)
    d.combo("a")
    d.combo("c")
    # The editor covers it: brought to the front as the taskbar would, then a click in it.
    ids = {w.split()[4]: w.split()[1] for w in d.ctl("list") if w.startswith("window ")}
    d.ctl(f"focus {ids.get('helix-o1-gtk3', 0)}")
    gx, gy, gw, gh = placed("helix-o1-gtk3") or (128, 128, 300, 80)
    d.click(gx + gw // 2, gy + gh // 2)
    d.combo("a")
    d.combo("v")
    got = wait_for("/tmp/gtk3.out", "text 408")
    check("editor to GTK 3", got, f"GTK 3 at {placed('helix-o1-gtk3')}; it said {read('/tmp/gtk3.out').splitlines()[-3:]}")
    d.type("5")
    d.combo("a")
    d.combo("c")
    said = d.selection()
    d.ctl(f"focus {ids.get('org.gnome.TextEditor', 0)}")
    d.click(ex + ew // 2, ey + eh // 2)
    d.combo("a")
    d.combo("v")
    d.combo("s")
    back = wait_file(f"{HOME}/o1.txt", "4085\n")
    check("GTK 3 to the editor", back and said == "selection 4085", f"ctl selection {said!r}; ~/o1.txt {read(f'{HOME}/o1.txt')!r}")

    # 5. The bus: both programs are on it (the calculator is GApplication's NON_UNIQUE: no name of
    #    its own, but its connection), each connection the process it is.
    def ask_bus(method, *args):
        argv = traced(["dbus-send", "--session", "--print-reply", "--dest=org.freedesktop.DBus",
                       "/org/freedesktop/DBus", f"org.freedesktop.DBus.{method}", *args], f"dbus-send-{method}")
        r = subprocess.run(argv, env=env, capture_output=True, text=True, timeout=10)
        return [w.strip('"') for line in r.stdout.splitlines()[1:] for w in line.split()[1:2]]

    on_bus = {}
    for name in ask_bus("ListNames"):
        pid = ask_bus("GetConnectionUnixProcessID", f"string:{name}")
        if pid and pid[0].isdigit():
            on_bus[name] = os.path.basename(read(f"/proc/{pid[0]}/cmdline").split("\0")[0])
    progs = sorted(set(on_bus.values()) & {"gnome-calculator", "gnome-text-editor"})
    check("both on the bus", progs == ["gnome-calculator", "gnome-text-editor"], f"{on_bus}")

    # 6. Nothing went out (R9): the calculator connected to nothing of the network.
    trace = read("/tmp/calc.trace")
    inet = [line for line in trace.splitlines() if "AF_INET" in line]
    downloads = [line for line in read("/tmp/calc.err").splitlines() if "download" in line.lower()]
    check("nothing goes out", not inet and not downloads, f"inet connects {inet[:3]}; downloads {downloads[:2]}")

    # 7. Everything ends with the server.
    d.p.send_signal(signal.SIGTERM)
    try:
        d.p.wait(timeout=10)
    except subprocess.TimeoutExpired:
        d.p.kill()
    for p in (calc, editor, gtk3):
        try:
            p.wait(timeout=5)
        except subprocess.TimeoutExpired:
            p.kill()
    bus.send_signal(signal.SIGTERM)
    try:
        bus.wait(timeout=5)
    except subprocess.TimeoutExpired:
        bus.kill()
    check("the bus ends", "the session bus ended" in read("/tmp/o1bus.log"),
          f"{read('/tmp/o1bus.log').strip().splitlines()[-1:]}; its socket still there: {os.path.exists(BUS)}")
    errors = [line for line in read(LOG).splitlines() if line.startswith("helix-display: client ")
              and "closed the connection" not in line and "the server ended" not in line]
    check("no client thrown out", not errors, f"{errors[:3]}")
    shutil.copy(LOG, os.path.join(out, "display.log"))
    for name in ("calc", "editor", "gtk3"):
        if os.path.exists(f"/tmp/{name}.err"):
            shutil.copy(f"/tmp/{name}.err", os.path.join(out, f"{name}.err"))
    print(f"O1-HOST: {sum(passed)} of {len(passed)} checks ok")
    return 0 if all(passed) else 1


if __name__ == "__main__":
    sys.exit(main())
