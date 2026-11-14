"""docs/ampliacion.md, L1: the greeter, used as a person would, in a headless Edge (Playwright),
against ui/serve.py in greeter mode (`--greeter`) and a fake helix-session that answers its
logins as the kernel would: right for the test machine's passwords (kernel/accounts.py), and
wrong after 2 s for anything else. /etc/passwd is a file of the test's own. Each check writes one
line, PASS or FAIL. Then, without a browser, the lock of a person's session on Hélix (the
account's, serve_session.AccountLock), with /dev/helix/login played by the test.

    python ui/test/greeter_test.py [OUT]
"""

import errno
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

from playwright.sync_api import sync_playwright

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(tempfile.gettempdir(), "helix-greeter")
TOKEN = "f00dfeed" * 4
ACCOUNTS = {"helix": "puerta-helix", "ana": "puerta-ana"}
PASSWD = ("helix-system:x:999:999:Hélix (sistema):/:/bin/sh\n"
          "helix:x:1000:1000:Hélix:/wine:/bin/sh\n"
          "ana:x:1001:1001:Ana:/home/ana:/bin/sh\n"
          "nobody:x:65534:65534:nobody:/nonexistent:/bin/sh\n")
results = []


def check(name, ok, detail):
    results.append(ok)
    print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class FakeSessionManager:
    """helix-session's greeter socket, on TCP (the host has no AF_UNIX for everyone): `login`,
    and `ok` or, 2 s later as the kernel does, `wrong`."""

    def __init__(self):
        self.port = free_port()
        self.asked = []
        self.sock = socket.create_server(("127.0.0.1", self.port))
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            conn, _ = self.sock.accept()
            threading.Thread(target=self.one, args=(conn,), daemon=True).start()

    def one(self, conn):
        with conn:
            data = b""
            while data.count(b"\n") < 3:
                got = conn.recv(256)
                if not got:
                    return
                data += got
            what, user, password = data.decode().split("\n")[:3]
            self.asked.append((what, user))
            if what == "login" and ACCOUNTS.get(user) == password:
                conn.sendall(b"ok\n")
            else:
                time.sleep(2)
                conn.sendall(b"wrong\n")


class Greeter:
    def __init__(self, manager, folder):
        self.port = free_port()
        self.passwd = os.path.join(folder, "passwd")
        with open(self.passwd, "w", encoding="utf-8", newline="\n") as f:
            f.write(PASSWD)
        env = dict(os.environ, HELIX_SESSION_TOKEN=TOKEN, HELIX_PASSWD_FILE=self.passwd,
                   HELIX_DEV_DIR=os.path.join(folder, "dev"), PYTHONIOENCODING="utf-8")
        self.log = open(os.path.join(folder, "greeter.log"), "w+", encoding="utf-8")
        self.proc = subprocess.Popen([sys.executable, "-u", os.path.join(UI, "serve.py"), "--greeter", "--greeter-socket",
                                      f"tcp:127.0.0.1:{manager.port}", "--port", str(self.port),
                                      "--state-dir", os.path.join(folder, "state")],
                                     stdout=self.log, stderr=subprocess.STDOUT, env=env)
        for _ in range(100):
            if self.status("/greeter.html")[0]:
                return
            time.sleep(0.1)
        raise RuntimeError("the greeter's server did not start")

    @property
    def url(self):
        return f"http://127.0.0.1:{self.port}"

    def status(self, path, cookie=None):
        req = urllib.request.Request(self.url + path, headers={"Cookie": f"helix_session={cookie}"} if cookie else {})
        try:
            with urllib.request.urlopen(req, timeout=5) as r:
                return r.status, r.read()
        except urllib.error.HTTPError as e:
            return e.code, b""
        except OSError:
            return 0, b""

    def said(self):
        self.log.flush()
        with open(self.log.name, encoding="utf-8") as f:
            return f.read()

    def stop(self):
        self.proc.terminate()
        self.proc.wait(10)


