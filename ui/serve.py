#!/usr/bin/env python3
"""Hélix shell prototype, served to a browser on 127.0.0.1 only.

  python ui/serve.py [--run lab/out/<run>] [--port 8090]     then open http://127.0.0.1:8090

It serves the shell's own files, the desktop composition and its history, and (with
--run) what a `helix watch` of that lab run writes, read-only. The default composition is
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
import time

HERE = os.path.dirname(os.path.realpath(__file__))
DEFAULT = os.path.join(HERE, "composition.json")
LOCAL = os.path.join(HERE, "composition.local.json")
HISTORY = os.path.join(HERE, "history.local.jsonl")
STATIC = {".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".json": "application/json",
          ".svg": "image/svg+xml"}
MAX_BODY = 256 * 1024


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


def live_state(run):
    """What `helix watch` wrote for this run: its status and its audit log (tail)."""
    if not run:
        return {"connected": False}
    try:
        status = json.loads(read(os.path.join(run, "control", "status.json")))
    except ValueError:
        status = None
    entries = []
    for line in read(os.path.join(run, "audit.jsonl")).splitlines():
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
    return {"connected": True, "run": os.path.basename(os.path.normpath(run)), "now_ms": int(time.time() * 1000),
            "status": status, "audit": entries[-120:], "entries": len(entries)}


class Handler(http.server.BaseHTTPRequestHandler):
    run = None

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
            return self.reply(200, json.dumps(live_state(self.run)))
        name = "index.html" if path == "/" else path.lstrip("/")
        full = os.path.realpath(os.path.join(HERE, name))
        ext = os.path.splitext(full)[1]
        # Only the shell's own files: nothing outside ui/, and no local state files.
        if not full.startswith(HERE + os.sep) or ext not in STATIC or ".local." in full or not os.path.isfile(full):
            return self.reply(404, "not found\n", "text/plain")
        with open(full, "rb") as f:
            return self.reply(200, f.read(), STATIC[ext])

    def do_PUT(self):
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
    ap.add_argument("--port", type=int, default=8090)
    args = ap.parse_args()
    Handler.run = args.run
    print(f"Hélix shell: http://127.0.0.1:{args.port}" + (f"  (live: {args.run})" if args.run else ""))
    http.server.ThreadingHTTPServer(("127.0.0.1", args.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
