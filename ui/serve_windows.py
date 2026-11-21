"""C1 (docs/ampliacion.md): the windows of programs, and the programs of this machine, for
ui/serve.py, which only routes here (and through its lock, like every other endpoint).

  GET  /windows[?wait=VERSION]   the windows helix-display has, from its control connection
                                 ($XDG_RUNTIME_DIR/helix-display.ctl); with wait, up to 20 s
                                 until the list is not that version any more
  POST /windows/ID/focus|minimize|maximize|close
  POST /windows/area  {x, y, w, h}       the work area: the screen without the desktop's bars
  POST /windows/top   {rects: [[x, y, w, h], ...]}   the desktop's regions over the windows
  GET  /apps                     the programs with a .desktop file (the sealed disk's and the
                                 person's own)
  GET  /apps/ID/icon             its icon, if it is a PNG or an SVG
  POST /launch {id}              starts that program's Exec, as this server's user (the
                                 person), detached, on this session's display; a program of
                                 X11 (X1) with an X server of its own (`helix-display x11`)

Launching is the only thing here that runs a program, and only this: the command comes from the
.desktop file, split as freedesktop.org's Desktop Entry Specification says, without a shell and
without its field codes; from the page only the id comes. A program the kernel does not let run
(not of the sealed disk and not approved, A1) is proposed to the person
(/dev/helix/proposals), who approves it on their console (Ctrl+Alt+H).

W2: a program whose .desktop says X-Helix-Frame=program (Wine's: it draws its own frame, and opens
a connection to the display for each of its processes) gets a display socket of its own, made
here in $XDG_RUNTIME_DIR and handed to helix-display (`listen program ID`, its descriptor beside
the line) on a control connection kept until the program ends; it runs with WAYLAND_DISPLAY set
to it, not with WAYLAND_SOCKET. helix-display does not frame its windows, and gives them the
application's id while they say none.
"""

import itertools
import json
import os
import select
import shutil
import socket
import struct
import subprocess
import threading
import time
import urllib.parse

APP_DIRS = ["/usr/share/applications", os.path.join(os.path.expanduser("~"), ".local", "share", "applications")]
ICON_DIRS = ["/usr/share/icons/hicolor"]
ICON_SIZES = ["48x48", "64x64", "32x32", "128x128", "256x256", "scalable", "24x24", "16x16"]
PIXMAPS = "/usr/share/pixmaps"
PROPOSALS = "/dev/helix/proposals"
WAIT_S = 20
LANG = "es"
ACTIONS = ("focus", "minimize", "maximize", "close")
DROPPED_CODES = ("%f", "%F", "%u", "%U", "%d", "%D", "%n", "%N", "%v", "%m")


def add_arguments(ap):
    ap.add_argument("--apps-dir", action="append",
                    help="where .desktop files are (C1); again for more, the last ones winning (tests)")


def configure(args):
    global APP_DIRS
    if getattr(args, "apps_dir", None):
        APP_DIRS = list(args.apps_dir)


# L1 (docs/ampliacion.md): in a person's session, helix-display's sockets are the system
# account's, and helix-session hands the session connections to them. serve.py sets these.
CTL_FD = None      # () -> a connected descriptor to the control socket, or None
WAYLAND_FD = None  # () -> a connected descriptor to the display, or None


def runtime_dir():
    return os.environ.get("XDG_RUNTIME_DIR") or "/tmp"


def ctl_path():
    return os.path.join(runtime_dir(), "helix-display.ctl")


def connect(timeout):
    """A connection to helix-display's control socket, or None where there is none (the
    prototype in a browser, or a system without AF_UNIX)."""
    family = getattr(socket, "AF_UNIX", None)
    if family is not None and CTL_FD is not None:
        fd = CTL_FD()
        if fd is None:
            return None
        s = socket.socket(family, socket.SOCK_STREAM, fileno=fd)
        s.settimeout(timeout)
        return s
    if family is None or not os.path.exists(ctl_path()):
        return None
    s = socket.socket(family, socket.SOCK_STREAM)
    s.settimeout(timeout)
    try:
        s.connect(ctl_path())
    except OSError:
        s.close()
        return None
    return s


