"""T1 (docs/ampliacion.md): the person's shell on a pseudoterminal (Y1), for the desktop's
Terminal. serve.py hands /pty here when it runs with --terminal; without it, serve.py runs no
program at all, as before, and the Terminal keeps its own commands (terminal.js).

The shell is the person's, from /etc/passwd, as a login shell (argv[0] with "-", as `login`
starts it), in the home, with a clean environment, as `login` gives one. os.forkpty() makes the
pair (/dev/ptmx) and leaves the child leading its own session with the slave as its terminal of
control (setsid, TIOCSCTTY). The child only puts SIGPIPE back (Python ignores it, and that would
be inherited), sets the size, goes home and execs: everything else is ready before the fork,
because serve.py has threads. No descriptor of serve.py reaches the shell: all are O_CLOEXEC.

A thread per session reads the master and keeps the last KEEP bytes by their position. The
page asks from where it got to (one long poll for all its tabs: a browser opens at most six
connections to an origin), so nothing is lost if a request fails, and a page loaded again finds
the sessions that are still there. When the shell ends, what is left is read, the master is
closed (the kernel hangs up the slave) and the shell is reaped. DELETE sends SIGHUP and SIGCONT
to the shell's group, and SIGKILL 3 s later if it is still there.
"""

import base64
import errno
import json
import os
import secrets
import signal
import struct
import threading
import time

import serve_guard

try:  # not on Windows, where the prototype runs without a terminal
    import fcntl
    import pwd
    import select
    import termios
except ImportError:
    fcntl = pwd = select = termios = None

ENABLED = False
SHELL = USER = HOME = None
MAX_SESSIONS = 8
KEEP = 512 * 1024          # what each session keeps of its output
MAX_CHUNK = 256 * 1024     # what one poll gives of a session
MAX_INPUT = 64 * 1024
WAIT_S = 20
PASSED_ON = ("LANG", "LC_ALL", "TZ", "XDG_RUNTIME_DIR", "WAYLAND_DISPLAY")

SESSIONS = {}
LOCK = threading.Lock()
CHANGED = threading.Condition(LOCK)


class Refused(Exception):
    def __init__(self, code, error):
        super().__init__(error)
        self.code, self.error = code, error


def add_arguments(ap):
    ap.add_argument("--terminal", action="store_true", help="T1: the Terminal runs the person's shell on a pseudoterminal")


def configure(enabled, home):
    """The person's shell (from /etc/passwd; /bin/sh if it has none, or it cannot be run) and home."""
    global ENABLED, SHELL, USER, HOME
    if not enabled:
        return
    if pwd is None:
        raise SystemExit("serve.py: --terminal needs pseudoterminals (Linux or Hélix)")
    me = pwd.getpwuid(os.getuid())
    SHELL = me.pw_shell if me.pw_shell and os.access(me.pw_shell, os.X_OK) else "/bin/sh"
    USER = me.pw_name
    HOME = os.path.realpath(home) if home else me.pw_dir
    ENABLED = True


class Session:
    def __init__(self, sid, pid, master):
        self.id, self.pid, self.master = sid, pid, master
        self.buffer = bytearray()
        self.base = 0              # the position of buffer[0] in all that was written
        self.exit = None           # how the shell ended: {"code": n} or {"signal": n}
        self.ended = False         # the master is closed: nothing more will come
        self.told = False          # a poll gave its end
        self.ended_at = None
        self.closing = False
        self.write_lock = threading.Lock()

    @property
    def end(self):
        return self.base + len(self.buffer)


def environment():
    env = {"HOME": HOME, "USER": USER, "LOGNAME": USER, "SHELL": SHELL,
           "PATH": os.environ.get("PATH") or "/usr/local/bin:/usr/bin:/bin",
           "TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": "C.UTF-8"}
    for name in PASSED_ON:
        if os.environ.get(name):
            env[name] = os.environ[name]
    return env


