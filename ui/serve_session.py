"""Sessions on Hélix's own kernel (docs/ampliacion.md, L1 and U2), for ui/serve.py.

On Hélix, helix-session (kernel/helix-session) runs serve.py in one of two ways:

- **the greeter** (`--greeter --greeter-socket PATH`, as the system's account): it serves only
  greeter.html, greeter.js, greeter.css and icons.js, `GET /greeter/people` (the people of
  /etc/passwd, 1000 to 59999) and `POST /greeter/login`, which it passes to helix-session on its
  socket (`login\\nNAME\\nPASSWORD\\n`; the answer `ok`, `wrong` or `error WHY`). Nothing of the
  desktop. It never looks at a password itself.
- **a person's session** (as that person): the desktop, plus `GET /session`,
  `POST /session/logout` (said to the session, HELIX_SESSION_FD), and Ajustes › Personas
  (`GET /people`, `POST /people/password`, by /dev/helix/passwd, and `POST /people/propose`, an
  `account` proposal in /dev/helix/proposals). Its lock is the account's: unlocking writes the
  session's own name and what was typed to /dev/helix/login, and the kernel says if it is right
  (the credentials it gives are those the process has: nothing changes).

Either way, with HELIX_SESSION_TOKEN (a new secret helix-session gives each server), nobody but
the kiosk it was given to may talk to it: the first page carries `?token=`, which becomes a cookie
(HttpOnly, SameSite=Strict); without it, 403. Without that variable (the prototype in a browser,
Hélix Live, ui/test), none of this is asked, and with no /dev/helix/login the lock is H1's.

This module runs no program, as serve.py runs none (hito H).
"""

import errno
import hmac
import json
import os
import socket
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.realpath(__file__))
# Where Hélix's devices and accounts are (other places only for ui/test).
DEV = os.environ.get("HELIX_DEV_DIR", "/dev/helix")
PASSWD = os.environ.get("HELIX_PASSWD_FILE", "/etc/passwd")
TOKEN = os.environ.get("HELIX_SESSION_TOKEN") or None
COOKIE = "helix_session"
GREETER_FILES = {"greeter.html": "text/html", "greeter.js": "text/javascript", "greeter.css": "text/css",
                 "icons.js": "text/javascript"}
FIRST_PERSON, LAST_PERSON = 1000, 59999
# The desktop's accent colors (apps.js), for the people's initials.
COLORS = ["#3df5c4", "#5f9fff", "#d17fff", "#f5d76e", "#ff8fa3", "#5fe7ff"]

GREETER = False
GREETER_SOCKET = None
SESSION_FD = None
SESSION_SOCKET = None
SESSION_LOCK = threading.Lock()
SAID_PEOPLE = None


def say(text):
    print(text, flush=True)


def on_helix():
    """Whether this is Hélix's own kernel: it has /dev/helix/login."""
    return os.path.exists(os.path.join(DEV, "login"))


def add_args(ap):
    ap.add_argument("--greeter", action="store_true", help="the greeter only (L1), for helix-session")
    ap.add_argument("--greeter-socket", help="where helix-session hears the greeter (a path, or tcp:127.0.0.1:PORT for ui/test)")


def configure(args):
    global GREETER, GREETER_SOCKET, SESSION_FD, SESSION_SOCKET
    GREETER = bool(args.greeter)
    GREETER_SOCKET = args.greeter_socket
    fd = os.environ.get("HELIX_SESSION_FD")
    if fd and fd.isdigit():
        try:
            SESSION_SOCKET = socket.socket(fileno=int(fd))
            SESSION_FD = int(fd)
        except OSError as e:
            say(f"session: HELIX_SESSION_FD={fd}: {e}")
    if GREETER:
        say("greeter: serving the greeter only")


# --- Who is there --------------------------------------------------------------------------------

def accounts():
    """Every line of /etc/passwd: (name, uid, full name)."""
    out = []
    try:
        text = open(PASSWD, encoding="utf-8", errors="replace").read()
    except OSError:
        return out
    for line in text.splitlines():
        f = line.split(":")
        if len(f) < 7 or not f[2].isdigit():
            continue
        out.append((f[0], int(f[2]), f[4].split(",")[0].strip() or f[0]))
    return out


def people():
    """The people, by number: their account, full name, initial and color."""
    global SAID_PEOPLE
    out = []
    for name, uid, full in sorted((a for a in accounts() if FIRST_PERSON <= a[1] <= LAST_PERSON), key=lambda a: a[1]):
        out.append({"name": name, "uid": uid, "full": full, "initial": full[:1].upper(),
                    "color": COLORS[sum((i + 1) * b for i, b in enumerate(name.encode())) % len(COLORS)]})
    said = ", ".join(f"{p['name']} ({p['full']})" for p in out)
    if GREETER and said != SAID_PEOPLE:
        SAID_PEOPLE = said
        say(f"greeter: people {said}")
    return out