def display_here():
    """Whether helix-display answers here."""
    s = connect(1.0)
    if s is None:
        return False
    s.close()
    return True


def lines_of(s):
    """The lines that come on socket `s`, as they come."""
    rest = b""
    while True:
        try:
            chunk = s.recv(4096)
        except OSError:
            return
        if not chunk:
            return
        rest += chunk
        while b"\n" in rest:
            line, rest = rest.split(b"\n", 1)
            yield line.decode("utf-8", "replace")


def ask(order, timeout=3.0):
    """One order to helix-display, and its answer's lines; None without helix-display."""
    s = connect(timeout)
    if s is None:
        return None
    with s:
        try:
            s.sendall((order + "\n").encode())
        except OSError:
            return None
        out = []
        for line in lines_of(s):
            out.append(line)
            if line == "ok" or line.startswith("end") or line.startswith("error"):
                break
        return out


def word(w):
    return "" if w == "-" else urllib.parse.unquote(w)


def listed():
    """(version, windows) from `list`, or None."""
    answer = ask("list")
    if answer is None or not answer or not answer[-1].startswith("end"):
        return None
    windows = []
    for line in answer[:-1]:
        w = line.split(" ")
        if len(w) == 6 and w[0] == "window" and w[1].isdigit():
            windows.append({"id": int(w[1]), "state": w[2], "focused": w[3] == "focused",
                            "app_id": word(w[4]), "title": word(w[5])})
    try:
        version = int(answer[-1].split(" ")[1])
    except (IndexError, ValueError):
        version = 0
    return version, windows


def wait_for_change(version, seconds):
    """Until the list is no longer `version` (helix-display's `watch`), at most `seconds`."""
    s = connect(seconds)
    if s is None:
        return
    with s:
        try:
            s.sendall(b"watch\n")
        except OSError:
            return
        lines = lines_of(s)
        if next(lines, None) != "ok":
            return
        # It may have changed between the list and the watch.
        now = listed()
        if now is None or now[0] != version:
            return
        for line in lines:
            if line.startswith("changed") and line.split(" ")[-1] != str(version):
                return


def windows_state(query):
    params = urllib.parse.parse_qs(query)
    now = listed()
    if now is None:
        return {"available": False, "version": 0, "windows": []}
    wait = params.get("wait", [None])[0]
    if wait is not None and wait.lstrip("-").isdigit() and int(wait) == now[0]:
        wait_for_change(now[0], WAIT_S)
        now = listed() or now
    version, windows = now
    index = apps_index()
    for w in windows:
        app = match_app(index, w["app_id"])
        w["app"] = app["id"] if app else None
        w["name"] = app["name"] if app else (w["title"] or w["app_id"])
        w["icon"] = bool(app and icon_file(app.get("icon")))
    return {"available": True, "version": version, "windows": windows}


