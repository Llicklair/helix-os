#!/usr/bin/env python3
"""A live view of a lab run in the browser. Lab gear, not part of Hélix (R9 covers Hélix,
not its test bench): it serves one page and what a running `helix watch` writes into the
run folder, read-only, on 127.0.0.1 only.

  python lab/panel/serve.py lab/out/<run> [port]      then open http://127.0.0.1:8099

The audit chain is checked with helix itself (`helix audit verify`, from target/release)
every few seconds.
"""

import http.server
import json
import os
import subprocess
import sys
import time

RUN = sys.argv[1]
PORT = int(sys.argv[2]) if len(sys.argv) > 2 else 8099
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
HELIX = next(
    (p for p in (os.path.join(ROOT, "target", "release", n) for n in ("helix.exe", "helix")) if os.path.exists(p)),
    None,
)
_chain = {"at": 0.0, "ok": None, "text": "not checked yet"}


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def audit():
    """Audit entries, read leniently: the watcher may be writing the last line."""
    out = []
    for line in read(os.path.join(RUN, "audit.jsonl")).splitlines():
        try:
            e = json.loads(line)
        except ValueError:
            continue
        item = {"time_ms": e["time_ms"], "kind": e["kind"], "to": None, "text": e["detail"]}
        if e["kind"] == "escalation":
            try:
                d = json.loads(e["detail"])
                item.update(to=d.get("to"), text=d.get("explanation", ""))
            except ValueError:
                pass
        out.append(item)
    return out


def chain():
    if HELIX and time.time() - _chain["at"] > 5:
        try:
            r = subprocess.run([HELIX, "audit", "verify", os.path.join(RUN, "audit.jsonl")],
                               capture_output=True, text=True, timeout=30)
            text = (r.stdout or r.stderr).strip()
            _chain.update(at=time.time(), ok=r.returncode == 0 and text.startswith("sound chain"), text=text)
        except (OSError, subprocess.TimeoutExpired) as e:
            _chain.update(at=time.time(), ok=None, text=str(e))
    return {"ok": _chain["ok"], "text": _chain["text"]}


def phase():
    lines = [line for line in read(os.path.join(RUN, "lab.log")).splitlines() if line.startswith("[lab ")]
    return lines[-1] if lines else ""


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, code, body, kind):
        data = body.encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/":
            return self.reply(200, read(os.path.join(HERE, "index.html")), "text/html; charset=utf-8")
        if self.path == "/state":
            try:
                status = json.loads(read(os.path.join(RUN, "control", "status.json")))
            except ValueError:
                status = None
            entries = audit()
            body = {
                "now_ms": int(time.time() * 1000),
                "run": os.path.basename(os.path.normpath(RUN)),
                "status": status,
                "entries": len(entries),
                "audit": entries[-80:],
                "chain": chain(),
                "phase": phase(),
                "gate": read(os.path.join(RUN, "gate.md")),
            }
            return self.reply(200, json.dumps(body), "application/json")
        return self.reply(404, "not found\n", "text/plain")


if __name__ == "__main__":
    print(f"helix panel for {RUN}: http://127.0.0.1:{PORT}  (Ctrl+C to stop)")
    http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