def me():
    name = os.environ.get("USER", "")
    for n, uid, full in accounts():
        if n == name:
            return {"name": n, "uid": uid, "full": full}
    return {"name": name, "uid": None, "full": name}


# --- The secret, and the greeter -----------------------------------------------------------------

def _cookie(h):
    for part in (h.headers.get("Cookie") or "").split(";"):
        k, _, v = part.strip().partition("=")
        if k == COOKIE:
            return v
    return ""


def _gate(h, method):
    """With a secret: the first page's ?token= becomes a cookie (and the page is asked again
    without it); anything without the cookie is refused. True if it answered."""
    if not TOKEN:
        return False
    path, _, query = h.path.partition("?")
    given = urllib.parse.parse_qs(query).get("token", [""])[0]
    if method == "GET" and given and hmac.compare_digest(given, TOKEN):
        rest = urllib.parse.urlencode([(k, v) for k, v in urllib.parse.parse_qsl(query) if k != "token"])
        h.send_response(303)
        h.send_header("Location", path + ("?" + rest if rest else ""))
        h.send_header("Set-Cookie", f"{COOKIE}={TOKEN}; Path=/; HttpOnly; SameSite=Strict")
        h.send_header("Content-Length", "0")
        h.end_headers()
        return True
    if hmac.compare_digest(_cookie(h), TOKEN):
        return False
    h.reply(403, json.dumps({"error": "this server is its session's only"}))
    return True


def _body(h, limit=4096):
    try:
        size = int(h.headers.get("Content-Length", 0))
        data = json.loads(h.rfile.read(size)) if 0 < size <= limit else {}
    except ValueError:
        data = {}
    return data if isinstance(data, dict) else {}


def _ask_session_manager(user, password):
    """`login` to helix-session, on its greeter socket: "ok", "wrong" or "error ...". """
    spec = GREETER_SOCKET or ""
    if spec.startswith("tcp:"):
        host, _, port = spec[4:].rpartition(":")
        s = socket.create_connection((host, int(port)), timeout=300)
    else:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(300)
        s.connect(spec)
    with s:
        s.sendall(f"login\n{user}\n{password}\n".encode("utf-8"))
        answer = b""
        while not answer.endswith(b"\n"):
            got = s.recv(256)
            if not got:
                break
            answer += got
    return answer.decode("utf-8", "replace").strip()


def _greeter(h, method):
    """The greeter's server: its own files and its two calls, and nothing else."""
    path = h.path.partition("?")[0]
    if method == "GET" and path in ("/", "/greeter.html") or method == "GET" and path.lstrip("/") in GREETER_FILES:
        name = "greeter.html" if path == "/" else path.lstrip("/")
        with open(os.path.join(HERE, name), "rb") as f:
            return h.reply(200, f.read(), GREETER_FILES[name])
    if method == "GET" and path == "/greeter/people":
        return h.reply(200, json.dumps({"people": people()}, ensure_ascii=False))
    if method == "POST" and path == "/greeter/login":
        data = _body(h)
        user, password = data.get("user"), data.get("password")
        if not isinstance(user, str) or not isinstance(password, str) or not user or "\n" in user + password:
            return h.reply(400, json.dumps({"ok": False, "error": "a name and a password"}))
        began = time.monotonic()
        try:
            answer = _ask_session_manager(user, password)
        except OSError as e:
            return h.reply(503, json.dumps({"ok": False, "error": f"the session manager: {e}"}))
        took = round(time.monotonic() - began, 1)
        say(f"greeter: login {user}: {answer.split(' ')[0]} in {took} s")
        if answer == "ok":
            return h.reply(200, json.dumps({"ok": True}))
        if answer == "wrong":
            return h.reply(403, json.dumps({"ok": False}))
        return h.reply(503, json.dumps({"ok": False, "error": answer}))
    if method == "POST" and path == "/greeter/first":
        return _first_person(h)
    return h.reply(404, "not found\n", "text/plain")