def greeter_checks(page, g, manager):
    # G1: the secret.
    no = [g.status(p)[0] for p in ("/", "/greeter.html", "/greeter/people")]
    check("G1 the secret", all(c == 403 for c in no), f"without it, {no}")
    page.goto(g.url + f"/greeter.html?token={TOKEN}")
    page.wait_for_selector("#people button.person")
    cookies = {c["name"]: c for c in page.context.cookies()}
    kept = cookies.get("helix_session", {})
    check("G1 the secret, as a cookie", kept.get("value") == TOKEN and kept.get("httpOnly") and "token" not in page.url,
          f"cookie httpOnly={kept.get('httpOnly')}, sameSite={kept.get('sameSite')}; the page is {page.url}")

    # G2: the people, with their names and initials; not the system's account, nor nobody.
    cards = page.locator("#people button.person")
    labels = [cards.nth(i).get_attribute("aria-label") for i in range(cards.count())]
    initials = [cards.nth(i).locator(".avatar").inner_text() for i in range(cards.count())]
    colors = [cards.nth(i).locator(".avatar").evaluate("e => getComputedStyle(e).backgroundColor") for i in range(cards.count())]
    check("G2 the people", labels == ["Hélix (helix)", "Ana (ana)"] and initials == ["H", "A"] and all(colors),
          f"{labels}, initials {initials}, colors {colors}")
    said = g.said()
    check("G2 the log says them", "greeter: people helix (Hélix), ana (Ana)" in said, said.strip().splitlines()[-1:])

    # G3: the keyboard: the first one has the focus; the arrows; Enter; Esc back.
    first = page.evaluate("document.activeElement.dataset.name")
    page.keyboard.press("ArrowRight")
    second = page.evaluate("document.activeElement.dataset.name")
    page.keyboard.press("Enter")
    page.wait_for_selector("#enter:not([hidden])")
    who = page.inner_text("#who-name")
    focus = page.evaluate("document.activeElement.id")
    page.keyboard.press("Escape")
    back = page.evaluate("document.activeElement.dataset.name") == "ana" and page.is_hidden("#enter")
    check("G3 the keyboard", (first, second, who, focus) == ("helix", "ana", "Ana", "password") and back,
          f"first {first}, then {second}; Enter: {who}, the focus on {focus}; Esc back to ana: {back}")

    # G4: a wrong password: «Contraseña incorrecta» when the kernel says so, 2 s later.
    page.keyboard.press("Enter")
    page.fill("#password", "mal")
    began = time.time()
    page.keyboard.press("Enter")
    checking = page.inner_text("#said")
    page.wait_for_function("() => document.getElementById('said').textContent === 'Contraseña incorrecta'", timeout=10_000)
    took = time.time() - began
    empty = page.input_value("#password") == "" and page.is_enabled("#password")
    os.makedirs(OUT, exist_ok=True)
    page.screenshot(path=os.path.join(OUT, "greeter-wrong.png"))
    check("G4 a wrong password", checking == "Comprobando…" and took >= 2 and empty,
          f"«{checking}», then «Contraseña incorrecta» after {took:.1f} s; the field empty again: {empty}")

    # G5: the right one: the session manager lets her in.
    page.fill("#password", "puerta-ana")
    page.keyboard.press("Enter")
    page.wait_for_function("() => document.getElementById('said').textContent === 'Entrando…'", timeout=10_000)
    check("G5 the right one", ("login", "ana") in manager.asked and manager.asked.count(("login", "ana")) == 2,
          f"the session manager was asked {manager.asked}")

    # G6: nothing of the desktop.
    desk = {p: g.status(p, TOKEN)[0] for p in ("/index.html", "/shell.js", "/composition", "/vfs", "/state", "/setup", "/people")}
    check("G6 nothing of the desktop", all(c == 404 for c in desk.values()), desk)

    # G7: a person made meanwhile (U2) appears, and the screen is the same between two pictures.
    page.goto(g.url + "/greeter.html")
    page.wait_for_selector("#people button.person")
    a = page.screenshot()
    time.sleep(1.5)
    b = page.screenshot()
    with open(g.passwd, "a", encoding="utf-8", newline="\n") as f:
        f.write("luis:x:1002:1002:Luis García:/home/luis:/bin/sh\n")
    page.wait_for_function("() => document.querySelectorAll('#people button.person').length === 3", timeout=12_000)
    page.screenshot(path=os.path.join(OUT, "greeter.png"))
    third = page.locator("#people button.person").nth(2).get_attribute("aria-label")
    check("G7 still, and a new person", a == b and third == "Luis García (luis)",
          f"two pictures 1.5 s apart the same: {a == b}; the third: {third}")


def lock_checks():
    """The lock of a person's session on Hélix, with /dev/helix/login played here."""
    sys.path.insert(0, UI)
    import serve  # noqa: F401  (serve.py's Lock)
    import serve_session
    written = []

    def device(name, text):
        written.append((name, text))
        return None if text == "ana\npuerta-ana\n" else errno.EACCES

    serve_session.on_helix = lambda: True
    serve_session._write_device = device
    os.environ["USER"] = "ana"
    lock = serve_session.make_lock(serve.Lock)
    fresh = lock is not None and not lock.is_locked() and lock.state()["account"] and lock.state()["has_password"]
    lock.lock()
    wrong = lock.unlock("puerta-helix")[0]
    still = lock.is_locked()
    right = lock.unlock("puerta-ana")[0]
    only_hers = all(name == "login" and text.startswith("ana\n") for name, text in written)
    check("S1 the account's lock", fresh and not wrong and still and right and not lock.is_locked() and only_hers,
          f"unlocked at first, with a password ({fresh}); helix's refused ({not wrong}, still locked {still}); "
          f"hers unlocks ({right}); only her own name written: {[t.split(chr(10))[0] for _, t in written]}")
    check("S1 no desktop password", lock.set_password(None, "otra") == ("account", 0.0), "set_password says it is the account's")


def main():
    os.makedirs(OUT, exist_ok=True)
    folder = tempfile.mkdtemp(prefix="helix-greeter-")
    manager = FakeSessionManager()
    g = Greeter(manager, folder)
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(channel="msedge", headless=True)
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            try:
                greeter_checks(page, g, manager)
            except Exception as e:  # a step that never came: one FAIL, and the picture
                page.screenshot(path=os.path.join(OUT, "greeter-failed.png"))
                check("greeter", False, f"{type(e).__name__}: {e}")
            browser.close()
    finally:
        g.stop()
    lock_checks()
    print(f"{sum(results)} of {len(results)} checks passed; pictures in {OUT}")
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
