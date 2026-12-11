"""F1.2, F1.3 and T1.3 (docs/ampliacion.md), on Hélix: run inside the system, in the session of a
person (L1), as that person, with the session's serve.py running with --home, --terminal and
--key-file. It talks to serve.py as the desktop's page does (with the session's key): it writes a
note as Notas does, and runs orders in a terminal of T1. Each check prints a line that starts with
its name and says PASS or FAIL; the boot that runs it compares them (and F1.2's token between two
boots). Only Python's standard library.

    session_check.py --key-file F write              F1.2, first boot: a note, and `cat` of it in a terminal
    session_check.py --key-file F read               F1.2, next boot: the note is still there, for `cat` too
    session_check.py --key-file F outside OTHER      F1.3: serve.py refuses what is outside the home, and the
                                                     kernel the file OTHER of another person's home
    session_check.py --key-file F id USER UID        T1.3: `id` in a terminal says the session's person
    session_check.py --key-file F state              N14.6 (docs/nucleo.md): what /state gives the page, as JSON

The key file is serve_guard.py's, or, in a session of helix-session, the one serve.py writes with
the session's secret and its cookie's name ("cookie"). --timeout: how long each order in a
terminal may take (30 s; under emulation, more).
"""

import argparse
import base64
import json
import os
import re
import secrets
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

NOTE = "Documentos/f1.txt"
ANSI = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07|\x1b[()][0-9A-Za-z]|\x1b[=>78DEHMc]")


class Session:
    def __init__(self, key_file, timeout=30):
        with open(key_file, encoding="utf-8") as f:
            k = json.load(f)
        self.port, self.key = k["port"], k["key"]
        self.cookie = k.get("cookie") or f"helix-key-{self.port}"
        self.timeout = timeout

    def ask(self, method, path, body=None):
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", method=method,
                                     data=None if body is None else json.dumps(body).encode("utf-8"),
                                     headers={"Content-Type": "application/json", "Cookie": f"{self.cookie}={self.key}"})
        try:
            with urllib.request.urlopen(req, timeout=max(40, self.timeout)) as r:
                return r.status, json.loads(r.read() or b"{}")
        except urllib.error.HTTPError as e:
            try:
                return e.code, json.loads(e.read() or b"{}")
            except ValueError:
                return e.code, {}

    def terminal(self, line, until):
        """Opens a terminal (T1), runs `line` in it, and gives what it wrote (without the terminal's
        sequences) once `until` is in what came after the line itself, or the timeout passes. The
        terminal is closed after."""
        status, made = self.ask("POST", "/pty", {"cols": 100, "rows": 30})
        if status != 201:
            return f"(no terminal: {status} {made})"
        sid, offset, out, sent = made["id"], 0, b"", False
        end = time.time() + self.timeout
        try:
            while time.time() < end:
                status, got = self.ask("POST", "/pty/poll", {"sessions": {sid: offset}})
                if status != 200:
                    time.sleep(1)
                    continue
                g = got["sessions"][sid]
                out += base64.b64decode(g.get("data", ""))
                offset = g.get("next", offset)
                text = ANSI.sub("", out.decode("utf-8", "replace"))
                if not sent and text.rstrip().endswith("$"):
                    self.ask("POST", f"/pty/{sid}/input", {"data": line + "\r"})
                    sent = True
                    out = b""
                elif sent and "\n" in text and until in text.split("\n", 1)[1]:
                    time.sleep(0.5)
                    return text
                if g.get("ended") or g.get("gone"):
                    break
            return ANSI.sub("", out.decode("utf-8", "replace"))
        finally:
            self.ask("DELETE", f"/pty/{sid}")


def say(name, ok, detail):
    print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)
    return ok


def write(s):
    s.ask("GET", "/files/info")  # as the page does first: the usual folders
    token = secrets.token_hex(6)
    text = f"F1.2 nota {token}\n"
    status, r = s.ask("POST", "/files/write", {"path": NOTE, "text": text, "mode": "replace"})
    print(f"F1.2 token {token}", flush=True)
    seen = s.terminal(f"cat ~/{NOTE}", f"nota {token}")
    return say("F1.2 written and read by cat", status == 200 and f"F1.2 nota {token}" in seen,
               f"/files/write said {status} {r}; cat wrote {seen.strip()[-200:]!r}")


def read(s):
    status, r = s.ask("GET", "/files/read?path=" + urllib.parse.quote(NOTE))
    seen = s.terminal(f"cat ~/{NOTE}", "F1.2 nota ")
    m = re.search(r"F1\.2 nota ([0-9a-f]{12})", seen)
    print(f"F1.2 token {m.group(1) if m else 'none'}", flush=True)
    return say("F1.2 still there in this boot", status == 200 and m is not None and r.get("text") == f"F1.2 nota {m.group(1)}\n",
               f"/files/read said {status}; cat wrote {seen.strip()[-200:]!r}")


def outside(s, other):
    _, info = s.ask("GET", "/files/info")
    home = info.get("home", os.environ.get("HOME", ""))
    link = os.path.join(home, "f13-enlace")
    try:
        os.unlink(link)
    except OSError:
        pass
    os.symlink(other, link)
    try:
        codes = {
            "../": s.ask("GET", "/files/read?path=" + urllib.parse.quote("../x"))[0],
            "/etc/shadow": s.ask("GET", "/files/read?path=" + urllib.parse.quote("/etc/shadow"))[0],
            "a link out": s.ask("GET", "/files/read?path=f13-enlace"),
            "write ../": s.ask("POST", "/files/write", {"path": "../fuera.txt", "text": "x", "mode": "new"})[0],
        }
    finally:
        os.unlink(link)
    serve_ok = codes["../"] == 400 and codes["/etc/shadow"] == 400 and codes["a link out"] == (403, {"error": "outside"}) and codes["write ../"] == 400
    seen = s.terminal(f"cat {other}; echo rc=$?", "rc=")
    kernel_ok = "Permission denied" in seen and "rc=1" in seen
    say("F1.3 outside the home, refused by serve.py", serve_ok, f"{codes}")
    return say("F1.3 another person's home, refused by the kernel", kernel_ok, f"cat {other} wrote {seen.strip()[-200:]!r}")


def ident(s, user, uid):
    seen = s.terminal("id", "uid=")
    return say("T1.3 the session's person", f"uid={uid}({user})" in seen, f"id wrote {seen.strip()[-200:]!r}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--key-file", required=True)
    ap.add_argument("--timeout", type=float, default=30, help="seconds for each order in a terminal")
    ap.add_argument("step", choices=("write", "read", "outside", "id", "state", "system"))
    ap.add_argument("args", nargs="*")
    a = ap.parse_args()
    s = Session(a.key_file, a.timeout)
    if a.step == "state":
        # N14.6: what the desktop's page is told of the immune system, for the host to compare with
        # what the kernel said on its serial port.
        status, got = s.ask("GET", "/state")
        json.dump({"status": status, "state": got}, sys.stdout, ensure_ascii=False)
        return 0 if status == 200 else 1
    if a.step == "system":
        # N19: what «Acerca de este equipo» is told (/system): the release, its slot, and how the last
        # update went, for the host to compare with what the kernel said.
        status, got = s.ask("GET", "/system")
        json.dump({"status": status, "system": got}, sys.stdout, ensure_ascii=False)
        return 0 if status == 200 else 1
    ok = {"write": lambda: write(s), "read": lambda: read(s), "outside": lambda: outside(s, *a.args),
          "id": lambda: ident(s, *a.args)}[a.step]()
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