def size_of(cols, rows):
    cols, rows = int(cols), int(rows)
    if not (1 <= cols <= 1000 and 1 <= rows <= 500):
        raise Refused(400, "bad size")
    return struct.pack("HHHH", rows, cols, 0, 0)


def spawn(cols, rows):
    winsize = size_of(cols, rows)
    with LOCK:
        for sid in [k for k, s in SESSIONS.items() if s.ended and (s.told or time.monotonic() - s.ended_at > 300)]:
            del SESSIONS[sid]  # ended, and its page knows (or nobody asked for five minutes)
        if len(SESSIONS) >= MAX_SESSIONS:
            raise Refused(429, "too many sessions")
    # Everything the child needs, before the fork.
    argv = ["-" + os.path.basename(SHELL)]
    env = environment()
    shell, home = SHELL, HOME
    pid, master = os.forkpty()
    if pid == 0:  # the child: nothing but this, then the shell
        try:
            signal.signal(signal.SIGPIPE, signal.SIG_DFL)
        except Exception:
            pass
        try:
            fcntl.ioctl(0, termios.TIOCSWINSZ, winsize)
        except Exception:
            pass
        try:
            os.chdir(home)
        except Exception:
            pass
        try:
            os.execve(shell, argv, env)
        finally:
            os._exit(127)
    s = Session(secrets.token_hex(8), pid, master)
    with LOCK:
        SESSIONS[s.id] = s
    threading.Thread(target=read_master, args=(s,), name=f"pty {s.id}", daemon=True).start()
    return {"id": s.id, "shell": SHELL}


def reap(s, block=False):
    """How the shell ended, once it has (block: wait for it)."""
    if s.exit is not None:
        return True
    try:
        pid, status = os.waitpid(s.pid, 0 if block else os.WNOHANG)
    except ChildProcessError:
        s.exit = {"code": None}
        return True
    if pid == 0:
        return False
    s.exit = {"code": os.WEXITSTATUS(status)} if os.WIFEXITED(status) else \
        {"signal": os.WTERMSIG(status)} if os.WIFSIGNALED(status) else {"code": None}
    return True


def keep(s, data):
    with LOCK:
        s.buffer += data
        if len(s.buffer) > KEEP:
            drop = len(s.buffer) - KEEP
            del s.buffer[:drop]
            s.base += drop
        CHANGED.notify_all()


def read_master(s):
    """The session's thread: what the shell writes, into the buffer, until the shell ends (and
    what it left is read) or the session is closed."""
    poller = select.poll()
    poller.register(s.master, select.POLLIN)
    while not s.closing:
        try:
            ready = poller.poll(500)
        except InterruptedError:
            continue
        if not ready:
            if reap(s):
                break  # the shell ended, and nothing is left to read
            continue
        try:
            data = os.read(s.master, 65536)
        except OSError as e:
            if e.errno == errno.EINTR:
                continue
            data = b""  # EIO: no slave is open any more
        if not data:
            break
        keep(s, data)
    try:
        os.close(s.master)  # the kernel hangs up the slave: SIGHUP to what is left of the session
    except OSError:
        pass
    for _ in range(30):
        if reap(s):
            break
        time.sleep(0.1)
    else:
        try:
            os.killpg(s.pid, signal.SIGKILL)
        except OSError:
            pass
        reap(s, block=True)
    with LOCK:
        s.ended, s.ended_at = True, time.monotonic()
        CHANGED.notify_all()


def close(sid):
    s = session(sid)
    s.closing = True
    if s.exit is None:  # once reaped, its number may be another process's
        for sig in (signal.SIGHUP, signal.SIGCONT):
            try:
                os.killpg(s.pid, sig)
            except OSError:
                pass
    with LOCK:
        SESSIONS.pop(sid, None)
        CHANGED.notify_all()
    return {"ok": True}


def session(sid):
    with LOCK:
        s = SESSIONS.get(sid)
    if s is None:
        raise Refused(404, "no such session")
    return s


