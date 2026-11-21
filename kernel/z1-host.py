#!/usr/bin/env python3
"""ampliacion.md, Z1.1 (the desktop at rest), on the host (kernel/z1-host.sh runs it in a container
with one CPU): helix-display with its screen a file, ui/serve.py and helix-kiosk with Hélix's rules
for WebKit, at native speed.

  z1-host.py HELIX-DISPLAY UI-FOLDER OUT-FOLDER [VARIANT...]

For each variant (by default only "desktop", the page as it is): the shell server and the kiosk are
started, the desktop loads (the kiosk's own page, as kernel/desktop.sh shows it), and after its start
(its GET /apps) and a few seconds more, Z1_IDLE seconds (60) without touching it, the CPU time of the
web process and the kiosk is read from /proc/<pid>/stat. Then a click in the quick note and «hola»
typed, and the CPU of the 10 s after. Each variant says one line, "Z1-HOST <variant>: ..."; the
desktop's says the verdict of Z1.1 too ("Z1.1 PASS|FAIL"); each one's screen goes to OUT as a PNG.
Then a window dragged by its title, and the CPU of those 5 s. The other variants change one thing (a
query of the page, a rule of CSS added at the end of shell.css, the environment, a calm immune
system, or the whole ui/ folder: "before", from Z1_BEFORE) to see what each thing costs; a variant
named more than once is measured each time, and Z1.1 judges the mean of the "desktop" ones.
"""
import json
import os
import shutil
import signal
import struct
import subprocess
import sys
import threading
import time
import zlib

W, H = 1280, 800
RUN = "/tmp/z1run"
FB = "/tmp/z1fb"
FIFO = "/tmp/z1in"
DISPLAY_LOG = "/tmp/z1display.log"
KIOSK = "/tmp/helix-kiosk"
ORIGIN = "http://127.0.0.1:8090"
IDLE = float(os.environ.get("Z1_IDLE", "60"))
SETTLE = 10
# Where the quick note is at 1280x800 (kernel/n13.py, places), and lower with the immune system
# connected (its widget is taller then, with its counts); and the keys of «hola».
NOTE, NOTE_CALM = (W - 160, 420), (W - 160, 500)
# The title bar of the Seguridad window the kiosk's page opens, and where it is dragged to.
TITLE, DRAGGED = (560, 117), (560, 417)
KEYS = (35, 24, 38, 30)
# Z1_REPEAT=n types « hola» n - 1 times more after it, for a clearer measure of what a key costs.
REPEAT = int(os.environ.get("Z1_REPEAT", "1"))
# Hélix's rules for WebKit, as kernel/desktop.sh and helix-session's KIOSK_ENV give them.
RULES = {
    "JSC_useJIT": "0", "GALLIUM_DRIVER": "softpipe", "DRAW_USE_LLVM": "0", "WEBKIT_SKIA_ENABLE_CPU_RENDERING": "1",
    "WEBKIT_SKIA_CPU_PAINTING_THREADS": "0", "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "WEBKIT_DISABLE_COMPOSITING_MODE": "1",
    "GST_PLUGIN_SYSTEM_PATH_1_0": "/nonexistent", "GDK_BACKEND": "wayland",
}
# What each variant changes. "ui": another ui/ folder (kernel/z1-host.sh mounts Z1_BEFORE at
# /before, the page before a change, to measure both alternating); "query": added to the kiosk's
# page; "css": added at the end of shell.css; "js": added at the end of shell.js (it runs once main()
# waits for its first answer); "env": the kiosk's environment; "calm": a running immune system with
# nothing to say, as on a machine with helix watch (its cores breathe with the full effects).
NO_TIMERS = "globalThis.setInterval = () => 0;"
NO_HELIX = "#desktop::after, #lock::after { display: none !important; }"
VARIANTS = {
    "desktop": {},
    "before": {"ui": "/before"},
    "calm": {"calm": True},
    "calm-before": {"ui": "/before", "calm": True},
    "still": {"query": "still"},
    "no-timers": {"js": NO_TIMERS},
    "no-helix": {"css": NO_HELIX},
    "no-ground": {"css": "#desktop::before, #lock::before, #desktop::after, #lock::after { display: none !important; }"},
    "no-shadows": {"css": "*, *::before, *::after { box-shadow: none !important; text-shadow: none !important; }"},
    "compositing": {"env": {"WEBKIT_DISABLE_COMPOSITING_MODE": "0"}},
    "calm-still": {"calm": True, "query": "still"},
    "calm-no-helix": {"calm": True, "css": NO_HELIX},
    "full": {"query": "fx=full"},
    # GTK's settings with the caret that does not blink (gtk-cursor-blink), as a settings.ini.
    # The kiosk's Wayland requests (what it says it repaints: wl_surface.damage_buffer), kept in OUT.
    "wayland": {"env": {"WAYLAND_DEBUG": "client"}, "keep": True},
    "opaque-ground": {"css": "#desktop::before, #lock::before { opacity: 1 !important; }"},
    "no-blink": {"gtk": "[Settings]\ngtk-cursor-blink=false\n"},
    "before-no-blink": {"ui": "/before", "gtk": "[Settings]\ngtk-cursor-blink=false\n"},
    "calm-full": {"calm": True, "query": "fx=full"},
}
TICK = os.sysconf("SC_CLK_TCK")


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def wait_for(path, text, seconds):
    end = time.time() + seconds
    while time.time() < end:
        if text in read(path):
            return True
        time.sleep(0.1)
    return False


