"""Hito H (docs/sistema.md): the desktop, used as a person would, in a headless Edge
(Playwright) against ui/serve.py with a state folder of its own. Each criterion writes one
line, PASS or FAIL, and what the machine (the server's state) kept. Screenshots go to OUT.
Hito I7: the first boot's assistant, walked with the mouse and the keyboard on a fresh state
folder, skipped on another, and its choices changed afterwards in Ajustes. (H's state folder
starts with the first boot done, as a machine that already had it.) Hito J5: «Acerca de este
equipo» with a machine back on its version after an update that did not come up.

    python ui/test/desktop_test.py [OUT]
"""

import ast
import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

from playwright.sync_api import sync_playwright

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(tempfile.gettempdir(), "helix-hito-h")
PASSWORD = "hélix-1234"
results = []
PAGES = []  # the page in use, for a screenshot if something fails


def check(name, ok, detail):
    results.append(ok)
    print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    """ui/serve.py on a port of its own, with `state` as its state folder."""

    def __init__(self, state, idle=600):
        self.state, self.idle, self.port, self.proc = state, idle, free_port(), None

    def start(self):
        self.proc = subprocess.Popen([sys.executable, os.path.join(UI, "serve.py"), "--state-dir", self.state,
                                      "--port", str(self.port), "--idle-lock", str(self.idle)],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            try:
                urllib.request.urlopen(self.url + "/lock", timeout=1)
                return self
            except OSError:
                time.sleep(0.1)
        raise RuntimeError("the shell server did not start")

    def stop(self):
        self.proc.terminate()
        self.proc.wait(10)

    @property
    def url(self):
        return f"http://127.0.0.1:{self.port}"

    def status(self, method, path, body=None):
        req = urllib.request.Request(self.url + path, method=method, headers={"Content-Type": "application/json"},
                                     data=None if body is None else json.dumps(body).encode())
        try:
            with urllib.request.urlopen(req, timeout=5) as r:
                return r.status
        except urllib.error.HTTPError as e:
            return e.code

    def kept(self, name):
        """What the machine keeps: a state file, read straight from the disk."""
        try:
            with open(os.path.join(self.state, name), encoding="utf-8") as f:
                return json.load(f)
        except (OSError, ValueError):
            return None


def program_calls(name):
    """What a module of ui/ calls that runs a program (os.exec*, os.spawn*, os.posix_spawn*,
    os.fork*, os.system, os.popen), and the modules for it that it imports (subprocess, pty)."""
    with open(os.path.join(UI, name), encoding="utf-8") as f:
        tree = ast.parse(f.read())
    found = []
    for node in ast.walk(tree):
        if (isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute) and isinstance(node.func.value, ast.Name)
                and node.func.value.id == "os" and re.match(r"(exec|spawn|posix_spawn|fork|system|popen)", node.func.attr)):
            found.append("os." + node.func.attr)
        if isinstance(node, ast.Import):
            found += [f"import {a.name}" for a in node.names if a.name in ("subprocess", "pty", "multiprocessing")]
        if isinstance(node, ast.ImportFrom) and node.module in ("subprocess", "pty", "multiprocessing"):
            found.append(f"import {node.module}")
    return found


def open_app(page, name):
    page.click("#start-button")
    page.click(f"#start .tile:has-text('{name}')")
    # The first time an app needs a permission, it asks (an old, answered dialog stays hidden).
    allow = page.locator("#dialog:not([hidden]) .dialog-box button:has-text('Permitir')")
    if allow.count():
        allow.click()
    page.wait_for_selector(f"section.window[aria-label='{name}']")
    return page.locator(f"section.window[aria-label='{name}']")


def close_app(page, name):
    page.locator(f"section.window[aria-label='{name}'] .ctl.close").click()