# --- .desktop files (freedesktop.org's Desktop Entry Specification) ---------------------------
def unescape(value):
    out, i = [], 0
    while i < len(value):
        c = value[i]
        if c == "\\" and i + 1 < len(value):
            out.append({"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\"}.get(value[i + 1], "\\" + value[i + 1]))
            i += 2
            continue
        out.append(c)
        i += 1
    return "".join(out)


def parse_entry(path):
    """The keys of a .desktop file's [Desktop Entry] group (Name[es] as such), or None."""
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            text = f.read(256 * 1024)
    except OSError:
        return None
    group, keys = None, {}
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            group = line[1:-1]
            continue
        if group != "Desktop Entry" or "=" not in line:
            continue
        key, value = line.split("=", 1)
        keys.setdefault(key.strip(), unescape(value.strip()))
    return keys or None


def truthy(v):
    return (v or "").strip().lower() == "true"


def apps_index():
    """Every application of the folders of APP_DIRS, by id (its file name without .desktop, the
    folders as «-»); the later folders win."""
    index = {}
    for user, base in enumerate(APP_DIRS):
        if not os.path.isdir(base):
            continue
        for top, _, names in sorted(os.walk(base)):
            for n in sorted(names):
                if not n.endswith(".desktop"):
                    continue
                full = os.path.join(top, n)
                app_id = os.path.relpath(full, base).replace(os.sep, "-")[:-len(".desktop")]
                k = parse_entry(full)
                if not k or k.get("Type") != "Application" or not k.get("Exec"):
                    continue
                index[app_id] = {
                    "id": app_id, "path": full, "user": user > 0,
                    "name": k.get(f"Name[{LANG}]") or k.get("Name") or app_id,
                    "exec": k["Exec"], "icon": k.get("Icon"), "wmclass": k.get("StartupWMClass"),
                    "tryexec": k.get("TryExec"), "hidden": truthy(k.get("Hidden")),
                    "nodisplay": truthy(k.get("NoDisplay")), "terminal": truthy(k.get("Terminal")),
                    "x11_key": k.get("X-Helix-X11"),
                    "own_frame": (k.get("X-Helix-Frame") or "").strip() == "program",
                }
    return index


def runnable(app):
    """Whether it can be started from here: not deleted (Hidden), not one for a terminal, and its
    TryExec, if it says one, there."""
    if app["hidden"] or app["terminal"]:
        return False
    return not app["tryexec"] or bool(shutil.which(app["tryexec"]))


def match_app(index, app_id):
    """The application of a window: by its id, its StartupWMClass, or its program's name."""
    if not app_id:
        return None
    low = app_id.lower()
    # Not the deleted ones (Hidden); those shown in menus before those that are not.
    candidates = sorted((a for a in index.values() if not a["hidden"]), key=lambda a: (a["nodisplay"], a["id"]))
    for a in candidates:
        if a["id"].lower() == low or (a["wmclass"] or "").lower() == low:
            return a
    for a in candidates:
        argv = exec_argv(a)
        if argv and os.path.basename(argv[0]).lower() == low:
            return a
    return None


def split_exec(line):
    """The Exec value's arguments: separated by spaces, and in double quotes with \\ before ", `,
    $ and \\."""
    args, cur, quoted, have, i = [], [], False, False, 0
    while i < len(line):
        c = line[i]
        if quoted:
            if c == "\\" and i + 1 < len(line) and line[i + 1] in '"`$\\':
                cur.append(line[i + 1])
                i += 2
                continue
            if c == '"':
                quoted = False
            else:
                cur.append(c)
        elif c == '"':
            quoted, have = True, True
        elif c in " \t":
            if cur or have:
                args.append("".join(cur))
            cur, have = [], False
        else:
            cur.append(c)
        i += 1
    if quoted:
        return None  # an unclosed quote: not a valid Exec
    if cur or have:
        args.append("".join(cur))
    return args


def exec_argv(app):
    """The program and its arguments, with its field codes: no files or URLs (%f %F %u %U), and
    %i, %c, %k and %% as the specification says."""
    args = split_exec(app["exec"])
    if not args:
        return None
    out = []
    for a in args:
        if a in DROPPED_CODES:
            continue
        if a == "%i":
            if app.get("icon"):
                out += ["--icon", app["icon"]]
            continue
        if a == "%c":
            out.append(app["name"])
            continue
        if a == "%k":
            out.append(app["path"])
            continue
        out.append(a.replace("%%", "\0").replace("%c", app["name"]).replace("%k", app["path"]).replace("\0", "%"))
    return out or None


def icon_file(icon):
    """The PNG or SVG file of an icon: a path, or a name in hicolor's sizes and in pixmaps."""
    if not icon:
        return None
    exts = (".png", ".svg")
    if os.path.isabs(icon):
        return icon if icon.endswith(exts) and os.path.isfile(icon) else None
    if "/" in icon:
        return None
    for base in ICON_DIRS:
        for size in ICON_SIZES:
            for ext in exts:
                p = os.path.join(base, size, "apps", icon + ext)
                if os.path.isfile(p):
                    return p
    for ext in exts:
        p = os.path.join(PIXMAPS, icon + ext)
        if os.path.isfile(p):
            return p
    return None


# --- X1 (docs/ampliacion.md): which programs are of X11 ----------------------------------------
X11_LIBS = ("libX11.so.6", "libxcb.so.1")
WAYLAND_LIB = "libwayland-client.so.0"
LIB_DIRS = ["/lib/x86_64-linux-gnu", "/usr/lib/x86_64-linux-gnu", "/lib64", "/usr/lib64", "/lib", "/usr/lib"]
NEEDED = {}  # path -> ((mtime, size), [names]) of what elf_needed read


def elf_needed(path):
    """The libraries an ELF file asks for (its DT_NEEDED), or None if it is no ELF of 64 bits,
    little-endian. Only its headers, its dynamic section and its string table are read."""
    try:
        st = os.stat(path)
    except OSError:
        return None
    key = (st.st_mtime_ns, st.st_size)
    if path in NEEDED and NEEDED[path][0] == key:
        return NEEDED[path][1]
    names = None
    try:
        with open(path, "rb") as f:
            head = f.read(64)
            if len(head) == 64 and head[:4] == b"\x7fELF" and head[4] == 2 and head[5] == 1:
                phoff, = struct.unpack_from("<Q", head, 0x20)
                phentsize, phnum = struct.unpack_from("<HH", head, 0x36)
                f.seek(phoff)
                ph = f.read(phentsize * phnum)
                loads, dynamic = [], None
                for i in range(phnum):
                    kind, _, offset, vaddr, _, filesz = struct.unpack_from("<IIQQQQ", ph, i * phentsize)
                    if kind == 1:
                        loads.append((vaddr, offset, filesz))
                    elif kind == 2:
                        dynamic = (offset, filesz)
                names = []
                if dynamic:
                    f.seek(dynamic[0])
                    dyn = f.read(dynamic[1])
                    needed, strtab, strsz = [], None, 0
                    for at in range(0, len(dyn) - 15, 16):
                        tag, val = struct.unpack_from("<qQ", dyn, at)
                        if tag == 0:
                            break
                        if tag == 1:
                            needed.append(val)
                        elif tag == 5:
                            strtab = val
                        elif tag == 10:
                            strsz = val
                    where = next((strtab - v + o for v, o, n in loads if strtab is not None and v <= strtab < v + n), None)
                    if where is not None and strsz:
                        f.seek(where)
                        table = f.read(min(strsz, 1 << 20))
                        names = [table[i:table.index(b"\0", i)].decode(errors="replace") for i in needed if i < len(table)]
    except (OSError, ValueError, struct.error):
        names = None
    NEEDED[path] = (key, names)
    return names


def libraries_of(program):
    """Every library `program` asks for, and those ask for, by name (found in LIB_DIRS)."""
    seen, queue = set(), list(elf_needed(program) or [])
    while queue and len(seen) < 400:
        name = queue.pop()
        if name in seen:
            continue
        seen.add(name)
        found = next((os.path.join(d, name) for d in LIB_DIRS if os.path.isfile(os.path.join(d, name))), None)
        if found:
            queue.extend(elf_needed(found) or [])
    return seen


def is_x11(app):
    """Whether application `app` is a program of X11: its .desktop's X-Helix-X11 says so; or its
    program is an ELF that links libX11 or libxcb, and nothing it links speaks Wayland (GTK, Qt,
    SDL and WebKit do, and stay on Wayland)."""
    key = (app.get("x11_key") or "").strip().lower()
    if key in ("true", "false"):
        return key == "true"
    argv = exec_argv(app)
    program = shutil.which(argv[0], path=os.environ.get("PATH") or "/usr/bin:/bin") if argv else None
    if not program or elf_needed(os.path.realpath(program)) is None:
        return False
    libs = libraries_of(os.path.realpath(program))
    return any(lib in libs for lib in X11_LIBS) and WAYLAND_LIB not in libs


def apps_list():
    index = apps_index()
    shown = [a for a in index.values() if not a["nodisplay"] and runnable(a) and exec_argv(a)]
    shown.sort(key=lambda a: a["name"].lower())
    return {"apps": [{"id": a["id"], "name": a["name"], "icon": bool(icon_file(a["icon"])), "user": a["user"],
                      "x11": is_x11(a)} for a in shown],
            "can_launch": display_here()}


def propose(program, app):
    """A1: a program the kernel does not let run, proposed to the person (403)."""
    proposed = False
    if os.path.exists(PROPOSALS):
        try:
            with open(PROPOSALS, "w", encoding="utf-8") as f:
                f.write(f"program {program}\n{app['name']}, desde Inicio\n")
            proposed = True
        except OSError:
            proposed = False
    return 403, {"approval": "proposed" if proposed else "needed", "program": program}


def status_line(fd, seconds):
    """The first line `helix-display x11` writes on its status descriptor (X1), within `seconds`."""
    end, got = time.monotonic() + seconds, b""
    poller = select.poll()
    poller.register(fd, select.POLLIN)
    while b"\n" not in got:
        left = end - time.monotonic()
        if left <= 0 or not poller.poll(int(left * 1000) + 1):
            break
        chunk = os.read(fd, 512)
        if not chunk:
            break
        got += chunk
    return got.split(b"\n")[0].decode(errors="replace")
# W2: the display sockets made for programs that draw their own frame (helix-app-N).
_SOCKETS = itertools.count(1)


def own_display(app):
    """W2: a display socket of this server's for application `app`, handed to helix-display:
    (its name in $XDG_RUNTIME_DIR, the control connection that keeps it, its path), or None if
    helix-display does not take it (the program is then launched as any other)."""
    family = getattr(socket, "AF_UNIX", None)
    if family is None or not hasattr(socket, "send_fds"):
        return None
    ctl = connect(5.0)
    if ctl is None:
        return None
    name = f"helix-app-{os.getpid()}-{next(_SOCKETS)}"
    path = os.path.join(runtime_dir(), name)
    listener = socket.socket(family, socket.SOCK_STREAM)
    try:
        try:
            os.unlink(path)
        except FileNotFoundError:
            pass
        listener.bind(path)
        listener.listen(16)
        socket.send_fds(ctl, [f"listen program {app['id']}\n".encode()], [listener.fileno()])
        said = next(lines_of(ctl), None)
    except OSError:
        said = None
    finally:
        listener.close()
    if said != "ok":
        ctl.close()
        try:
            os.unlink(path)
        except OSError:
            pass
        return None
    return name, ctl, path


def collect(p, display):
    """Waits for launched program `p`; then its own display socket, if it had one, goes."""
    p.wait()
    if display is not None:
        collect_now(display)


def launch(app_id):
    """Starts application `app_id`: (code, answer)."""
    app = apps_index().get(app_id) if isinstance(app_id, str) else None
    if app is None or not runnable(app):
        return 404, {"error": "no such application"}
    argv = exec_argv(app)
    if not argv:
        return 404, {"error": "its Exec says no program"}
    if not display_here():
        return 503, {"error": "there is no display to open it on"}
    env = dict(os.environ)
    env.setdefault("XDG_RUNTIME_DIR", runtime_dir())
    env.setdefault("WAYLAND_DISPLAY", "wayland-0")
    env.setdefault("PATH", "/usr/bin:/bin")
    home = env.get("HOME") or os.path.expanduser("~")
    # X1: a program of X11 goes through `helix-display x11`, which gives it an X server of its own,
    # and says on a pipe (HELIX_X11_STATUS_FD) whether it runs; in a session, with the control
    # connection to helix-display (HELIX_DISPLAY_CTL_FD) instead of a display connection.
    x11 = is_x11(app)
    # W2: a program that draws its own frame, with a display socket of its own (not one of X11:
    # its windows are its Xwayland's).
    display = own_display(app) if app.get("own_frame") and not x11 else None
    given = status_r = status_w = None
    if x11:
        helper = shutil.which("helix-display", path=env["PATH"])
        if not helper:
            return 503, {"error": "there is no helix-display to open a program of X11 with"}
        argv = [helper, "x11", "--"] + argv
        given = CTL_FD() if CTL_FD is not None else None
        if given is not None:
            env["HELIX_DISPLAY_CTL_FD"] = str(given)
        status_r, status_w = os.pipe()
        env["HELIX_X11_STATUS_FD"] = str(status_w)
    elif display is not None:
        env["WAYLAND_DISPLAY"] = display[0]
        env.pop("WAYLAND_SOCKET", None)
    else:
        # In a session, its own connection to the display, inherited (WAYLAND_SOCKET).
        given = WAYLAND_FD() if WAYLAND_FD is not None else None
        if given is not None:
            env["WAYLAND_SOCKET"] = str(given)
    try:
        p = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             cwd=home if os.path.isdir(home) else "/", env=env, start_new_session=True, close_fds=True,
                             pass_fds=tuple(fd for fd in (given, status_w) if fd is not None))
    except PermissionError:
        if display is not None:
            collect_now(display)
        # A1: not of the sealed disk, and nobody approved it.
        if status_r is not None:
            os.close(status_r)
        program = shutil.which(argv[0], path=env["PATH"]) or argv[0]
        return propose(os.path.realpath(program), app)
    except OSError as e:
        if display is not None:
            collect_now(display)
        if status_r is not None:
            os.close(status_r)
        return 404, {"error": f"it could not start: {e.strerror or e}"}
    finally:
        for fd in (given, status_w):
            if fd is not None:
                os.close(fd)
    # Someone has to collect it when it ends (and its own display socket, W2).
    threading.Thread(target=collect, args=(p, display), daemon=True).start()
    if not x11:
        return 200, {"ok": True, "pid": p.pid}
    said = status_line(status_r, 60)
    os.close(status_r)
    if said.startswith("denied "):
        return propose(said[len("denied "):], app)
    if not said.startswith("x11 "):
        return 503, {"error": f"its X server did not start: {said or 'nothing said'}"}
    return 200, {"ok": True, "pid": p.pid, "x11": said[len("x11 "):]}


def collect_now(display):
    """W2: a display socket of a program that did not start, gone."""
    _, ctl, path = display
    ctl.close()
    try:
        os.unlink(path)
    except OSError:
        pass


# --- the routes ----------------------------------------------------------------------------------
def serves(method, path):
    if method == "GET":
        return path == "/windows" or path == "/apps" or (path.startswith("/apps/") and path.endswith("/icon"))
    if method == "POST":
        return path == "/launch" or path.startswith("/windows/")
    return False


def get(path, query):
    """(code, body, kind) for a GET of serves()."""
    if path == "/windows":
        return 200, json.dumps(windows_state(query), ensure_ascii=False), "application/json"
    if path == "/apps":
        return 200, json.dumps(apps_list(), ensure_ascii=False), "application/json"
    app_id = urllib.parse.unquote(path[len("/apps/"):-len("/icon")])
    app = apps_index().get(app_id)
    f = icon_file(app.get("icon")) if app else None
    if not f:
        return 404, "no icon\n", "text/plain"
    with open(f, "rb") as fh:
        return 200, fh.read(), "image/svg+xml" if f.endswith(".svg") else "image/png"


def number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and abs(v) < 1 << 20


def post(path, data):
    """(code, body, kind) for a POST of serves()."""
    def answer(code, body):
        return code, json.dumps(body, ensure_ascii=False), "application/json"

    if path == "/launch":
        code, body = launch(data.get("id"))
        return answer(code, body)
    if path == "/windows/area":
        r = [data.get(k) for k in ("x", "y", "w", "h")]
        if not all(number(v) for v in r):
            return answer(400, {"error": "an area is {x, y, w, h}"})
        order = "area " + " ".join(str(int(v)) for v in r)
    elif path == "/windows/top":
        rects = data.get("rects")
        if not isinstance(rects, list) or len(rects) > 16 \
                or not all(isinstance(r, list) and len(r) == 4 and all(number(v) for v in r) for r in rects):
            return answer(400, {"error": "rects is a list of up to 16 [x, y, w, h]"})
        order = " ".join(["top"] + [str(int(v)) for r in rects for v in r])
    else:
        parts = path.strip("/").split("/")
        if len(parts) != 3 or not parts[1].isdigit() or parts[2] not in ACTIONS:
            return answer(404, {"error": "not a window's action"})
        order = f"{parts[2]} {int(parts[1])}"
    said = ask(order)
    if said is None:
        return answer(503, {"error": "there is no display"})
    if said and said[-1] == "ok":
        return answer(200, {"ok": True})
    why = said[-1][len("error "):] if said and said[-1].startswith("error") else "no answer"
    return answer(404 if "no such window" in why else 400, {"error": why})
