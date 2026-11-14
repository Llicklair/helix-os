"""The desktop's side of the installer (docs/ampliacion.md, I1), for ui/serve.py.

It runs no program: it reads the kernel's list of disks (/dev/helix/disks), and talks to the
service `instalar` (kernel/services.d/instalar: helix-install --serve, which helix-launch starts on
demand) by a socket on 127.0.0.1:7072. The password goes from the page to here and from here to the
service, always on this machine, and nothing writes it anywhere.

  GET  /install/disks     {"available", "why", "disks": [{"n", "role", "bytes", "found", "model"}]}
  POST /install           {"disk", "user", "name", "password"}: one installation at a time
  GET  /install/progress  {"running", "lines", "done", "rejected", "error"}
"""
import json
import os
import re
import socket
import threading

# The kernel's list, and the service's port (ui/test/install_test.py gives others, to try it
# without Hélix).
DISKS = os.environ.get("HELIX_INSTALL_DISKS", "/dev/helix/disks")
SERVICE = ("127.0.0.1", int(os.environ.get("HELIX_INSTALL_PORT", "7072")))
USER = re.compile(r"[a-z_][a-z0-9_-]{0,31}")
NOT_HERE = "Aquí no se puede instalar: este escritorio no corre sobre el núcleo de Hélix."


class Job:
    """The installation going on (or the last one): what helix-install has said, a line each."""

    def __init__(self):
        self.lock = threading.Lock()
        self.running = False
        self.lines = []
        self.done = False
        self.rejected = False
        self.error = None

    def state(self):
        with self.lock:
            return {"running": self.running, "lines": list(self.lines), "done": self.done,
                    "rejected": self.rejected, "error": self.error}


JOB = Job()


def disks():
    """The disks, as the kernel lists them; or why there are none here."""
    if not os.path.exists(DISKS):
        return {"available": False, "why": NOT_HERE, "disks": []}
    try:
        with open(DISKS, encoding="utf-8") as f:
            text = f.read()
    except OSError as e:
        return {"available": False, "why": f"No se pudo leer la lista de discos: {e}", "disks": []}
    out = []
    for line in text.splitlines():
        parts = line.split(" ", 4)
        if len(parts) < 4 or not parts[0].isdigit() or not parts[2].isdigit():
            continue
        out.append({"n": int(parts[0]), "role": parts[1], "bytes": int(parts[2]), "found": parts[3],
                    "model": parts[4] if len(parts) > 4 else ""})
    return {"available": True, "why": "", "disks": out}


def run(n, user, name, password):
    """Asks the service, and keeps what it says until it closes."""
    try:
        with socket.create_connection(SERVICE, timeout=15) as s:
            s.sendall(f"install {n}\nuser {user}\nname {name}\npassword {password}\n\n".encode("utf-8"))
            password = None
            s.settimeout(None)  # the person may take a while to approve it
            with s.makefile("r", encoding="utf-8", errors="replace") as f:
                for line in f:
                    line = line.rstrip("\n")
                    with JOB.lock:
                        JOB.lines.append(line)
                        if line == "I1 done":
                            JOB.done = True
                        elif line == "I1 rejected":
                            JOB.rejected = True
                        elif line.startswith("I1 error "):
                            JOB.error = line[len("I1 error "):]
    except OSError as e:
        with JOB.lock:
            JOB.error = f"no se pudo hablar con el instalador (127.0.0.1:{SERVICE[1]}): {e}"
    finally:
        with JOB.lock:
            JOB.running = False
            if not (JOB.done or JOB.rejected or JOB.error):
                JOB.error = "el instalador acabó sin decir cómo"


def start(data):
    """(HTTP code, answer) of a request to install."""
    if not os.path.exists(DISKS):
        return 409, {"ok": False, "error": NOT_HERE}
    n, user, name, password = data.get("disk"), data.get("user"), data.get("name", ""), data.get("password")
    if not isinstance(n, int) or isinstance(n, bool) or n < 0:
        return 400, {"ok": False, "error": "elige un disco"}
    if not isinstance(user, str) or not USER.fullmatch(user):
        return 400, {"ok": False, "error": "el nombre de usuario va en minúsculas, sin espacios (32 letras como mucho)"}
    if not isinstance(name, str) or len(name) > 100 or "\n" in name or ":" in name:
        return 400, {"ok": False, "error": "el nombre, en una línea y sin «:» (100 letras como mucho)"}
    if not isinstance(password, str) or not password or len(password) > 256 or "\n" in password:
        return 400, {"ok": False, "error": "falta la contraseña"}
    with JOB.lock:
        if JOB.running:
            return 409, {"ok": False, "error": "ya hay una instalación en marcha"}
        JOB.running, JOB.lines, JOB.done, JOB.rejected, JOB.error = True, [], False, False, None
    threading.Thread(target=run, args=(n, user, name.strip(), password), daemon=True).start()
    return 200, {"ok": True}


def get(handler, path):
    """GET /install/disks and /install/progress."""
    if path == "/install/disks":
        return handler.reply(200, json.dumps(disks(), ensure_ascii=False))
    if path == "/install/progress":
        return handler.reply(200, json.dumps(JOB.state(), ensure_ascii=False))
    return handler.reply(404, json.dumps({"error": "not found"}))


def post(handler, data):
    """POST /install."""
    code, answer = start(data)
    return handler.reply(code, json.dumps(answer, ensure_ascii=False))