def term(page, line):
    """A Terminal command, typed; gives what it wrote back."""
    win = page.locator("section.window[aria-label='Terminal']")
    out = win.locator(".term")
    before = out.inner_text()
    win.locator(".term-input").fill(line)
    win.locator(".term-input").press("Enter")
    page.wait_for_function("([b]) => document.querySelector('.term').innerText.length > b.length && document.querySelector('.term').innerText.trimEnd().endsWith('$')", arg=[before])
    text = out.inner_text()[len(before):]
    return text.split("\n", 1)[1].rsplit("hélix:", 1)[0].strip() if "\n" in text else ""


def tree(server):
    return (server.kept("vfs.local.json") or {}).get("tree", {})


# Hito J5: a machine back on version 2 after version 3 did not come up, as /system tells it there
# (helix-update-report). HELIX_SYSTEM_JSON may name what a machine's /system said instead
# (os/update-test.sh keeps it in its evidence).
SAMPLE_SYSTEM = {
    "available": True, "system": "Ubuntu 24.04.3 LTS", "hostname": "helix", "kernel": "6.8.0-87-generic",
    "machine": "x86_64", "cpu": "QEMU Virtual CPU", "cpus": 2, "memory_total": 2 << 30, "memory_available": 1 << 30,
    "disk_total": 2560 << 20, "disk_free": 1 << 30, "uptime_s": 300,
    "helix": {"version": 2, "slot": "B", "entries": {"A": "helix-a+0-3.conf", "B": "helix-b.conf"},
              "update": {"state": "failed", "from": 2, "to": 3, "to_slot": "A", "entry": "helix-a+0-3.conf",
                         "text": "La versión 3 no arrancó bien en 3 intentos: el equipo volvió solo a la 2. No se ha perdido nada tuyo."}},
}


def about_update(browser):
    """J5: «Acerca de este equipo» says which version runs, from which slot, and how the last
    update went, as the machine's /system tells it."""
    path = os.environ.get("HELIX_SYSTEM_JSON")
    system = json.load(open(path, encoding="utf-8")) if path else SAMPLE_SYSTEM
    h = system["helix"]
    state = tempfile.mkdtemp(prefix="helix-j-")
    with open(os.path.join(state, "setup.local.json"), "w", encoding="utf-8") as f:
        json.dump({"done": True}, f)
    server = Server(state).start()
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    PAGES.append(page)
    # Off a Linux machine the server has no machine to describe: the page gets the machine's answer.
    page.route("**/system", lambda route: route.fulfill(status=200, content_type="application/json",
                                                        body=json.dumps(system, ensure_ascii=False)))
    page.goto(server.url)
    page.wait_for_selector("#start-button svg")
    open_app(page, "Ajustes")
    page.click("text=Acerca de")
    page.wait_for_selector(".facts dd.update")
    version = page.locator(".facts dt:text-is('Versión de Hélix') + dd").inner_text()
    update = page.locator(".facts dd.update")
    shown, kind = update.inner_text(), update.get_attribute("class")
    page.screenshot(path=os.path.join(OUT, "J5-about.png"))
    page.close()
    server.stop()
    check("J5 «Acerca de este equipo»", version == f"{h['version']} · ranura {h['slot']}" and shown == h["update"]["text"]
          and h["update"]["state"] in kind.split(),
          f"Versión de Hélix {version!r}; Actualizaciones {shown!r} (as {kind!r}){' from ' + path if path else ''}")