def ticks(pid):
    """utime + stime of process `pid` (all its threads), in clock ticks; 0 if it is gone."""
    try:
        with open(f"/proc/{pid}/stat") as f:
            rest = f.read().rsplit(")", 1)[1].split()
        return int(rest[11]) + int(rest[12])
    except (OSError, IndexError, ValueError):
        return 0


def comm(pid):
    return read(f"/proc/{pid}/comm").strip()


def parent(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            return int(f.read().rsplit(")", 1)[1].split()[1])
    except (OSError, IndexError, ValueError):
        return 0


def snapshot(serve_pid, kiosk_pid):
    """CPU ticks so far: this kiosk, its web and network processes, helix-display, serve.py."""
    names = {"WebKitWebProces": "web", "helix-kiosk": "kiosk", "WebKitNetworkPr": "network", "helix-display": "display"}
    got = {k: 0 for k in ("web", "kiosk", "network", "display", "serve")}
    for p in os.listdir("/proc"):
        if not p.isdigit() or comm(p) not in names:
            continue
        kind = names[comm(p)]
        # Only this variant's kiosk and its children: the last one's may still be ending.
        if kind in ("web", "network") and parent(p) != kiosk_pid or kind == "kiosk" and int(p) != kiosk_pid:
            continue
        got[kind] += ticks(p)
    got["serve"] = ticks(serve_pid)
    return got


def png(path):
    """The screen file (XRGB, little endian) as a PNG."""
    with open(FB, "rb") as f:
        raw = f.read(W * H * 4)
    rows = bytearray()
    for y in range(H):
        rows.append(0)
        line = raw[y * W * 4:(y + 1) * W * 4]
        for x in range(W):
            b, g, r = line[x * 4], line[x * 4 + 1], line[x * 4 + 2]
            rows += bytes((r, g, b))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(bytes(rows), 6)) + chunk(b"IEND", b""))


