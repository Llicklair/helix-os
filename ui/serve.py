#!/usr/bin/env python3
"""Hélix shell prototype, served to a browser on 127.0.0.1 only.

  python ui/serve.py [--run lab/out/<run>] [--port 8090]     then open http://127.0.0.1:8090
  serve.py --control /run/helix --audit /var/lib/helix/audit.jsonl --learned /var/lib/helix/learn.txt
           --state-dir /var/lib/helix-ui
      on a Hélix machine: the watcher of this very machine, and its first boot's learning
      (os/, docs/sistema.md, hitos C and D)
  --power-dir DIR: the shell may ask to power off or restart, by leaving the request in
      DIR/power for a root unit to carry out (helix-power.path, hito G)

It serves the shell's own files, the desktop composition and its history, and (with
--run) what a `helix watch` of that lab run writes, read-only. It also says what the
machine is (/system) and what runs on it (/processes), read from /proc, and keeps the
desktop's files (/vfs), its alarms and timers (/clock) and its notifications
(/notifications) in its state folder, on this machine's disk.

Hito I: the first boot's assistant (/setup). It keeps what the assistant chose (in the state
folder) and, on a Hélix machine (--setup-dir), leaves the keyboard layout and the time zone for a
root unit to apply (helix-setup.path), only of the lists of setup-lists.json; the name goes into
the composition, with its history.

It keeps the desktop's lock too (hito H1): the password's scrypt derivation, never the
password, and whether it is locked. While it is, it answers nothing but the lock itself
(423 for everything else): locking is not only covering the screen. The default composition is
ui/composition.json; changes go to ui/composition.local.json and every one is appended to
ui/history.local.jsonl (who, why, before, after), so any change can be undone. Nothing
leaves the machine: the page itself forbids every outside request (its CSP).

A loopback server is a stopgap for this browser prototype: the shell of the local profile
will talk to the system directly.
"""

import argparse
import hashlib
import hmac
import http.server
import json
import os
import secrets
import threading
import time

import serve_network  # ampliacion.md, R2: GET and POST /network
import serve_system  # ampliacion.md, S2: /sound, /time, /power, /system and /processes
import serve_immune  # N14.6: the kernel's immune system, for /state
import serve_files  # F1 (docs/ampliacion.md): /files, the person's own files
import serve_guard  # F1 and T1: the session's key, which /files and /pty ask for
import serve_pty    # T1: /pty, the person's shell on a pseudoterminal
# docs/ampliacion.md, L1 and U2: the greeter, a person's session, and Ajustes › Personas, on
# Hélix's own kernel (serve_session.py).
import serve_session
import serve_install  # docs/ampliacion.md, I1: the installer's app (ui/serve_install.py)
# C1: the windows of programs and launching them (docs/ampliacion.md); here, only its routes.
import serve_windows

HERE = os.path.dirname(os.path.realpath(__file__))
DEFAULT = os.path.join(HERE, "composition.json")
# Where the composition you changed and its history live (--state-dir; here by default).
LOCAL = os.path.join(HERE, "composition.local.json")
HISTORY = os.path.join(HERE, "history.local.jsonl")
VFS = os.path.join(HERE, "vfs.local.json")
LOCK_FILE = os.path.join(HERE, "lock.local.json")
CLOCK = os.path.join(HERE, "clock.local.json")
NOTIFICATIONS = os.path.join(HERE, "notifications.local.json")
SETUP = os.path.join(HERE, "setup.local.json")
POWER_DIR = None
SETUP_DIR = None
# Hito J: which version of Hélix runs, from which slot, and how the last update went
# (helix-update-report.service writes it on every boot).
UPDATE_STATUS = "/run/helix-update/status.json"
# Hito I: what the assistant may choose, and where the machine says what it has now.
LISTS = json.load(open(os.path.join(HERE, "setup-lists.json"), encoding="utf-8"))
LAYOUTS = dict(LISTS["layouts"])
ZONES = dict(LISTS["zones"])
KEYBOARD_CONF = "/etc/helix/keyboard.conf"
LOCALTIME = "/etc/localtime"
SETUP_STEPS = ("keyboard", "zone", "you", "immune")
STATIC = {".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".json": "application/json",
          ".svg": "image/svg+xml", ".png": "image/png"}  # the wallpaper's helix (ampliacion.md, Z1)