def _first_person(h):
    """N14.2 (docs/nucleo.md): the first boot, with nobody to choose. The kernel makes the first
    person by /dev/helix/first (this server is the system's account's, the only one that may
    write it, and only while there is no person), then it enters as them, as /greeter/login."""
    if people():
        return h.reply(409, json.dumps({"ok": False, "error": "there is somebody already"}))
    data = _body(h)
    name, full, password = data.get("name"), data.get("full"), data.get("password")
    if not all(isinstance(x, str) and x and "\n" not in x for x in (name, full, password)):
        return h.reply(400, json.dumps({"ok": False, "error": "a name, a full name and a password"}))
    err = _write_device("first", f"{name}\n{full}\n{password}\n")
    if err is not None:
        say(f"greeter: first person {name}: refused ({errno.errorcode.get(err, err)})")
        code = {errno.EEXIST: 409, errno.EINVAL: 400, errno.EACCES: 403}.get(err, 503)
        return h.reply(code, json.dumps({"ok": False, "error": os.strerror(err)}))
    say(f"greeter: first person {name}: made")
    try:
        answer = _ask_session_manager(name, password)
    except OSError as e:
        return h.reply(503, json.dumps({"ok": False, "error": f"the session manager: {e}"}))
    say(f"greeter: login {name}: {answer.split(' ')[0]}")
    if answer == "ok":
        return h.reply(200, json.dumps({"ok": True}))
    return h.reply(503, json.dumps({"ok": False, "error": answer}))


# --- A person's session ----------------------------------------------------------------------------

def session_request(what):
    """A line to the session (HELIX_SESSION_FD): `logout`, or `wayland`, whose answer brings a
    descriptor, a new connection to helix-display (for C1's programs). Gives (answer, fd)."""
    if SESSION_SOCKET is None:
        return None, None
    with SESSION_LOCK:
        try:
            SESSION_SOCKET.settimeout(15)
            SESSION_SOCKET.sendall(what.encode() + b"\n")
            if what not in ("wayland", "ctl", "sound"):
                return "sent", None
            msg, fds, _, _ = socket.recv_fds(SESSION_SOCKET, 16, 1)
            return msg.decode(errors="replace").strip(), (fds[0] if fds else None)
        except OSError as e:
            say(f"session: {what}: {e}")
            return None, None


def wayland_fd():
    """C1's way to a display connection for a program of the session: a descriptor, or None."""
    return session_request("wayland")[1]


def ctl_fd():
    """C1's way to helix-display's control socket in a session (the taskbar's list of windows):
    a connected descriptor, or None."""
    return session_request("ctl")[1]


def sound_fd():
    """A new connection to helix-sound in a session (L1's note on the sound): a connected
    descriptor, or None. One for each request: the server answers or plays, and closes it."""
    return session_request("sound")[1]


def broker(service, line):
    """A line to a system service whose socket is the system's account's (S2: `launch` for
    poweroff and reboot, `sound` for helix-sound's HVOL lines, `time` for helix-time), through the
    session and helix-session, which checks what may go: the service's answer, as text, or None
    off a session of Hélix. An answer starting with "error " is helix-session's."""
    if SESSION_SOCKET is None or "\n" in line:
        return None
    with SESSION_LOCK:
        try:
            SESSION_SOCKET.settimeout(15)
            SESSION_SOCKET.sendall(f"ask {service} {line}\n".encode())
            head = b""
            while not head.endswith(b"\n") and len(head) < 64:
                got = SESSION_SOCKET.recv(1)
                if not got:
                    return None
                head += got
            n = int(head.decode().split()[1])
            body = b""
            while len(body) < n:
                got = SESSION_SOCKET.recv(n - len(body))
                if not got:
                    break
                body += got
            return body.decode("utf-8", "replace")
        except (OSError, ValueError, IndexError) as e:
            say(f"session: ask {service}: {e}")
            return None


def person_zone():
    """S2: the zone the person chose (~/.config/helix/timezone), or None."""
    try:
        zone = open(os.path.join(os.environ.get("HOME", ""), ".config", "helix", "timezone"), encoding="utf-8").read().strip()
    except OSError:
        return None
    return zone if zone and ".." not in zone and all(c.isalnum() or c in "_+-/" for c in zone) else None


def _write_device(name, text):
    """Writes `text` to /dev/helix/NAME in one write: None, or the errno."""
    try:
        fd = os.open(os.path.join(DEV, name), os.O_WRONLY)
    except OSError as e:
        return e.errno
    try:
        os.write(fd, text.encode("utf-8"))
        return None
    except OSError as e:
        return e.errno
    finally:
        os.close(fd)


