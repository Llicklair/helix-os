#!/usr/bin/env python3
"""docs/ampliacion.md, I1: the desktop's side of the installer (ui/serve_install.py, through
ui/serve.py), with no Hélix: a list of disks in a file, and a stand-in for the service `instalar`
(helix-install --serve) on a port of its own that answers as helix-install does. Standard library
only; it does not open a browser (ui/install.js is only checked for its user names, by Node, if
there is one).

    python ui/test/install_test.py

Exits with 0 if every check holds.
"""
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

UI = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DISKS = "0 system 654532608 helixfs virtio-blk\n1 data 67108864 helixfs virtio-blk\n2 free 2147483648 empty virtio-blk helix-destino\n"
SAID = ["I1 disk 2 2147483648 empty virtio-blk helix-destino", "I1 proposal 7 pending", "I1 approved", "I1 esp 4320768",
        "I1 system 0 1000", "I1 system 1000 1000", "I1 data 32768", "I1 verify 1000 1000", "I1 table", "I1 done"]
failed = []


def check(what, ok):
    print(f"[install-test] {what}: {'ok' if ok else 'FAILED'}")
    if not ok:
        failed.append(what)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def service(port, asked):
    """The stand-in for helix-install --serve: one connection, its request kept, its lines said."""
    listener = socket.socket()
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", port))
    listener.listen(1)
    conn, _ = listener.accept()
    f = conn.makefile("rw", encoding="utf-8")
    for line in f:
        if line == "\n":
            break
        key, _, value = line.rstrip("\n").partition(" ")
        asked[key] = value
    for line in SAID:
        f.write(line + "\n")
        f.flush()
        time.sleep(0.3)
    conn.close()
    listener.close()


def serve(port, state, disks, service_port):
    env = dict(os.environ, HELIX_INSTALL_DISKS=disks, HELIX_INSTALL_PORT=str(service_port))
    p = subprocess.Popen([sys.executable, os.path.join(UI, "serve.py"), "--state-dir", state, "--port", str(port)],
                         env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        try:
            socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
            return p
        except OSError:
            time.sleep(0.1)
    return p


def call(port, path, body=None):
    request = urllib.request.Request(f"http://127.0.0.1:{port}{path}", method="POST" if body is not None else "GET",
                                     data=json.dumps(body).encode() if body is not None else None,
                                     headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=10) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read())


def browser(folder, disks):
    """With --browser: the app in a headless Edge (Playwright, as ui/test/desktop_test.py): the
    disks, the form, the warning for a disk that is not empty, and the steps to the end."""
    from playwright.sync_api import sync_playwright

    state = os.path.join(folder, "state3")
    os.makedirs(state, exist_ok=True)
    with open(os.path.join(state, "setup.local.json"), "w", encoding="utf-8") as f:
        json.dump({"done": True}, f)  # the first boot's assistant, done
    with open(disks, "a", encoding="utf-8", newline="\n") as f:
        f.write("3 free 8000000000 gpt virtio-blk viejo\n")
    port, service_port = free_port(), free_port()
    asked = {}
    threading.Thread(target=service, args=(service_port, asked), daemon=True).start()
    server = serve(port, state, disks, service_port)
    try:
        with sync_playwright() as p:
            b = p.chromium.launch(channel="msedge", headless=True)
            page = b.new_page(viewport={"width": 1280, "height": 900})
            page.goto(f"http://127.0.0.1:{port}/")
            page.wait_for_selector("#start-button svg")
            page.click("#start-button")
            page.click("#start .tile:has-text('Instalar Hélix')")
            win = page.locator("section.window[aria-label='Instalar Hélix']")
            win.locator("input[type=radio]").first.wait_for()
            radios = win.locator("input[type=radio]")
            disabled = [radios.nth(i).is_disabled() for i in range(radios.count())]
            check("the app lists the disks; those of the running system cannot be chosen", disabled == [True, True, False, False])
            win.locator("input[value='3']").check()
            warned = "no está vacío" in win.inner_text()
            win.locator("input[value='2']").check()
            check("a disk that is not empty is warned of, an empty one not", warned and "no está vacío" not in win.inner_text())
            win.locator("input[aria-label='Tu nombre']").fill("Marcos Pérez")
            guessed = win.locator("input[aria-label='Nombre de usuario']").input_value()
            win.locator("input[aria-label='Contraseña']").fill("puerta-marcos")
            win.locator("input[aria-label='Repite la contraseña']").fill("otra")
            win.locator("button:has-text('Instalar')").click()
            mismatch = "no son iguales" in win.inner_text()
            win.locator("input[aria-label='Repite la contraseña']").fill("puerta-marcos")
            win.locator("button:has-text('Instalar')").click()
            win.locator("text=Apaga, quita el medio y arranca desde el disco").wait_for(timeout=20_000)
            done_steps = win.locator("ol.steps li.done").count()
            page.screenshot(path=os.path.join(folder, "install.png"))
            b.close()
        check("the user name is guessed from the name, and two different passwords are refused", guessed == "marcos" and mismatch)
        check("the app follows it to «Apaga, quita el medio y arranca desde el disco», every step done",
              done_steps == 6 and asked.get("user") == "marcos" and asked.get("install") == "2")
    finally:
        server.terminate()