MAX_BODY = 256 * 1024
MAX_VFS = 8 * 1024 * 1024
# The lock: locked after this long with no use; after FREE_TRIES wrong passwords in a row,
# each further try waits twice as long as the one before (1 s, 2 s, 4 s ... an hour at most).
IDLE_LOCK_S = 300
FREE_TRIES = 5
MAX_WAIT_S = 3600
SCRYPT = {"n": 2 ** 14, "r": 8, "p": 1}
# What the shell may ask for while locked: the lock itself (and its own files, to show it).
# Locking what is locked changes nothing.
WHILE_LOCKED = {("GET", "/lock"), ("POST", "/unlock"), ("POST", "/lock")}


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def composition():
    return json.loads(read(LOCAL) or read(DEFAULT))


def history():
    out = []
    for line in read(HISTORY).splitlines():
        try:
            out.append(json.loads(line))
        except ValueError:
            continue
    return out


def read_json(path):
    try:
        return json.loads(read(path)) if path else None
    except ValueError:
        return None


def learned_report(path):
    """What `helix learn` said on the first boot (learn.txt), and when."""
    text = read(path) if path else ""
    if not text:
        return None
    return {"time_ms": int(os.path.getmtime(path) * 1000), "lines": text.splitlines()[:40]}


def live_state(run, status_path, audit_path, learning_path=None, learned_path=None):
    """What `helix watch` wrote: its status and its audit log (tail). On a Hélix machine,
    also whether the first boot is still learning (start.sh writes learning.json) and what
    it learned."""
    if not status_path:
        return {"connected": False}
    status = read_json(status_path)
    entries = []
    for line in read(audit_path).splitlines():
        try:
            e = json.loads(line)
        except ValueError:
            continue  # the watcher may be writing the last line
        item = {"seq": e["seq"], "time_ms": e["time_ms"], "kind": e["kind"], "text": e["detail"]}
        if e["kind"] == "escalation":
            try:
                d = json.loads(e["detail"])
                item.update(pid=d.get("pid"), program=d.get("program"), level=d.get("to"), text=d.get("explanation", ""))
            except ValueError:
                pass
        entries.append(item)
    return {"connected": True, "run": run, "now_ms": int(time.time() * 1000),
            "status": status, "audit": entries[-120:], "entries": len(entries),
            "learning": read_json(learning_path), "learned": learned_report(learned_path)}


# /system and /processes are serve_system.py's (ampliacion.md, S2).