class Display:
    def __init__(self, binary):
        os.makedirs(RUN, mode=0o700, exist_ok=True)
        if not os.path.exists(FIFO):
            os.mkfifo(FIFO)
        self.env = dict(os.environ, XDG_RUNTIME_DIR=RUN, WAYLAND_DISPLAY="wayland-0")
        env = dict(self.env, HELIX_DISPLAY_FB_FILE=f"{FB}:{W}x{H}", HELIX_DISPLAY_INPUT=FIFO)
        self.p = subprocess.Popen([binary], stdout=open(DISPLAY_LOG, "w"), stderr=subprocess.STDOUT, env=env)
        if not wait_for(DISPLAY_LOG, "ready on", 15):
            raise SystemExit("helix-display did not start: " + read(DISPLAY_LOG))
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

    def button(self, down):
        self.ev(1, 0x110, 1 if down else 0)
        self.syn()

    def drag(self, a, b, steps):
        """From `a` to `b` with the button down, in `steps` moves a tenth of a second apart."""
        self.move(*a)
        self.button(True)
        for i in range(1, steps + 1):
            self.move(a[0] + (b[0] - a[0]) * i // steps, a[1] + (b[1] - a[1]) * i // steps)
            time.sleep(0.05)
        self.button(False)

    def click(self, x, y):
        self.move(x, y)
        for down in (1, 0):
            self.ev(1, 0x110, down)
            self.syn()

    def key(self, code):
        for down in (1, 0):
            self.ev(1, code, down)
            self.syn()


def calm_watcher(folder, stop):
    """A running helix watch with nothing to tell: its status.json, fresh every second."""
    os.makedirs(folder, exist_ok=True)
    open(os.path.join(folder, "audit.jsonl"), "w").close()
    while not stop.is_set():
        status = {"time_ms": int(time.time() * 1000), "escalated": [],
                  "counters": {"syscalls": 123456, "policy_blocks": 0, "escalations": {}}}
        with open(os.path.join(folder, "status.json.new"), "w") as f:
            json.dump(status, f)
        os.replace(os.path.join(folder, "status.json.new"), os.path.join(folder, "status.json"))
        stop.wait(1)


def run(name, v, display, ui_src, out):
    ui = f"/tmp/ui-{name}"
    shutil.rmtree(ui, ignore_errors=True)
    shutil.copytree(v.get("ui", ui_src), ui, ignore=shutil.ignore_patterns("test", "*.local.json", "*.local.jsonl", "__pycache__"))
    if v.get("css"):
        with open(os.path.join(ui, "shell.css"), "a", encoding="utf-8", newline="\n") as f:
            f.write("\n" + v["css"] + "\n")
    if v.get("js"):
        with open(os.path.join(ui, "shell.js"), "a", encoding="utf-8", newline="\n") as f:
            f.write("\n" + v["js"] + "\n")
    state = f"/tmp/state-{name}"
    shutil.rmtree(state, ignore_errors=True)
    os.makedirs(state)
    # The first boot's assistant done, as N13's steps and the wakes boot do.
    with open(os.path.join(state, "setup.local.json"), "w") as f:
        f.write('{"done": true}')
    argv = [sys.executable, "-u", os.path.join(ui, "serve.py"), "--state-dir", state, "--port", "8090"]
    stop = threading.Event()
    if v.get("calm"):
        control = f"/tmp/control-{name}"
        threading.Thread(target=calm_watcher, args=(control, stop), daemon=True).start()
        time.sleep(0.5)
        argv += ["--control", control, "--audit", os.path.join(control, "audit.jsonl")]
    serve_log = f"/tmp/serve-{name}.log"
    kiosk_log = f"/tmp/kiosk-{name}.log"
    # As kernel/desktop.sh starts it: next to helix-display (serve_windows asks its control socket).
    serve_env = dict(os.environ, XDG_RUNTIME_DIR=RUN, WAYLAND_DISPLAY="wayland-0", HOME=f"/tmp/home-{name}", TZ="Europe/Madrid")
    os.makedirs(serve_env["HOME"], exist_ok=True)
    serve = subprocess.Popen(argv, stdout=open(serve_log, "w"), stderr=subprocess.STDOUT, env=serve_env, start_new_session=True)
    if not wait_for(serve_log, "Hélix shell:", 20):
        print(f"Z1-HOST {name}: serve.py did not start: {read(serve_log)[-400:]}")
        return None
    env = {"PATH": "/usr/bin:/bin", "HOME": serve_env["HOME"], "XDG_RUNTIME_DIR": RUN, "WAYLAND_DISPLAY": "wayland-0",
           "TZ": "Europe/Madrid", **RULES, **v.get("env", {})}
    os.makedirs(env["HOME"], exist_ok=True)
    if v.get("gtk"):
        os.makedirs(os.path.join(env["HOME"], ".config", "gtk-3.0"), exist_ok=True)
        with open(os.path.join(env["HOME"], ".config", "gtk-3.0", "settings.ini"), "w") as f:
            f.write(v["gtk"])
    if v.get("query"):
        env["HELIX_SHELL"] = f"{ORIGIN}/?unlock&open=security&{v['query']}"
    t0 = time.time()
    kiosk = subprocess.Popen([KIOSK], stdout=open(kiosk_log, "w"), stderr=subprocess.STDOUT, env=env, start_new_session=True)
    loaded = wait_for(kiosk_log, f"shell loaded: {ORIGIN}/", 120)
    t_loaded = time.time() - t0
    started = loaded and wait_for(serve_log, "GET /apps ", 120)
    t_started = time.time() - t0
    boot = snapshot(serve.pid, kiosk.pid)
    time.sleep(SETTLE)
    a = snapshot(serve.pid, kiosk.pid)
    time.sleep(IDLE)
    b = snapshot(serve.pid, kiosk.pid)
    share = {k: 100.0 * (b[k] - a[k]) / TICK / IDLE for k in a}
    both = share["web"] + share["kiosk"]
    png(os.path.join(out, f"{name}.png"))
    # The quick note: a click, 3 s, «hola», and the CPU of the 10 s after the first key.
    display.click(*(NOTE_CALM if v.get("calm") else NOTE))
    time.sleep(2)
    # 5 s with the note's caret there (it blinks, unless GTK is told not to), nothing typed.
    f0 = snapshot(serve.pid, kiosk.pid)
    time.sleep(5)
    c = snapshot(serve.pid, kiosk.pid)
    focused = (c["web"] - f0["web"] + c["kiosk"] - f0["kiosk"]) / TICK
    typed = time.time()
    for k in KEYS + (57, *KEYS) * (REPEAT - 1):
        display.key(k)
    seen = None
    while time.time() - typed < 10:
        if seen is None and any("hola" in read(os.path.join(dp, f)) for dp, _, fs in os.walk(state) for f in fs):
            seen = time.time() - typed
        time.sleep(0.1)
    d = snapshot(serve.pid, kiosk.pid)
    typing = (d["web"] - c["web"] + d["kiosk"] - c["kiosk"]) / TICK
    png(os.path.join(out, f"{name}-typed.png"))
    # A window dragged 300 px down by its title, in 20 moves, and the CPU of the 5 s from the first.
    dragged = time.time()
    display.drag(TITLE, DRAGGED, 20)
    time.sleep(max(0, dragged + 5 - time.time()))
    e = snapshot(serve.pid, kiosk.pid)
    dragging = (e["web"] - d["web"] + e["kiosk"] - d["kiosk"]) / TICK
    print(f"Z1-HOST {name}: loaded {t_loaded:.1f} s, started (GET /apps) {t_started:.1f} s"
          + ("" if started else " (never)") + f"; CPU until then: web {boot['web'] / TICK:.2f} s, kiosk {boot['kiosk'] / TICK:.2f} s; "
          + f"at rest {IDLE:.0f} s: web {share['web']:.2f} %, kiosk {share['kiosk']:.2f} % (both {both:.2f} % of a core), "
          + f"display {share['display']:.2f} %, network {share['network']:.2f} %, serve {share['serve']:.2f} %; "
          + f"in the note 5 s: {focused:.2f} s of CPU; «hola» in the note: {'saved after %.1f s' % seen if seen is not None else 'not saved in 10 s'}, "
          + f"web and kiosk {typing:.2f} s of CPU in those 10 s; a window dragged: {dragging:.2f} s of CPU", flush=True)
    if v.get("keep"):
        shutil.copy(kiosk_log, os.path.join(out, f"kiosk-{name}.log"))
    for p in (kiosk, serve):
        try:
            os.killpg(p.pid, signal.SIGTERM)
        except OSError:
            pass
    stop.set()
    for p in (kiosk, serve):
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
    # The web and network processes do not end with the kiosk (they are left to this process, the
    # container's first): they go too, before the next variant, which they would take CPU from.
    end = time.time() + 15
    while time.time() < end:
        left = [p for p in os.listdir("/proc") if p.isdigit() and comm(p) in ("WebKitWebProces", "WebKitNetworkPr")]
        if not left:
            break
        for p in left:
            try:
                os.kill(int(p), signal.SIGKILL)
            except OSError:
                pass
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            pass
        time.sleep(0.2)
    return both if loaded else None


def main():
    binary, ui, out = sys.argv[1], sys.argv[2], sys.argv[3]
    names = sys.argv[4:] or ["desktop"]
    for n in names:
        if n not in VARIANTS:
            raise SystemExit(f"no variant {n!r}: {', '.join(VARIANTS)}")
    built = subprocess.run(["sh", "-c", f"gcc -O2 -Wall -Wextra -Werror -o {KIOSK} /k/helix-kiosk/kiosk.c "
                            "$(pkg-config --cflags --libs webkit2gtk-4.1)"], capture_output=True, text=True)
    if built.returncode:
        raise SystemExit("helix-kiosk did not build: " + built.stderr)
    print(f"Z1-HOST {os.cpu_count()} CPU(s) seen, {len(os.sched_getaffinity(0))} usable; the screen {W}x{H}", flush=True)
    display = Display(binary)
    desktop = []
    for n in names:
        both = run(n, VARIANTS[n], display, ui, out)
        if n == "desktop" and both is not None:
            desktop.append(both)
    display.p.terminate()
    # With "desktop" more than once (other variants between), their mean.
    verdict = sum(desktop) / len(desktop) if desktop else None
    if verdict is not None:
        print(f"Z1.1 {'PASS' if verdict < 2.0 else 'FAIL'}: the web process and the kiosk, {verdict:.2f} % of a core "
              f"in {IDLE:.0f} s at rest (under 2 %)")
        return 0 if verdict < 2.0 else 1
    return 0 if "desktop" not in names else 1


if __name__ == "__main__":
    sys.exit(main())