def main():
    folder = tempfile.mkdtemp()
    servers = []
    try:
        disks = os.path.join(folder, "disks")
        with open(disks, "w", encoding="utf-8", newline="\n") as f:
            f.write(DISKS)
        port, service_port = free_port(), free_port()
        asked = {}
        threading.Thread(target=service, args=(service_port, asked), daemon=True).start()
        servers.append(serve(port, os.path.join(folder, "state"), disks, service_port))

        code, listed = call(port, "/install/disks")
        check("GET /install/disks lists the three disks, the third free and empty",
              code == 200 and listed["available"] and [d["role"] for d in listed["disks"]] == ["system", "data", "free"]
              and listed["disks"][2] == {"n": 2, "role": "free", "bytes": 2147483648, "found": "empty", "model": "virtio-blk helix-destino"})
        code, answer = call(port, "/install", {"disk": 2, "user": "Marcos", "name": "Marcos", "password": "x"})
        check("a user name that is not one is refused (400)", code == 400 and not answer["ok"])
        code, answer = call(port, "/install", {"disk": 2, "user": "marcos", "name": "Marcos Pérez", "password": "puerta-marcos"})
        check("POST /install starts it", code == 200 and answer["ok"])
        code, answer = call(port, "/install", {"disk": 2, "user": "marcos", "name": "M", "password": "p"})
        check("a second one while the first runs is refused (409)", code == 409)
        state = {}
        for _ in range(100):
            _, state = call(port, "/install/progress")
            if not state["running"]:
                break
            time.sleep(0.2)
        check("GET /install/progress follows it to the end, line by line",
              state.get("lines") == SAID and state.get("done") and not state.get("rejected") and not state.get("error"))
        check("the service got the disk, the user, the name and the password",
              asked == {"install": "2", "user": "marcos", "name": "Marcos Pérez", "password": "puerta-marcos"})
        log = "".join(open(os.path.join(root, n), encoding="utf-8", errors="replace").read()
                      for root, _, names in os.walk(os.path.join(folder, "state")) for n in names)
        check("the password is in no file of the server's state", "puerta-marcos" not in log)

        # Where there is no list of disks (not Hélix): it says so, and installs nothing.
        other = free_port()
        servers.append(serve(other, os.path.join(folder, "state2"), os.path.join(folder, "none"), service_port))
        code, listed = call(other, "/install/disks")
        check("with no /dev/helix/disks, it says that it cannot install here", code == 200 and not listed["available"] and listed["why"])
        code, answer = call(other, "/install", {"disk": 2, "user": "marcos", "name": "M", "password": "p"})
        check("and refuses to install (409)", code == 409)

        node = shutil.which("node")
        if node:
            script = ("import(process.argv[1]).then(m => console.log(JSON.stringify("
                      "[m.userFrom('Marcos Pérez'), m.userFrom('  Ñandú 2'), m.userFrom('Ana-María López')])))")
            url = "file:///" + os.path.join(UI, "install.js").replace("\\", "/").lstrip("/")
            out = subprocess.run([node, "-e", script, url], capture_output=True, text=True).stdout.strip()
            check("install.js makes user names from names (Node)", out.startswith("[") and json.loads(out) == ["marcos", "nandu", "ana-maria"])
        else:
            print("[install-test] no Node here: install.js's user names not checked")
        if "--browser" in sys.argv:
            browser(folder, disks)
    finally:
        for p in servers:
            p.terminate()
        shutil.rmtree(folder, ignore_errors=True)
    print(f"[install-test] {'all good' if not failed else 'FAILED: ' + ', '.join(failed)}")
    return 0 if not failed else 1


if __name__ == "__main__":
    sys.exit(main())