def give(s, offset):
    """What a poll gives of `s` from the byte `offset` on."""
    start = max(offset, s.base)
    chunk = bytes(s.buffer[start - s.base:start - s.base + MAX_CHUNK]) if start < s.end else b""
    if s.ended and start + len(chunk) >= s.end:
        s.told = True
    return {"data": base64.b64encode(chunk).decode("ascii"), "next": start + len(chunk),
            "lost": max(0, s.base - offset), "ended": s.ended and start + len(chunk) >= s.end, "exit": s.exit}


def poll(wanted):
    """Waits (at most WAIT_S) until a session of `wanted` ({id: from}) has something past its
    byte, or has ended, and gives what each has."""
    if not isinstance(wanted, dict) or len(wanted) > 4 * MAX_SESSIONS:
        raise Refused(400, "bad request")
    asked = {str(k): int(v) for k, v in wanted.items()}
    deadline = time.monotonic() + WAIT_S
    with LOCK:
        while True:
            ready = any(sid not in SESSIONS or SESSIONS[sid].end > offset or SESSIONS[sid].ended
                        for sid, offset in asked.items())
            left = deadline - time.monotonic()
            if ready or left <= 0 or not asked:
                return {"sessions": {sid: give(SESSIONS[sid], offset) if sid in SESSIONS else {"gone": True}
                                     for sid, offset in asked.items()}}
            CHANGED.wait(left)


def send_input(sid, data):
    if not isinstance(data, str):
        raise Refused(400, "bad request")
    raw = data.encode("utf-8", "replace")
    if len(raw) > MAX_INPUT:
        raise Refused(413, "too big")
    s = session(sid)
    if s.ended or s.closing:
        raise Refused(410, "ended")
    with s.write_lock:
        view = memoryview(raw)
        while view:
            view = view[os.write(s.master, view):]
    return {"ok": True}


def resize(sid, cols, rows):
    s = session(sid)
    if not s.ended:
        fcntl.ioctl(s.master, termios.TIOCSWINSZ, size_of(cols, rows))  # and SIGWINCH, from the kernel
    return {"ok": True}


def listing():
    with LOCK:
        return {"available": True, "shell": SHELL, "user": USER, "max": MAX_SESSIONS,
                "sessions": [{"id": s.id, "ended": s.ended, "end": s.end} for s in SESSIONS.values()]}


# --- HTTP ---------------------------------------------------------------------------------------------
def owns(path):
    return path == "/pty" or path.startswith("/pty/")


def handle(h, method, path, query):
    send = serve_guard.send
    if not ENABLED:
        return send(h, 404, {"error": "no terminal here"})
    why = serve_guard.refused(h, method)
    if why:
        return send(h, 403, {"error": why})
    parts = path.split("/")[2:]  # "/pty/ID/input" -> ["ID", "input"]
    try:
        d = {}
        if method == "POST":
            size = int(h.headers.get("Content-Length") or 0)
            if size > 4 * MAX_INPUT:
                raise Refused(413, "too big")
            d = json.loads(h.rfile.read(size) or b"{}")
            if not isinstance(d, dict):
                raise Refused(400, "bad request")
        if method == "GET" and not parts:
            return send(h, 200, listing())
        if method == "POST" and not parts:
            return send(h, 201, spawn(d.get("cols", 80), d.get("rows", 24)))
        if method == "POST" and parts == ["poll"]:
            return send(h, 200, poll(d.get("sessions")))
        if method == "POST" and len(parts) == 2 and parts[1] == "input":
            return send(h, 200, send_input(parts[0], d.get("data")))
        if method == "POST" and len(parts) == 2 and parts[1] == "resize":
            return send(h, 200, resize(parts[0], d.get("cols"), d.get("rows")))
        if method == "DELETE" and len(parts) == 1:
            return send(h, 200, close(parts[0]))
        return send(h, 404, {"error": "no such call"})
    except Refused as r:
        return send(h, r.code, {"error": r.error})
    except OSError as e:
        return send(h, 500, {"error": errno.errorcode.get(e.errno, "EIO")})
    except (ValueError, TypeError, AttributeError):
        return send(h, 400, {"error": "bad request"})