def write_atomically(path, text):
    with open(path + ".new", "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    os.replace(path + ".new", path)


class Lock:
    """The desktop's lock (H1). The password is never kept: only a random salt and its
    scrypt derivation, in LOCK_FILE. With a password, the desktop starts locked."""

    def __init__(self):
        self.mutex = threading.Lock()
        self.locked = self.has_password()
        self.last_use = time.monotonic()
        self.failures = 0
        self.wait_until = 0.0

    def secret(self):
        s = read_json(LOCK_FILE)
        return s if isinstance(s, dict) and "hash" in s else None

    def has_password(self):
        return self.secret() is not None

    @staticmethod
    def derive(password, salt, n, r, p):
        return hashlib.scrypt(password.encode("utf-8"), salt=bytes.fromhex(salt), n=n, r=r, p=p, dklen=32,
                              maxmem=64 * 1024 * 1024).hex()

    def state(self):
        with self.mutex:
            self._idle()
            return {"has_password": self.has_password(), "locked": self.locked,
                    "wait_s": round(max(0.0, self.wait_until - time.monotonic()), 1), "idle_s": IDLE_LOCK_S}

    def _idle(self):
        if not self.locked and self.has_password() and time.monotonic() - self.last_use > IDLE_LOCK_S:
            self.locked = True

    def is_locked(self):
        with self.mutex:
            self._idle()
            return self.locked

    def used(self):
        with self.mutex:
            self._idle()
            if not self.locked:
                self.last_use = time.monotonic()

    def lock(self):
        with self.mutex:
            if not self.has_password():
                return False
            self.locked = True
            return True

    def _check(self, password):
        """(right, seconds to wait). A try while waiting is not even looked at."""
        now = time.monotonic()
        if now < self.wait_until:
            return False, self.wait_until - now
        s = self.secret()
        if s is None or not isinstance(password, str):
            return False, 0.0
        right = hmac.compare_digest(self.derive(password, s["salt"], s["n"], s["r"], s["p"]), s["hash"])
        if right:
            self.failures = 0
            return True, 0.0
        self.failures += 1
        if self.failures >= FREE_TRIES:
            self.wait_until = now + min(MAX_WAIT_S, 2 ** (self.failures - FREE_TRIES))
        return False, max(0.0, self.wait_until - now)

    def unlock(self, password):
        with self.mutex:
            right, wait = self._check(password)
            if right:
                self.locked = False
                self.last_use = time.monotonic()
            return right, wait

    def set_password(self, current, new):
        """A new password (or none, with `new` None). Changing or removing one needs the
        one there is."""
        with self.mutex:
            if self.has_password():
                right, wait = self._check(current)
                if not right:
                    return "wrong", wait
            if new is None:
                try:
                    os.remove(LOCK_FILE)
                except OSError:
                    pass
                return "ok", 0.0
            if not isinstance(new, str) or len(new) < 4:
                return "short", 0.0
            salt = secrets.token_hex(16)
            write_atomically(LOCK_FILE, json.dumps({"salt": salt, "hash": self.derive(new, salt, **SCRYPT), **SCRYPT}))
            return "ok", 0.0


LOCK = None


def stored(path, default):
    v = read_json(path)
    return v if isinstance(v, dict) else default


def valid_list(v, most):
    return isinstance(v, list) and len(v) <= most and all(isinstance(x, dict) for x in v)


def applied():
    """The keyboard layout and the time zone this machine has now (us and UTC by default)."""
    layout = "us"
    for line in read(KEYBOARD_CONF).splitlines():
        if line.startswith("XKB_DEFAULT_LAYOUT="):
            layout = line.split("=", 1)[1].strip()
    # The zone /etc/localtime links to (Ubuntu's UTC is Etc/UTC).
    try:
        zone = os.readlink(LOCALTIME).split("/zoneinfo/", 1)[1]
    except (OSError, IndexError):
        zone = "UTC"
    return {"keyboard": layout, "timezone": "UTC" if zone in ("Etc/UTC", "UCT", "Etc/UCT") else zone}


def setup_state():
    s = stored(SETUP, {})
    return {"done": bool(s.get("done")), "step": s.get("step") if s.get("step") in SETUP_STEPS else "keyboard",
            "keyboard": s.get("keyboard"), "timezone": s.get("timezone")}


def change_name(name):
    """The person's name, in the composition (the menu and the lock show it), with its history."""
    before = composition()
    after = dict(before, user=name)
    with open(LOCAL, "w", encoding="utf-8", newline="\n") as f:
        json.dump(after, f, indent=2, ensure_ascii=False)
    entry = {"time_ms": int(time.time() * 1000), "who": "tú", "why": f"tu nombre: {name}", "before": before, "after": after}
    with open(HISTORY, "a", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(entry, ensure_ascii=False) + "\n")


ROUTES_GET = {"/network": serve_network.get, **serve_system.GET}
ROUTES_POST = {"/network": serve_network.post, **serve_system.POST}

# The first requests, and any slow one later, go to the log with when each came (since the
# server started) and how long it took: where a slow desktop's time goes, the page's or the
# server's (L1's first chain: Ana's desktop took minutes to be usable). Never the query (the
# session's key goes in one).
STARTED = time.monotonic()
TIMELINE_FIRST = 80
TIMELINE_SLOW = 2.0
timeline_lock = threading.Lock()
timeline_count = [0]


def timeline(method, path, began):
    took = time.monotonic() - began
    with timeline_lock:
        timeline_count[0] += 1
        n = timeline_count[0]
    where, _, query = path.partition("?")
    # A request that waits for a change on purpose (GET /windows?wait) is not a slow one.
    waits = "wait" in [k.split("=")[0] for k in query.split("&")]
    if n <= TIMELINE_FIRST or (took >= TIMELINE_SLOW and not waits):
        print(f"serve: request {n} at {began - STARTED:.1f} s: {method} {where} in {took:.2f} s", flush=True)


class Handler(http.server.BaseHTTPRequestHandler):
    run = None
    status_path = None
    audit_path = None
    learning_path = None
    learned_path = None

    def log_message(self, *args):
        pass

    began = None

    def parse_request(self):
        self.began = time.monotonic()
        return super().parse_request()

    def handle_one_request(self):
        self.began = None
        super().handle_one_request()
        if self.began is not None and getattr(self, "command", None):
            timeline(self.command, self.path, self.began)

    def reply(self, code, body, kind="application/json"):
        data = body.encode("utf-8") if isinstance(body, str) else body
        self.send_response(code)
        self.send_header("Content-Type", kind + "; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def locked_out(self, method, path):
        """While the desktop is locked, everything but the lock is refused (423)."""
        if (method, path) in WHILE_LOCKED or not LOCK.is_locked():
            return False
        self.reply(423, json.dumps({"locked": True, "error": "the desktop is locked"}))
        return True

    def extra(self, method):
        """F1 and T1 (docs/ampliacion.md): the session's key (/?key=), /files and /pty, each in its
        own module; while the desktop is locked, refused as everything else (423)."""
        path, _, query = self.path.partition("?")
        if serve_guard.enter(self, method, path, query):
            return True
        for part in (serve_files, serve_pty):
            if part.owns(path):
                if not self.locked_out(method, path):
                    part.handle(self, method, path, query)
                return True
        return False

    def do_GET(self):
        if serve_session.handle(self, "GET") or self.extra("GET"):
            return None
        path, _, query = self.path.partition("?")
        if path == "/lock":
            # The lock screen says whose desktop it is (hito I4), as a lock screen does.
            return self.reply(200, json.dumps(dict(LOCK.state(), user=composition().get("user")), ensure_ascii=False))
        if serve_windows.serves("GET", path):
            return None if self.locked_out("GET", path) else self.reply(*serve_windows.get(path, query))
        # ampliacion.md, R2 and S2: the network, sound, time, power, the machine and its processes.
        extra = ROUTES_GET.get(path)
        if extra:
            if self.locked_out("GET", path):
                return None
            code, body = extra(query)
            return self.reply(code, json.dumps(body, ensure_ascii=False))
        api = path in ("/composition", "/history", "/state", "/vfs", "/clock", "/notifications", "/setup")
        if api and self.locked_out("GET", path):
            return None
        if path == "/setup":
            # Hito I: what the assistant chose, what the machine has, and what it may choose.
            out = dict(setup_state(), applied=applied(), applies=bool(SETUP_DIR), name=composition().get("user"),
                       layouts=LISTS["layouts"], zones=LISTS["zones"])
            return self.reply(200, json.dumps(out, ensure_ascii=False))
        if path == "/clock":
            return self.reply(200, json.dumps(stored(CLOCK, {"alarms": [], "timers": []}), ensure_ascii=False))
        if path == "/notifications":
            return self.reply(200, json.dumps(stored(NOTIFICATIONS, {"items": [], "dnd": False}), ensure_ascii=False))
        if path == "/composition":
            # ?default=1: the versioned default, to propose going back to it.
            return self.reply(200, read(DEFAULT) if query == "default=1" else json.dumps(composition()))
        if path == "/history":
            return self.reply(200, json.dumps(history()))
        if path == "/state":
            live = live_state(self.run, self.status_path, self.audit_path, self.learning_path, self.learned_path)
            # N14.6: with no `helix watch` to read, on Hélix's own kernel the immune system is the
            # kernel's (serve_immune.py, from /proc/helix).
            if not live["connected"]:
                live = serve_immune.state() or live
            return self.reply(200, json.dumps(live))
        if path == "/vfs":
            text = read(VFS)
            return self.reply(200, text) if text else self.reply(404, json.dumps({"empty": True}))
        # I1: the installer's app.
        if path.startswith("/install/"):
            return None if self.locked_out("GET", path) else serve_install.get(self, path)
        name = "index.html" if path == "/" else path.lstrip("/")
        full = os.path.realpath(os.path.join(HERE, name))
        ext = os.path.splitext(full)[1]
        # Only the shell's own files: nothing outside ui/, and no local state files.
        if not full.startswith(HERE + os.sep) or ext not in STATIC or ".local." in full or not os.path.isfile(full):
            return self.reply(404, "not found\n", "text/plain")
        with open(full, "rb") as f:
            return self.reply(200, f.read(), STATIC[ext])

    def body(self, limit):
        size = int(self.headers.get("Content-Length", 0))
        if size > limit:
            return None
        return json.loads(self.rfile.read(size))

    def do_DELETE(self):
        if serve_session.handle(self, "DELETE"):
            return
        if not self.extra("DELETE"):
            self.reply(404, "not found\n", "text/plain")

    def do_POST(self):
        if serve_session.handle(self, "POST") or self.extra("POST"):
            return None
        if self.locked_out("POST", self.path):
            return None
        try:
            data = self.body(MAX_BODY) or {}
        except ValueError:
            data = {}
        if not isinstance(data, dict):
            data = {}
        # I1: the installer's app.
        if self.path == "/install":
            return serve_install.post(self, data)
        if self.path == "/unlock":
            right, wait = LOCK.unlock(data.get("password"))
            if right:
                return self.reply(200, json.dumps({"ok": True}))
            # 429 while it has to wait before trying again; 403 for a wrong one.
            return self.reply(429 if wait else 403, json.dumps({"ok": False, "wait_s": round(wait, 1)}))
        if self.path == "/lock":
            if not LOCK.lock():
                return self.reply(409, json.dumps({"error": "choose a password first"}))
            return self.reply(200, json.dumps({"ok": True}))
        if self.path == "/activity":
            LOCK.used()
            return self.reply(200, json.dumps({"ok": True}))
        if self.path == "/password":
            result, wait = LOCK.set_password(data.get("current"), data.get("password"))
            code = {"ok": 200, "wrong": 403, "short": 400}[result]
            return self.reply(code, json.dumps({"result": result, "wait_s": round(wait, 1)}))
        if self.path == "/setup":
            return self.first_boot(data)
        if serve_windows.serves("POST", self.path):
            return self.reply(*serve_windows.post(self.path, data))
        # ampliacion.md, R2 and S2 (power goes through E1 now: serve_system.power).
        extra = ROUTES_POST.get(self.path)
        if not extra:
            return self.reply(404, "not found\n", "text/plain")
        code, body = extra(data)
        return self.reply(code, json.dumps(body, ensure_ascii=False))

    def first_boot(self, data):
        """Hito I: what the assistant chose: a keyboard layout and a time zone of the lists (for
        the root unit to apply, on a Hélix machine), the person's name, the step it is at, and
        whether it is done. Anything else is refused, and nothing of it is kept."""
        keyboard, zone, name, step = data.get("keyboard"), data.get("timezone"), data.get("name"), data.get("step")
        if keyboard is not None and keyboard not in LAYOUTS:
            return self.reply(400, json.dumps({"error": "a keyboard layout of the list"}))
        if zone is not None and zone not in ZONES:
            return self.reply(400, json.dumps({"error": "a time zone of the list"}))
        if name is not None and (not isinstance(name, str) or not name.strip() or len(name.strip()) > 40):
            return self.reply(400, json.dumps({"error": "a name of 1 to 40 characters"}))
        if step is not None and step not in SETUP_STEPS:
            return self.reply(400, json.dumps({"error": "a step of the assistant"}))
        state = stored(SETUP, {})
        for key, value in (("keyboard", keyboard), ("timezone", zone), ("step", step)):
            if value is not None:
                state[key] = value
        if data.get("done") is True:
            state["done"] = True
        write_atomically(SETUP, json.dumps(state, ensure_ascii=False))
        if zone is not None:
            serve_system.save_zone(zone)  # S2: in the person's home, for the session's TZ
        if name is not None:
            change_name(name.strip())
        asked = keyboard is not None or zone is not None
        if asked and SETUP_DIR:
            # Only what the assistant chose: the root unit applies each line it gets.
            request = "".join(f"{key}={state[key]}\n" for key in ("keyboard", "timezone") if state.get(key))
            write_atomically(os.path.join(SETUP_DIR, "setup"), request)
        return self.reply(200, json.dumps({"ok": True, "applying": asked and bool(SETUP_DIR)}))

    def do_PUT(self):
        if serve_session.handle(self, "PUT"):
            return None
        if self.locked_out("PUT", self.path):
            return None
        if self.path == "/vfs":
            try:
                data = self.body(MAX_VFS) or {}
            except ValueError:
                data = {}
            tree, trash = data.get("tree"), data.get("trash", {})
            if not isinstance(tree, dict) or not isinstance(trash, dict):
                return self.reply(400, json.dumps({"error": "a file tree is an object"}))
            # trash: where each thing in the Papelera came from (H3).
            write_atomically(VFS, json.dumps({"tree": tree, "trash": trash}, ensure_ascii=False))
            return self.reply(200, json.dumps({"ok": True}))
        if self.path in ("/clock", "/notifications"):
            try:
                data = self.body(MAX_BODY) or {}
            except ValueError:
                data = None
            if self.path == "/clock":
                ok = isinstance(data, dict) and valid_list(data.get("alarms"), 100) and valid_list(data.get("timers"), 100)
                kept = ok and {"alarms": data["alarms"], "timers": data["timers"]}
            else:
                ok = isinstance(data, dict) and valid_list(data.get("items"), 200) and isinstance(data.get("dnd"), bool)
                kept = ok and {"items": data["items"], "dnd": data["dnd"]}
            if not ok:
                return self.reply(400, json.dumps({"error": "not what this keeps"}))
            write_atomically(CLOCK if self.path == "/clock" else NOTIFICATIONS, json.dumps(kept, ensure_ascii=False))
            return self.reply(200, json.dumps({"ok": True}))
        if self.path != "/composition":
            return self.reply(404, "not found\n", "text/plain")
        size = int(self.headers.get("Content-Length", 0))
        if size > MAX_BODY:
            return self.reply(413, json.dumps({"error": "too big"}))
        try:
            change = json.loads(self.rfile.read(size))
            after = change["composition"]
            if not isinstance(after, dict):
                raise ValueError("a composition is an object")
        except (ValueError, KeyError) as e:
            return self.reply(400, json.dumps({"error": f"bad change: {e}"}))
        before = composition()
        with open(LOCAL, "w", encoding="utf-8", newline="\n") as f:
            json.dump(after, f, indent=2, ensure_ascii=False)
        entry = {"time_ms": int(time.time() * 1000), "who": str(change.get("who", "tú"))[:80],
                 "why": str(change.get("why", ""))[:300], "before": before, "after": after}
        with open(HISTORY, "a", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(entry, ensure_ascii=False) + "\n")
        return self.reply(200, json.dumps({"ok": True}))


def main():
    global LOCAL, HISTORY, VFS, LOCK_FILE, CLOCK, NOTIFICATIONS, SETUP, POWER_DIR, SETUP_DIR, LOCK, IDLE_LOCK_S, UPDATE_STATUS
    ap = argparse.ArgumentParser()
    ap.add_argument("--run", help="a lab run folder (lab/out/<run>) to show live")
    ap.add_argument("--control", help="the control folder of a running helix watch (its status.json)")
    ap.add_argument("--audit", help="that watcher's audit log")
    ap.add_argument("--learned", help="what helix learn said on the first boot (learn.txt)")
    ap.add_argument("--state-dir", help="where to keep the composition you change and its history")
    ap.add_argument("--power-dir", help="where to leave power-off and restart requests for a root unit")
    ap.add_argument("--setup-dir", help="where to leave the assistant's keyboard and time zone for a root unit (hito I)")
    ap.add_argument("--update-status", help="what helix-update-report says of the version and the last update (hito J)")
    ap.add_argument("--port", type=int, default=8090)
    ap.add_argument("--idle-lock", type=int, default=IDLE_LOCK_S, help="seconds without use before it locks (for tests)")
    # ampliacion.md, R2 and S2: trees of files standing for the machine's, for the host's tests.
    ap.add_argument("--net-root", help="read /sys/class/net, /proc/net/route, resolv.conf and proposals under DIR")
    ap.add_argument("--proc-root", help="read /proc, /etc/passwd and /etc/helix/version under DIR")
    ap.add_argument("--zoneinfo", help="the zone files (TZif) to use instead of /usr/share/zoneinfo")
    ap.add_argument("--sound-socket", help="helix-sound's socket (/tmp/helix/sound.sock)")
    ap.add_argument("--launch-socket", help="helix-launch's control socket (/tmp/helix/launch.sock)")
    ap.add_argument("--time-socket", help="helix-time's socket (/tmp/helix/time.sock)")
    for part in (serve_files, serve_pty, serve_guard):
        part.add_arguments(ap)  # --home, --terminal, --key-file
    serve_session.add_args(ap)
    serve_windows.add_arguments(ap)
    args = ap.parse_args()
    serve_session.configure(args)
    serve_windows.configure(args)
    IDLE_LOCK_S = args.idle_lock
    if args.state_dir:
        os.makedirs(args.state_dir, exist_ok=True)
        LOCAL = os.path.join(args.state_dir, "composition.local.json")
        HISTORY = os.path.join(args.state_dir, "history.local.jsonl")
        VFS = os.path.join(args.state_dir, "vfs.local.json")
        LOCK_FILE = os.path.join(args.state_dir, "lock.local.json")
        CLOCK = os.path.join(args.state_dir, "clock.local.json")
        NOTIFICATIONS = os.path.join(args.state_dir, "notifications.local.json")
        SETUP = os.path.join(args.state_dir, "setup.local.json")
    POWER_DIR = args.power_dir
    SETUP_DIR = args.setup_dir
    UPDATE_STATUS = args.update_status or UPDATE_STATUS
    serve_network.configure(args.net_root)
    serve_system.configure(proc_root=args.proc_root, update_status=UPDATE_STATUS, state_dir=os.path.dirname(SETUP),
                           home=args.home, power_dir=POWER_DIR, zones=ZONES, zoneinfo_dir=args.zoneinfo,
                           sound_socket=args.sound_socket, launch_socket=args.launch_socket, time_socket=args.time_socket)
    LOCK = serve_session.make_lock(Lock) or Lock()
    if serve_session.SESSION_SOCKET is not None:
        serve_system.BROKER = serve_session.broker  # L1: the system's services, through the session
        serve_windows.CTL_FD = serve_session.ctl_fd  # C1 in a session: helix-display's sockets
        serve_system.SOUND_FD = serve_session.sound_fd  # and helix-sound's (L1's note on the sound)
        serve_windows.WAYLAND_FD = serve_session.wayland_fd
    # F1 and T1: the person's files and shell, only for the page that has the session's key.
    serve_files.configure(args.home)
    serve_pty.configure(args.terminal, args.home)
    if (args.home or args.terminal) and not serve_session.TOKEN:
        serve_guard.configure(args.key_file or os.path.join(args.state_dir or HERE, "key.local.json"), args.port)
    elif serve_session.TOKEN and args.key_file:
        # In a session the key is the session's secret: written where the session says (its own
        # folder, 0700), 0600, with its cookie's name, for what talks to serve.py as the page does
        # (ui/test/session_check.py, F1.2, F1.3 and T1.3 on Hélix).
        serve_guard.write_private(args.key_file, json.dumps(
            {"key": serve_session.TOKEN, "port": args.port, "cookie": serve_session.COOKIE}) + "\n")
    if args.run:
        Handler.run = os.path.basename(os.path.normpath(args.run))
        Handler.status_path = os.path.join(args.run, "control", "status.json")
        Handler.audit_path = os.path.join(args.run, "audit.jsonl")
    if args.control:
        Handler.run = None   # not a lab run: this very machine
        Handler.status_path = os.path.join(args.control, "status.json")
        Handler.audit_path = args.audit or "/var/lib/helix/audit.jsonl"
        Handler.learning_path = os.path.join(args.control, "learning.json")
        Handler.learned_path = args.learned
    print(f"Hélix shell: http://127.0.0.1:{args.port}" + (f"  (live: {Handler.run or 'this machine'})" if Handler.status_path else ""))
    http.server.ThreadingHTTPServer(("127.0.0.1", args.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