def _people_calls(h, method, path):
    if method == "GET" and path == "/people":
        return h.reply(200, json.dumps({"available": on_helix(), "me": me(), "people": people()}, ensure_ascii=False))
    if not on_helix():
        return h.reply(501, json.dumps({"error": "not Hélix's own kernel: nothing here keeps accounts"}))
    data = _body(h)
    if path == "/people/password":
        current, new = data.get("current"), data.get("new")
        if not isinstance(current, str) or not isinstance(new, str) or not current or "\n" in current + new:
            return h.reply(400, json.dumps({"result": "bad"}))
        err = _write_device("passwd", f"{current}\n{new}\n")
        result = {None: (200, "ok"), errno.EACCES: (403, "wrong"), errno.EINVAL: (400, "short"),
                  errno.EROFS: (409, "nowhere")}.get(err, (500, "down"))
        say(f"people: password changed: {result[1]}")
        return h.reply(result[0], json.dumps({"result": result[1]}))
    if path == "/people/propose":
        name, full, why = data.get("name"), data.get("full"), data.get("why")
        if not all(isinstance(x, str) for x in (name, full, why)) or not why.strip() or "\n" in name + full + why:
            return h.reply(400, json.dumps({"result": "bad"}))
        try:
            fd = os.open(os.path.join(DEV, "proposals"), os.O_RDWR)
        except OSError as e:
            return h.reply(500, json.dumps({"result": "down", "error": str(e)}))
        try:
            os.write(fd, f"account {name.strip()} {full.strip()}\n{why.strip()}\n".encode("utf-8"))
            kept = os.read(fd, 8192).decode("utf-8", "replace")
            say(f"people: proposed account {name.strip()}")
            return h.reply(200, json.dumps({"result": "ok", "proposal": kept}, ensure_ascii=False))
        except OSError as e:
            code = {errno.EINVAL: (400, "bad"), errno.EEXIST: (409, "taken")}.get(e.errno, (500, "down"))
            return h.reply(code[0], json.dumps({"result": code[1]}))
        finally:
            os.close(fd)
    return h.reply(404, "not found\n", "text/plain")


def handle(h, method):
    """serve.py asks first, for every request: True if this answered it."""
    if _gate(h, method):
        return True
    if GREETER:
        _greeter(h, method)
        return True
    path = h.path.partition("?")[0]
    if path == "/password" and method == "POST" and account_lock():
        # The desktop's own password is not used on Hélix: the account's is (Ajustes › Personas).
        h.reply(409, json.dumps({"result": "account"}))
        return True
    if path in ("/session", "/session/logout", "/people") or path.startswith("/people/"):
        if h.locked_out(method, path):
            return True
        if path == "/session" and method == "GET":
            h.reply(200, json.dumps(dict(me(), helix=on_helix(), can_logout=SESSION_FD is not None), ensure_ascii=False))
        elif path == "/session/logout" and method == "POST":
            if SESSION_FD is None:
                h.reply(501, json.dumps({"error": "no session to end here"}))
            else:
                say("session: logging out, as the person asked")
                h.reply(200, json.dumps({"ok": True}))
                session_request("logout")
        else:
            _people_calls(h, method, path)
        return True
    return False


# --- The lock --------------------------------------------------------------------------------------

def account_lock():
    """Whether the lock is the account's: on Hélix, in a person's session."""
    return on_helix() and bool(os.environ.get("USER")) and not GREETER


def make_lock(Lock):
    """The lock of a person's session on Hélix (a subclass of serve.py's H1 Lock): there is always
    a password, the account's; or None, to keep H1's."""
    if not account_lock():
        return None
    user = os.environ["USER"]

    class AccountLock(Lock):
        def __init__(self):
            super().__init__()
            self.locked = False  # the person has just entered with it
            self.used_once = False

        def _idle(self):
            # A while without use counts from the desktop's first use, not from the server's
            # start: under QEMU the page takes minutes to load.
            if self.used_once:
                super()._idle()

        def used(self):
            self.used_once = True
            super().used()

        def secret(self):
            return {"account": True}

        def state(self):
            # The lock screen's clock goes by the person's zone (S2), not the kiosk's.
            return dict(super().state(), account=True, timezone=person_zone())

        def _check(self, password):
            if not isinstance(password, str) or not password or "\n" in password:
                return False, 0.0
            # Its own name, never another: the kernel gives back the credentials it has.
            err = _write_device("login", f"{user}\n{password}\n")
            return err is None, 0.0

        def unlock(self, password):
            right, wait = super().unlock(password)
            say("session: unlocked" if right else "session: unlock refused")
            return right, wait

        def lock(self):
            with self.mutex:
                self.locked = True
            say("session: locked")
            return True

        def set_password(self, current, new):
            return "account", 0.0

    return AccountLock()