def first_boot(browser):
    """I7: the assistant, walked (A), skipped (B), and what it chose changed in Ajustes (on B)."""
    state_a = tempfile.mkdtemp(prefix="helix-i-a-")
    a = Server(state_a).start()
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    PAGES.append(page)
    page.goto(a.url)
    page.wait_for_selector("#setup:not([hidden]) .setup-card")
    shown = page.locator(".setup-steps li.on").inner_text()
    # The keyboard, with the keyboard: Tab to "Español", Enter.
    page.locator("#setup-try").focus()
    for _ in range(12):
        if page.evaluate("document.activeElement?.textContent") == "Español":
            break
        page.keyboard.press("Shift+Tab")
    page.keyboard.press("Enter")
    page.wait_for_selector(".setup-said")
    told_keyboard = page.locator(".setup-said").inner_text()
    page.fill("#setup-try", "eñe")
    page.click("text=Siguiente")
    page.select_option("select[aria-label='Zona horaria']", "Europe/Madrid")
    page.wait_for_selector("text=Allí son las")
    page.click("text=Siguiente")
    # You: the name and the password, Enter in the last field.
    page.fill("#setup-name", "Ana")
    page.fill("#setup-password", PASSWORD)
    page.fill("#setup-again", PASSWORD)
    page.press("#setup-again", "Enter")
    page.wait_for_selector("#setup-immune-head")
    immune = page.locator("#setup-immune-head").inner_text()
    page.screenshot(path=os.path.join(OUT, "I7-assistant.png"))
    page.click("text=Empezar")
    page.wait_for_selector("#setup", state="hidden")
    walked = a.kept("setup.local.json") or {}
    named = page.locator("#start-user").inner_text()
    lock = a.kept("lock.local.json") or {}
    # The next boot (the shell server again): with a password the desktop starts locked; the
    # password opens it, and there is no assistant.
    a.stop()
    a = Server(state_a).start()
    page.goto(a.url)
    page.wait_for_selector("#lock:not([hidden])")
    on_lock = page.locator("#lock-user").inner_text()
    page.click("#lock")
    page.fill("#lock-password", PASSWORD)
    page.press("#lock-password", "Enter")
    page.wait_for_selector("#start-button svg")
    page.wait_for_timeout(1500)
    again = page.locator("#setup").is_visible()
    a_ok = (shown.lower().endswith("teclado") and "no se aplica" in told_keyboard and walked.get("keyboard") == "es"
            and walked.get("timezone") == "Europe/Madrid" and walked.get("done") is True and named == "Ana" and on_lock == "Ana"
            and "hash" in lock and PASSWORD not in json.dumps(lock) and not again)
    a.stop()
    # B: skipped at once; then Ajustes changes the keyboard, the zone and the name.
    b = Server(tempfile.mkdtemp(prefix="helix-i-b-")).start()
    page.goto(b.url)
    page.wait_for_selector("#setup:not([hidden]) .setup-card")
    page.click("text=Saltar")
    page.wait_for_selector("#setup", state="hidden")
    skipped = b.kept("setup.local.json") or {}
    no_password = b.kept("lock.local.json") is None
    open_app(page, "Ajustes")
    page.click("text=Teclado y hora")
    page.click("button:text-is('Alemán')")
    page.wait_for_timeout(500)
    page.select_option("select[aria-label='Zona horaria']", "America/Bogota")
    page.wait_for_timeout(500)
    page.click("text=Personalización")
    page.fill("input[aria-label='Tu nombre']", "Luis")
    page.click("button:text-is('Guardar')")
    page.wait_for_timeout(800)
    changed = b.kept("setup.local.json") or {}
    comp = b.kept("composition.local.json") or {}
    start_user = page.locator("#start-user").inner_text()
    page.screenshot(path=os.path.join(OUT, "I7-settings.png"))
    b_ok = (skipped.get("done") is True and no_password and changed.get("keyboard") == "de" and changed.get("timezone") == "America/Bogota"
            and comp.get("user") == "Luis" and start_user == "Luis")
    b.stop()
    check("I7 the assistant in the browser", a_ok and b_ok,
          f"walked: first step {shown!r}, the keyboard said {told_keyboard!r}, kept {walked}, the name {named!r} in the menu "
          f"and {on_lock!r} on the lock, a derivation of the password kept ({'hash' in lock and PASSWORD not in json.dumps(lock)}), "
          f"the immune step said {immune!r}, no assistant again ({not again}); skipped: kept {skipped}, no password ({no_password}); "
          f"in Ajustes: kept {changed}, the name {comp.get('user')!r} (start menu {start_user!r})")
    page.close()


