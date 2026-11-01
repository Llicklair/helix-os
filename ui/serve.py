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
desktop's files (/vfs) in its state folder, on this machine's disk. The default composition is
ui/composition.json; changes go to ui/composition.local.json and every one is appended to
ui/history.local.jsonl (who, why, before, after), so any change can be undone. Nothing
leaves the machine: the page itself forbids every outside request (its CSP).

A loopback server is a stopgap for this browser prototype: the shell of the local profile
will talk to the system directly.
"""

import argparse
import http.server
import json
import os
import threading
import time

HERE = os.path.dirname(os.path.realpath(__file__))
DEFAULT = os.path.join(HERE, "composition.json")
# Where the composition you changed and its history live (--state-dir; here by default).
LOCAL = os.path.join(HERE, "composition.local.json")
HISTORY = os.path.join(HERE, "history.local.jsonl")
VFS = os.path.join(HERE, "vfs.local.json")
POWER_DIR = None
POWER_ACTIONS = ("poweroff", "reboot")
STATIC = {".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".json": "application/json",
          ".svg": "image/svg+xml"}
MAX_BODY = 256 * 1024
MAX_VFS = 8 * 1024 * 1024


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


def meminfo():
    out = {}
    for line in read("/proc/meminfo").splitlines():
        key, _, value = line.partition(":")
        if value.strip().endswith("kB"):
            out[key] = int(value.split()[0]) * 1024
    return out


def system_info():
    """What this machine is, as Linux tells it (not available off a Linux machine)."""
    if not os.path.exists("/proc/meminfo"):
        return {"available": False}
    release = dict(line.split("=", 1) for line in read("/etc/os-release").splitlines() if "=" in line)
    uname = os.uname()
    cpus = [line.split(":", 1)[1].strip() for line in read("/proc/cpuinfo").splitlines() if line.startswith("model name")]
    mem = meminfo()
    disk = os.statvfs("/")
    return {
        "available": True,
        "system": release.get("PRETTY_NAME", "").strip('"'),
        "hostname": uname.nodename,
        "kernel": uname.release,
        "machine": uname.machine,
        "cpu": cpus[0] if cpus else uname.machine,
        "cpus": len(cpus) or os.cpu_count(),
        "memory_total": mem.get("MemTotal", 0),
        "memory_available": mem.get("MemAvailable", 0),
        "disk_total": disk.f_blocks * disk.f_frsize,
        "disk_free": disk.f_bavail * disk.f_frsize,
        "uptime_s": float(read("/proc/uptime").split()[0] or 0),
    }


SAMPLES = {}  # pid -> (CPU ticks, when): the CPU share is measured between two reads
SAMPLES_LOCK = threading.Lock()


def processes():
    """Every process of the machine, from /proc: what it is, its CPU and memory, and
    whether Hélix watches it (its cgroup is under helix.service: watched, limited or
    quarantine)."""
    global SAMPLES
    if not os.path.isdir("/proc/self"):
        return {"available": False}
    hz, page, now = os.sysconf("SC_CLK_TCK"), os.sysconf("SC_PAGE_SIZE"), time.monotonic()
    users, out, fresh = {}, [], {}
    with SAMPLES_LOCK:
        for name in os.listdir("/proc"):
            if not name.isdigit():
                continue
            stat = read(f"/proc/{name}/stat")
            if ")" not in stat:
                continue  # it ended while being read
            comm = stat[stat.index("(") + 1:stat.rindex(")")]
            fields = stat[stat.rindex(")") + 2:].split()
            ticks = int(fields[11]) + int(fields[12])
            pid = int(name)
            fresh[pid] = (ticks, now)
            before = SAMPLES.get(pid)
            cpu = (ticks - before[0]) / hz / (now - before[1]) * 100 if before and now > before[1] else 0.0
            cgroup = read(f"/proc/{name}/cgroup").strip().rpartition("::")[2]
            helix = next((p for p in ("watched", "limited", "quarantine") if f"/helix.service/{p}" in cgroup), None)
            uid = next((line.split()[1] for line in read(f"/proc/{name}/status").splitlines() if line.startswith("Uid:")), "?")
            if uid not in users:
                try:
                    import pwd
                    users[uid] = pwd.getpwuid(int(uid)).pw_name
                except (KeyError, ValueError, ImportError):
                    users[uid] = uid  # a dynamic user, or no name for it
            out.append({"pid": pid, "name": comm, "state": fields[0], "cpu": round(cpu, 1),
                        "memory": int(fields[21]) * page, "user": users[uid], "helix": helix})
        SAMPLES = fresh
    return {"available": True, "processes": out, "memory_total": meminfo().get("MemTotal", 0)}


def write_atomically(path, text):
    with open(path + ".new", "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    os.replace(path + ".new", path)


class Handler(http.server.BaseHTTPRequestHandler):
    run = None
    status_path = None
    audit_path = None
    learning_path = None
    learned_path = None

    def log_message(self, *args):
        pass

    def reply(self, code, body, kind="application/json"):
        data = body.encode("utf-8") if isinstance(body, str) else body
        self.send_response(code)
        self.send_header("Content-Type", kind + "; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/composition":
            # ?default=1: the versioned default, to propose going back to it.
            return self.reply(200, read(DEFAULT) if query == "default=1" else json.dumps(composition()))
        if path == "/history":
            return self.reply(200, json.dumps(history()))
        if path == "/state":
            return self.reply(200, json.dumps(live_state(self.run, self.status_path, self.audit_path,
                                                         self.learning_path, self.learned_path)))
        if path == "/system":
            return self.reply(200, json.dumps(system_info()))
        if path == "/processes":
            return self.reply(200, json.dumps(processes()))
        if path == "/vfs":
            text = read(VFS)
            return self.reply(200, text) if text else self.reply(404, json.dumps({"empty": True}))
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

    def do_POST(self):
        if self.path != "/power":
            return self.reply(404, "not found\n", "text/plain")
        try:
            action = (self.body(MAX_BODY) or {}).get("action")
        except ValueError:
            action = None
        if action not in POWER_ACTIONS:
            return self.reply(400, json.dumps({"error": "the shell can only ask to power off or restart"}))
        if not POWER_DIR:
            return self.reply(501, json.dumps({"error": "not a Hélix machine: nothing here can be powered off"}))
        write_atomically(os.path.join(POWER_DIR, "power"), action + "\n")
        return self.reply(200, json.dumps({"ok": True, "action": action}))

    def do_PUT(self):
        if self.path == "/vfs":
            try:
                tree = (self.body(MAX_VFS) or {}).get("tree")
            except ValueError:
                tree = None
            if not isinstance(tree, dict):
                return self.reply(400, json.dumps({"error": "a file tree is an object"}))
            write_atomically(VFS, json.dumps({"tree": tree}, ensure_ascii=False))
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
    ap = argparse.ArgumentParser()
    ap.add_argument("--run", help="a lab run folder (lab/out/<run>) to show live")
    ap.add_argument("--control", help="the control folder of a running helix watch (its status.json)")
    ap.add_argument("--audit", help="that watcher's audit log")
    ap.add_argument("--learned", help="what helix learn said on the first boot (learn.txt)")
    ap.add_argument("--state-dir", help="where to keep the composition you change and its history")
    ap.add_argument("--power-dir", help="where to leave power-off and restart requests for a root unit")
    ap.add_argument("--port", type=int, default=8090)
    args = ap.parse_args()
    global LOCAL, HISTORY, VFS, POWER_DIR
    if args.state_dir:
        os.makedirs(args.state_dir, exist_ok=True)
        LOCAL = os.path.join(args.state_dir, "composition.local.json")
        HISTORY = os.path.join(args.state_dir, "history.local.jsonl")
        VFS = os.path.join(args.state_dir, "vfs.local.json")
    POWER_DIR = args.power_dir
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
