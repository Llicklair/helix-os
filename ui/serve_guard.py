"""The session's key (docs/ampliacion.md, F1 and T1): with --home or --terminal, /files and /pty
answer only to the page of the session.

serve.py listens on 127.0.0.1, and any program of the machine reaches it there: the services
are `helix` (U1), and another person could read the session's files or open a terminal as it.
So serve.py makes a key when it starts (32 random bytes) and writes it to --key-file, 0600, never
to its output. The page comes in once through /?key=KEY: it gets the key as a cookie (HttpOnly,
SameSite=Strict) and goes on to /, without the key in its address.

Besides, against other pages of a browser on this machine: the Host has to be 127.0.0.1 or
localhost (DNS rebinding), the Origin, if there is one, the page's own, and what is sent,
application/json, which a page from elsewhere cannot send without asking first (and serve.py
does not answer that question: no OPTIONS).
"""

import hmac
import json
import os
import secrets
import urllib.parse

LOOPBACK = ("127.0.0.1", "localhost", "[::1]")
KEY = None      # None: no key asked (the prototype, without --home or --terminal)
COOKIE = None   # the cookie's name, with the port: a cookie is the host's, whatever the port


def add_arguments(ap):
    ap.add_argument("--key-file", help="F1/T1: where to write the session's key (0600); key.local.json in the state folder by default")


def write_private(path, text):
    """`text` into `path`, readable by this user only, in one go (a new file, renamed over)."""
    new = path + ".new"
    try:
        os.unlink(new)
    except FileNotFoundError:
        pass
    fd = os.open(new, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0), 0o600)
    try:
        if hasattr(os, "fchmod"):
            os.fchmod(fd, 0o600)  # whatever the umask
        os.write(fd, text.encode("utf-8"))
        os.fsync(fd)
    finally:
        os.close(fd)
    os.replace(new, path)


def configure(key_file, port):
    """A new key for this run of serve.py, written to `key_file` with the address that gives it
    to the page (`url`, what the session opens the kiosk with)."""
    global KEY, COOKIE
    KEY = secrets.token_urlsafe(32)
    COOKIE = f"helix-key-{port}"
    url = f"http://127.0.0.1:{port}/?key={KEY}"
    write_private(key_file, json.dumps({"key": KEY, "port": port, "url": url}) + "\n")


def send(h, code, body, kind="application/json; charset=utf-8", headers=()):
    """A whole answer: JSON (a dict or a list), text or bytes."""
    if isinstance(body, (dict, list)):
        body = json.dumps(body)
    data = body if isinstance(body, bytes) else body.encode("utf-8")
    try:
        h.send_response(code)
        h.send_header("Content-Type", kind)
        h.send_header("Content-Length", str(len(data)))
        h.send_header("Cache-Control", "no-store")
        for name, value in headers:
            h.send_header(name, value)
        h.end_headers()
        h.wfile.write(data)
    except (BrokenPipeError, ConnectionResetError):
        pass  # the page called it off (a long poll, when its tabs change)


def cookie(h):
    for part in (h.headers.get("Cookie") or "").split(";"):
        name, _, value = part.strip().partition("=")
        if name == COOKIE:
            return value
    return ""


def refused(h, method):
    """Why this request may not reach /files or /pty (a word), or None."""
    host = h.headers.get("Host") or ""
    name = host[:host.index("]") + 1] if host.startswith("[") and "]" in host else host.rsplit(":", 1)[0]
    if name.lower() not in LOOPBACK:
        return "host"
    origin = h.headers.get("Origin")
    if origin is not None and origin != "http://" + host:
        return "origin"
    site = h.headers.get("Sec-Fetch-Site")
    if site is not None and site not in ("same-origin", "none"):
        return "origin"
    if method in ("POST", "PUT"):
        kind = (h.headers.get("Content-Type") or "").split(";")[0].strip().lower()
        if kind != "application/json":
            return "content type"
    if KEY is not None and not hmac.compare_digest(cookie(h).encode("utf-8", "replace"), KEY.encode("utf-8")):
        return "key"
    return None


def enter(h, method, path, query):
    """GET /?key=KEY: the right key becomes the page's cookie, and the page goes on to / with the
    rest of its address. Anything else is not this (False), and serve.py serves it."""
    if KEY is None or method != "GET" or path != "/" or "key=" not in query:
        return False
    pairs = urllib.parse.parse_qsl(query, keep_blank_values=True)
    given = next((v for k, v in pairs if k == "key"), "")
    if not hmac.compare_digest(given.encode("utf-8", "replace"), KEY.encode("utf-8")):
        return False  # the page loads, and /files and /pty say 403 to it
    rest = urllib.parse.urlencode([(k, v) for k, v in pairs if k != "key"])
    send(h, 303, "", "text/plain; charset=utf-8", [
        ("Location", "/" + ("?" + rest if rest else "")),
        ("Set-Cookie", f"{COOKIE}={KEY}; Path=/; HttpOnly; SameSite=Strict"),
    ])
    return True