def main():
    os.makedirs(OUT, exist_ok=True)
    state = tempfile.mkdtemp(prefix="helix-h-")
    # H's machine had its first boot already (hito I).
    with open(os.path.join(state, "setup.local.json"), "w", encoding="utf-8") as f:
        json.dump({"done": True}, f)
    server = Server(state).start()
    with sync_playwright() as p:
        browser = p.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        PAGES.append(page)
        page.goto(server.url)
        page.wait_for_selector("#start-button svg")

        # --- H6 the keyboard: Ctrl+Alt+T, Alt+Tab, Super, and Tab with a visible focus.
        page.keyboard.press("Control+Alt+t")
        terminal_open = page.locator("section.window[aria-label='Terminal']").count() == 1
        open_app(page, "Reloj")
        focused = lambda: page.eval_on_selector("section.window.focused", "w => w.getAttribute('aria-label')")
        first = focused()
        page.keyboard.press("Alt+Tab")
        second = focused()
        page.keyboard.press("Alt+Tab")
        third = focused()
        page.keyboard.press("Meta")
        start_open = page.locator("#start").is_visible()
        page.keyboard.press("Escape")
        seen, visible = 0, 0
        page.click("#tray-time")
        for _ in range(25):
            page.keyboard.press("Tab")
            ok = page.evaluate("""() => { const e = document.activeElement;
                if (!e || e === document.body) return null;
                const s = getComputedStyle(e);
                const outline = s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) > 0;
                return outline || s.boxShadow !== 'none'; }""")
            if ok is not None:
                seen += 1
                visible += bool(ok)
        keyboard_ok = terminal_open and first == "Reloj" and second != first and third == first and start_open and seen >= 20 and visible == seen
        h6 = (f"Ctrl+Alt+T opened the Terminal ({terminal_open}); Alt+Tab went {first} -> {second} -> {third}; "
              f"Super opened the start menu ({start_open}); Tab reached {seen} controls, focus visible on {visible}")

        # --- H2 the Terminal: its own commands over the desktop's files and the machine.
        page.keyboard.press("Control+Alt+t")
        outputs = {line: term(page, line) for line in [
            "pwd", "ls", "mkdir prueba", "touch prueba/a.txt", "mv prueba/a.txt prueba/b.txt", "cp prueba/b.txt /Descargas",
            "ls prueba", "ls /Descargas", "find / *.txt", "grep sistema", "cat Ideas.txt", "rm prueba/b.txt", "ls prueba",
            "uname", "uptime", "free", "ps", "bash", "help"]}
        time.sleep(1)  # the desktop writes its files 0.4 s after the last change
        kept = tree(server)
        system = json.loads(urllib.request.urlopen(server.url + "/system").read())
        machine = (outputs["uname"].startswith("núcleo ") and outputs["free"].startswith("total ")) if system.get("available") \
            else ("fuera de un equipo" in outputs["uname"] and "no hay" in outputs["ps"])
        # T1 (docs/ampliacion.md, note of 2026-11-14): with --terminal, serve.py runs one program, the
        # person's shell, by serve_pty.py's only execve; without it, it runs none.
        no_exec = (program_calls("serve.py") == [] and program_calls("serve_files.py") == [] and program_calls("serve_guard.py") == []
                   and sorted(program_calls("serve_pty.py")) == ["os.execve", "os.forkpty"]
                   and server.status("POST", "/pty", {"cols": 80, "rows": 24}) == 404)
        terminal_ok = (outputs["pwd"] == "/Documentos" and "Bienvenida.txt" in outputs["ls"] and outputs["ls prueba"] == ""
                       and "b.txt" in outputs["ls /Descargas"] and "/Documentos/Ideas.txt" in outputs["find / *.txt"]
                       and "sistema inmune" in outputs["grep sistema"] and "LID-DS" in outputs["cat Ideas.txt"]
                       and "b.txt" in kept.get("Descargas", {}) and kept.get("Documentos", {}).get("prueba") == {}
                       and "b.txt" in kept.get("Papelera", {}) and "no existe esa orden" in outputs["bash"]
                       and all(c in outputs["help"] for c in ("ls", "cd", "cat", "mv", "cp", "rm", "find", "grep", "uname", "uptime", "ps", "free"))
                       and machine and no_exec)
        check("H2 the Terminal", terminal_ok,
              f"pwd {outputs['pwd']!r}; mkdir, touch, mv, cp and rm left on the machine Descargas/b.txt, an empty Documentos/prueba and b.txt in the Papelera; "
              f"find, grep and cat read the files; uname {outputs['uname']!r} and free {outputs['free']!r}, as /system says; "
              f"`bash` refused; serve.py runs no program, serve_pty.py only the shell's execve, and without --terminal POST /pty is 404 ({no_exec})")
        page.wait_for_timeout(400)  # the opening animations
        page.screenshot(path=os.path.join(OUT, "terminal.png"))
        close_app(page, "Terminal")

        # --- H3 files: rename, move, copy, a Papelera that puts things back where they were, search.
        files = open_app(page, "Archivos")
        files.locator(".item[title='Bienvenida.txt']").click()
        files.locator("button:has-text('Renombrar')").click()
        files.locator(".ask input").fill("Hola.txt")
        files.locator(".ask button:has-text('Renombrar')").click()
        files.locator(".item[title='Hola.txt']").click()
        files.locator("button:has-text('Copiar…')").click()
        files.locator(".ask select").select_option(label="Descargas")
        files.locator(".ask button:has-text('Copiar')").click()
        files.locator("button:has-text('Nueva carpeta')").click()
        files.locator(".item[title='Ideas.txt']").click()
        files.locator("button:has-text('Mover…')").click()
        files.locator(".ask select").select_option(label="Documentos › Carpeta 1")
        files.locator(".ask button:has-text('Mover')").click()
        files.locator(".item[title='Hola.txt']").click()
        files.locator("button:has-text('Mover a la papelera')").click()
        files.locator(".item[title='Carpeta 1']").click()
        files.locator("button:has-text('Mover a la papelera')").click()
        # Another Hola.txt where the first one was: restoring must not overwrite it.
        files.locator(".side-item:has-text('Descargas')").click()
        files.locator(".item[title='Hola.txt']").click()
        files.locator("button:has-text('Copiar…')").click()
        files.locator(".ask select").select_option(label="Documentos")
        files.locator(".ask button:has-text('Copiar')").click()
        files.locator(".side-item:has-text('Papelera')").click()
        for name in ("Hola.txt", "Carpeta 1"):
            files.locator(f".item[title='{name}']").click()
            files.locator("button:has-text('Restaurar')").click()
        files.locator(".side-item:has-text('Documentos')").click()
        files.locator(".search-files").fill("sistema inmune")
        by_name = files.locator(".item.found").count()
        files.locator(".check input").check()
        by_content = files.locator(".item.found").count()
        page.wait_for_timeout(400)  # the opening animations
        page.screenshot(path=os.path.join(OUT, "files.png"))
        time.sleep(1)
        docs = tree(server).get("Documentos", {})
        files_ok = (set(docs) >= {"Hola.txt", "Hola (2).txt", "Carpeta 1"} and "Ideas.txt" in docs.get("Carpeta 1", {})
                    and "Hola.txt" in tree(server).get("Descargas", {}) and docs["Hola.txt"] == docs["Hola (2).txt"]
                    and "Bienvenida.txt" not in docs and by_name == 0 and by_content >= 1)
        check("H3 files", files_ok,
              f"renamed Bienvenida.txt to Hola.txt, copied it to Descargas, moved Ideas.txt into Carpeta 1, sent both to the Papelera; "
              f"restored, Hola.txt came back as Hola (2).txt beside the other one and Carpeta 1 with Ideas.txt inside: on the machine Documentos = {sorted(docs)}; "
              f"searching «sistema inmune»: {by_name} by name, {by_content} with the content")
        close_app(page, "Archivos")

        # --- H4 and H5: an alarm and a timer go off with the Reloj closed; notifications stay.
        clock = open_app(page, "Reloj")
        now = page.evaluate("() => { const d = new Date(); return [d.getHours(), d.getMinutes(), d.getSeconds()]; }")
        if now[2] > 50:
            time.sleep(11)
            now = page.evaluate("() => { const d = new Date(); return [d.getHours(), d.getMinutes(), d.getSeconds()]; }")
        hhmm = f"{now[0]:02d}:{now[1]:02d}"
        clock.locator("input[type='time']").fill(hhmm)
        clock.locator("input[aria-label='Nombre de la alarma']").fill("prueba de alarma")
        clock.locator("button:has-text('Añadir alarma')").click()
        clock.locator("input[aria-label='Minutos']").fill("0")
        clock.locator("input[aria-label='Segundos']").fill("6")
        clock.locator("input[aria-label='Nombre del temporizador']").fill("té")
        clock.locator("button:has-text('Empezar')").click()
        clock.locator("input[aria-label='Segundos']").fill("25")
        clock.locator("input[aria-label='Nombre del temporizador']").fill("tras reiniciar")
        clock.locator("button:has-text('Empezar')").click()
        page.wait_for_timeout(400)  # the opening animations
        page.screenshot(path=os.path.join(OUT, "clock.png"))
        close_app(page, "Reloj")
        page.wait_for_selector(".toast:has-text('Temporizador · té')", timeout=15000)
        # Kept on the machine, not only shown: that is what H5 asks.
        for _ in range(50):
            if any("té" in n.get("title", "") for n in (server.kept("notifications.local.json") or {}).get("items", [])):
                break
            time.sleep(0.1)
        alarm_rang = page.locator("#center-list, .toast").filter(has_text="prueba de alarma").count() > 0 or \
            any("prueba de alarma" in (n.get("text") or "") for n in (server.kept("notifications.local.json") or {}).get("items", []))
        # Restart the machine's shell server and reload: what is left must still go off.
        server.stop()
        server = Server(state).start()
        page.goto(server.url)
        page.wait_for_selector(".toast:has-text('Temporizador · tras reiniciar')", timeout=40000)
        time.sleep(1)
        kept_clock = server.kept("clock.local.json") or {}
        clock_ok = alarm_rang and [a["time"] for a in kept_clock.get("alarms", [])] == [hhmm] and kept_clock.get("timers") == []
        check("H4 alarms and timers", clock_ok,
              f"an alarm at {hhmm} went off ({alarm_rang}) and a 6 s timer too, with the Reloj closed; a 25 s timer went off after the shell server "
              f"was restarted and the page reloaded; on the machine: alarms {[a['time'] for a in kept_clock.get('alarms', [])]}, timers left {kept_clock.get('timers')}")

        page.click("#tray-bell")
        listed = page.locator("#center-list li").count()
        page.click("#center-read")
        page.check("#center-dnd")
        time.sleep(1)
        page.reload()
        page.wait_for_selector("#start-button svg")
        page.click("#tray-bell")
        after_reload = page.locator("#center-list li").count()
        unread = page.locator("#tray-bell-count").inner_text()
        dnd_kept = page.is_checked("#center-dnd")
        page.wait_for_timeout(400)  # the opening animations
        page.screenshot(path=os.path.join(OUT, "notifications.png"))
        page.locator("#center-list li").first.locator("button:has-text('Borrar')").click()
        time.sleep(1)
        kept_notes = server.kept("notifications.local.json") or {}
        notes_ok = listed >= 3 and after_reload == listed and unread == "" and dnd_kept and kept_notes.get("dnd") is True \
            and len(kept_notes.get("items", [])) == listed - 1 and all(n["read"] for n in kept_notes["items"])
        check("H5 notifications", notes_ok,
              f"{listed} in the centre; after a reload {after_reload}, all read (unread count {unread!r}) and «No molestar» still on ({dnd_kept}); "
              f"one deleted: the machine keeps {len(kept_notes.get('items', []))}")
        page.keyboard.press("Escape")

        # --- H1 the lock: a password in Ajustes, Super+L, the server refusing, the backoff.
        settings = open_app(page, "Ajustes")
        settings.locator(".side-item:has-text('Bloqueo')").click()
        settings.locator("input[aria-label='Contraseña nueva']").fill(PASSWORD)
        settings.locator("button:has-text('Poner contraseña')").click()
        settings.locator("button:has-text('Cambiar')").wait_for(timeout=10000)
        secret = server.kept("lock.local.json") or {}
        page.keyboard.press("Meta+l")
        page.wait_for_selector("#lock-form", state="visible")
        refused = {f"{method} {path}": server.status(method, path, body) for method, path, body in [
            ("GET", "/vfs", None), ("GET", "/processes", None), ("GET", "/system", None), ("GET", "/state", None),
            ("GET", "/composition", None), ("PUT", "/vfs", {"tree": {}}), ("POST", "/power", {"action": "poweroff"})]}
        page.wait_for_timeout(400)  # the opening animations
        page.screenshot(path=os.path.join(OUT, "lock.png"))
        messages = []
        for _ in range(5):
            page.fill("#lock-password", "otra")
            page.press("#lock-password", "Enter")
            page.wait_for_function("() => document.querySelector('#lock-message').textContent !== ''")
            messages.append(page.inner_text("#lock-message"))
            page.evaluate("() => { document.querySelector('#lock-message').textContent = ''; }")
        right_too_soon = server.status("POST", "/unlock", {"password": PASSWORD})
        time.sleep(2.5)
        page.fill("#lock-password", PASSWORD)
        page.press("#lock-password", "Enter")
        page.wait_for_selector("#start-button svg")
        page.wait_for_selector("#lock", state="hidden")
        open_again = server.status("GET", "/vfs")
        lock_ok = ("hash" in secret and PASSWORD not in json.dumps(secret) and all(c == 423 for c in refused.values())
                   and "Espera" in messages[-1] and right_too_soon == 429 and open_again == 200)
        h1 = (f"the machine keeps a salt and a scrypt derivation, not the password; locked with Super+L, the server refused {refused}; "
              f"after 5 wrong ones «{messages[-1]}», and even the right one was refused while waiting ({right_too_soon}); "
              f"after the wait it opened, and the server gives the files again ({open_again})")
        browser.close()

        # The lock after a while without use: its own server, which locks after 6 s here.
        idle_state = tempfile.mkdtemp(prefix="helix-h-idle-")
        with open(os.path.join(idle_state, "setup.local.json"), "w", encoding="utf-8") as f:
            json.dump({"done": True}, f)
        idle = Server(idle_state, idle=6).start()
        idle.status("POST", "/password", {"password": PASSWORD})
        idle.status("POST", "/unlock", {"password": PASSWORD})
        browser = p.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        page.goto(idle.url)
        page.wait_for_selector("#start-button svg")
        page.wait_for_selector("#lock-form", state="visible", timeout=20000)
        idle_refused = idle.status("GET", "/vfs")
        browser.close()
        idle.stop()
        check("H1 the lock", lock_ok and idle_refused == 423,
              h1 + f"; with no use it locked itself, and the server refused the files ({idle_refused})")
        check("H6 the keyboard", keyboard_ok, h6)
        browser = p.chromium.launch(channel="msedge", headless=True)
        first_boot(browser)
        about_update(browser)
        browser.close()
    server.stop()
    print(f"{sum(results)} of {len(results)} passed; screenshots in {OUT}")
    return 0 if all(results) else 1


def run():
    """main, and on any failure a screenshot of what the page showed then (failure.png)."""
    try:
        return main()
    except Exception:
        for page in PAGES:
            try:
                page.screenshot(path=os.path.join(OUT, "failure.png"))
            except Exception:
                pass
        raise


if __name__ == "__main__":
    sys.exit(run())
