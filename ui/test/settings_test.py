"""ampliacion.md, R2 and S2, the host's part: the network's indicator and panel, the volume, the bar's
clock, powering off, «Acerca de» and the Monitor, in a headless Edge (Playwright) against ui/serve.py
with trees of files standing for a Hélix machine (--net-root, --proc-root, --zoneinfo, --home).
Each criterion writes one line, PASS or FAIL, and what it saw. Screenshots go to OUT.

    python ui/test/settings_test.py [OUT]
"""

import datetime
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

from playwright.sync_api import sync_playwright

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from fixtures import MAC, network_tree, proc_tree, tzif, write

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(tempfile.gettempdir(), "helix-settings")
results = []
PAGES = []

# What each state of R2 is called in the tray, and the first stroke of its icon (ui/icons.js).
TRAY = {
    "none": ("Red: sin tarjeta", "M3 6h18v10H3z"),
    "off": ("Red apagada", "M9.5 3h5v4h-5z"),
    "unplugged": ("Red: sin cable", "M7 2v3"),
    "waiting": ("Red: esperando dirección", "M9.5 3h5v4h-5z"),
    "connected": ("Red: conectada (10.0.2.15)", "M9.5 3h5v4h-5z"),
}
SAYS = {
    "none": "Este equipo no tiene tarjeta de red.",
    "off": "La red está apagada: Hélix no manda nada fuera de este equipo.",
    "unplugged": "La red está encendida, pero no hay cable.",
    "waiting": "Hay cable: esperando a que la red le dé una dirección.",
    "connected": "Conectada a la red.",
}


def check(name, ok, detail):
    results.append(ok)
    print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, *args):
        self.args, self.port, self.proc = list(args), free_port(), None
        self.state = tempfile.mkdtemp(prefix="helix-s2-state-")
        with open(os.path.join(self.state, "setup.local.json"), "w", encoding="utf-8") as f:
            json.dump({"done": True}, f)

    def start(self):
        self.proc = subprocess.Popen([sys.executable, os.path.join(UI, "serve.py"), "--state-dir", self.state,
                                      "--port", str(self.port), *self.args],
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

    def get(self, path):
        return json.loads(urllib.request.urlopen(self.url + path, timeout=5).read())


def open_page(browser, server, query=""):
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    PAGES.append(page)
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.goto(server.url + query)
    page.wait_for_selector("#start-button svg")
    return page, errors


def r2(browser):
    """R2.1: the five states, the icon and the panel of each; and the button's proposal."""
    root = tempfile.mkdtemp(prefix="helix-r2-")
    network_tree(root, "none")
    write(root, "/dev/helix/proposals", "")
    server = Server("--net-root", root).start()
    page, errors = open_page(browser, server, "?open=settings:network")
    seen, ok = [], True
    for state in ("none", "off", "unplugged", "waiting", "connected"):
        network_tree(root, state)
        label, first = TRAY[state]
        try:
            page.wait_for_function("([l]) => document.querySelector('#tray-net')?.getAttribute('aria-label') === l",
                                   arg=[label], timeout=9000)
            page.wait_for_function("([s]) => document.querySelector('.net-state')?.dataset.state === s", arg=[state], timeout=9000)
        except Exception:  # noqa: BLE001, S110 — what it showed is told below
            pass
        tray = page.get_attribute("#tray-net", "aria-label")
        drawn = page.eval_on_selector("#tray-net svg path", "p => p.getAttribute('d')")
        said = page.inner_text(".net-state .net-say")
        facts = dict(zip(page.locator(".net-facts dt").all_inner_texts(), page.locator(".net-facts dd").all_inner_texts()))
        good = tray == label and drawn == first and said == SAYS[state]
        if state == "connected":
            good &= facts == {"Tarjeta": f"eth0 · {MAC}", "Cable": "Conectado", "Dirección": "10.0.2.15/24",
                              "Router": "10.0.2.2", "DNS": "10.0.2.3"}
        elif state == "unplugged":
            good &= facts.get("Cable") == "Sin cable" and facts.get("Dirección") == "—"
        elif state == "none":
            good &= not facts
        page.screenshot(path=os.path.join(OUT, f"R2-{state}.png"))
        seen.append(f"{state}: tray {tray!r}, panel {said!r}{', ' + json.dumps(facts, ensure_ascii=False) if state == 'connected' else ''} ({'ok' if good else 'NO'})")
        ok &= good
    check("R2.1 the five states", ok and not errors, "; ".join(seen) + (f"; page errors {errors}" if errors else ""))

    # The button: off, it proposes turning it on; the panel then waits for the person.
    network_tree(root, "off")
    page.wait_for_function("() => document.querySelector('.net-state')?.dataset.state === 'off'", timeout=9000)
    button = page.inner_text(".net-toggle")
    page.click(".net-toggle")
    page.wait_for_function("() => document.querySelector('.net-toggle')?.disabled", timeout=9000)
    with open(os.path.join(root, "dev/helix/proposals"), encoding="utf-8") as f:
        kept = f.read()
    after = page.inner_text(".net-toggle")
    note = page.inner_text(".net-note")
    status = server.get("/network")
    page.screenshot(path=os.path.join(OUT, "R2-proposed.png"))
    proposed = (button == "Encender la red" and kept.startswith("proposal 1 network on pending\n") and after == "Esperando tu aprobación…"
                and "Ctrl+Alt+H" in note and status["pending"] == "on")
    check("R2.1 the button", proposed and not errors,
          f"it said {button!r}; the proposals file got {kept.splitlines()[:1]}; then {after!r}, «{note}»; GET /network pending {status['pending']!r}")
    page.close()
    server.stop()


def s2_sound(browser):
    """The volume's controls, with /sound answered by the test (the host has no sound server)."""
    server = Server().start()
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    PAGES.append(page)
    machine = {"available": True, "volume": 70, "muted": False}
    posted = []

    def sound(route):
        req = route.request
        if req.method == "POST":
            body = json.loads(req.post_data or "{}")
            posted.append((req.url.rsplit("/", 1)[1], body))
            if req.url.endswith("/sound"):
                machine.update(body)
                return route.fulfill(status=200, content_type="application/json", body=json.dumps({"ok": True, **machine}))
            return route.fulfill(status=200, content_type="application/json", body='{"ok": true}')
        return route.fulfill(status=200, content_type="application/json", body=json.dumps(machine))

    page.route("**/sound", sound)
    page.route("**/sound/test", sound)
    page.goto(server.url)
    page.wait_for_selector("#start-button svg")
    page.wait_for_function("() => document.querySelector('#tray-vol')?.getAttribute('aria-label') === 'Volumen: 70 %'", timeout=9000)
    page.click("#tray-vol")
    shown = page.input_value("#sound-panel .volume-bar")
    page.fill("#sound-panel .volume-bar", "50")
    page.wait_for_function("() => document.querySelector('#tray-vol').getAttribute('aria-label') === 'Volumen: 50 %'", timeout=9000)
    page.click("#sound-panel .volume-mute")
    page.wait_for_function("() => document.querySelector('#tray-vol').getAttribute('aria-label').includes('en silencio')", timeout=9000)
    muted_icon = page.eval_on_selector("#tray-vol svg path:nth-child(2)", "p => p.getAttribute('d')")
    page.click("#sound-panel button:has-text('Probar sonido')")
    page.wait_for_timeout(500)
    page.screenshot(path=os.path.join(OUT, "S2-sound.png"))
    ok = (shown == "70" and ("sound", {"volume": 50}) in posted and ("sound", {"muted": True}) in posted
          and ("test", {}) in posted and muted_icon == "M16 9.5l5 5")
    check("S2 the volume in the tray", ok, f"the bar showed {shown}; posted {posted}; muted icon {muted_icon!r}")
    page.close()
    server.stop()

    # Without a sound server (this host): the panel says so, and nothing can be moved.
    server = Server().start()
    page, errors = open_page(browser, server)
    page.click("#tray-vol")
    page.wait_for_function("() => document.querySelector('#sound-panel .volume-bar').disabled", timeout=9000)
    note = page.inner_text("#sound-panel [role=status]")
    check("S2 no sound here", "no tiene sonido" in note and not errors, f"it said «{note}»; page errors {errors}")
    page.close()
    server.stop()


def s2_clock(browser):
    """S2.2's host part: the bar shows the machine's UTC moved by the person's zone, from the zone
    files (a zone written here, always +05:30, as Europe/Madrid), not from the browser's zone."""
    zones = tempfile.mkdtemp(prefix="helix-zoneinfo-")
    os.makedirs(os.path.join(zones, "Europe"), exist_ok=True)
    with open(os.path.join(zones, "Europe", "Madrid"), "wb") as f:
        f.write(tzif(5 * 3600 + 30 * 60, "TST"))
    with open(os.path.join(zones, "UTC"), "wb") as f:
        f.write(tzif(0, "UTC"))
    home = tempfile.mkdtemp(prefix="helix-home-")
    write(home, "/.config/helix/timezone", "Europe/Madrid\n")
    server = Server("--zoneinfo", zones, "--home", home).start()
    told = server.get("/time")
    page, errors = open_page(browser, server, "?open=settings:datetime")
    page.wait_for_selector(".datetime-offset")
    for _ in range(3):  # read the bar and the clock at the same minute
        before = datetime.datetime.now(datetime.timezone.utc)
        bar = page.inner_text("#tray-time")
        after = datetime.datetime.now(datetime.timezone.utc)
        if before.minute == after.minute:
            break
    want = (before + datetime.timedelta(hours=5, minutes=30)).strftime("%H:%M")
    offset = page.inner_text(".datetime-offset")
    # Another zone of the list with no file for it: refused; one with its file: kept in the home.
    req = urllib.request.Request(server.url + "/time", method="POST", headers={"Content-Type": "application/json"},
                                 data=json.dumps({"zone": "Atlantic/Canary"}).encode())
    try:
        refused = urllib.request.urlopen(req, timeout=5).status
    except urllib.error.HTTPError as e:
        refused = e.code
    req = urllib.request.Request(server.url + "/time", method="POST", headers={"Content-Type": "application/json"},
                                 data=json.dumps({"zone": "UTC"}).encode())
    kept_status = urllib.request.urlopen(req, timeout=5).status
    with open(os.path.join(home, ".config/helix/timezone"), encoding="utf-8") as f:
        kept = f.read()
    page.screenshot(path=os.path.join(OUT, "S2-clock.png"))
    ok = (told["offset_s"] == 19800 and told["abbr"] == "TST" and bar == want and offset == "UTC+05:30 (TST)"
          and refused == 400 and kept_status == 200 and kept == "UTC\n" and not errors)
    check("S2.2 the bar's clock (host)", ok,
          f"GET /time said {told['zone']} {told['offset_s']} s ({told['abbr']}); the bar {bar!r}, UTC+05:30 is {want!r}; "
          f"the panel {offset!r}; a zone with no file {refused}; UTC kept in the home ({kept_status}, {kept!r}); page errors {errors}")
    page.close()
    server.stop()


def s2_power(browser):
    """Powering off from the start menu: asked first; cancelled, nothing; confirmed, POST /power."""
    server = Server().start()
    page, errors = open_page(browser, server)
    posted = []
    page.route("**/power", lambda route: (posted.append(json.loads(route.request.post_data)),
                                          route.fulfill(status=200, content_type="application/json", body='{"ok": true}')))
    page.click("#start-button")
    page.click("#start-power")
    items = page.locator("#power-menu .power-item").all_inner_texts()
    page.click("#power-menu [data-power=poweroff]")
    asked = page.inner_text("#dialog h2")
    page.click("#dialog button:has-text('Cancelar')")
    cancelled = list(posted)
    page.click("#start-button")
    page.click("#start-power")
    page.click("#power-menu [data-power=poweroff]")
    page.click("#dialog [data-confirm=poweroff]")
    page.wait_for_function("() => !document.querySelector('#lock').hidden", timeout=9000)
    says = page.inner_text("#lock-time")
    page.screenshot(path=os.path.join(OUT, "S2-power.png"))
    page.close()
    # Off a Hélix machine the server says so (501), and the page tells it.
    page, _ = open_page(browser, server)
    page.click("#start-button")
    page.click("#start-power")
    page.click("#power-menu [data-power=reboot]")
    page.click("#dialog [data-confirm=reboot]")
    page.wait_for_selector(".toast:has-text('fuera de un equipo Hélix')", timeout=9000)
    # L1 adds «Bloquear» (and «Cerrar sesión», in a session of Hélix's own kernel) after them.
    ok = items[:2] == ["Reiniciar", "Apagar"] and set(items[2:]) <= {"Bloquear", "Cerrar sesión"} and asked == "¿Apagar el equipo?" and cancelled == [] and posted == [{"action": "poweroff"}] \
        and says == "Apagando…" and not errors
    check("S2.3 power from the start menu (host)", ok,
          f"the menu {items}; asked «{asked}»; after Cancelar {cancelled}; confirmed {posted}; the screen «{says}»; a 501 told")
    page.close()
    server.stop()


def s2_about(browser):
    """S2.4's host part: «Acerca de» and the Monitor say what a Hélix machine's /proc says."""
    root = tempfile.mkdtemp(prefix="helix-proc-")
    proc_tree(root)
    home = tempfile.mkdtemp(prefix="helix-home-")
    server = Server("--proc-root", root, "--home", home).start()
    system = server.get("/system")
    page, errors = open_page(browser, server, "?open=settings:about")
    page.wait_for_selector(".facts dd.about-cpu")
    facts = dict(zip(page.locator(".facts dt").all_inner_texts(), page.locator(".facts dd").all_inner_texts()))
    # The volume's size as the page writes sizes (system.js's bytes), from what the host says of it.
    total = page.evaluate("""(b) => b >= 1e9 ? `${(b / 1e9).toLocaleString("es-ES", { maximumFractionDigits: 1 })} GB`
        : b >= 1e6 ? `${Math.round(b / 1e6)} MB` : `${Math.round(b / 1e3)} kB`""", shutil.disk_usage(root).total)
    page.screenshot(path=os.path.join(OUT, "S2-about.png"))
    ok = (facts.get("Sistema") == "Hélix" and facts.get("Versión") == "commit 07101b0"
          and facts.get("Procesador") == "Intel(R) Xeon(R) CPU TEST @ 2.00GHz · 1 núcleo"
          and facts.get("Memoria") == "1,1 GB · 537 MB libres" and facts.get("Encendido desde hace") == "1 h 02 min"
          and "Datos (/home)" in facts and (facts.get("Sistema (/)") or "").startswith(total + " · ")
          and system["own"] and [v["path"] for v in system["volumes"]] == ["/", "/home"] and not errors)
    check("S2.4 «Acerca de» (host)", ok, f"{json.dumps(facts, ensure_ascii=False)}; /system volumes {system['volumes']}")
    page.close()
    page, errors = open_page(browser, server, "?open=monitor")
    page.wait_for_selector("table.procs tbody tr")
    time.sleep(1.6)  # the Monitor asks again every 1.5 s
    rows = [r.split("\t") for r in page.locator("table.procs tbody tr").all_inner_texts()]
    by_pid = {r[1]: r for r in rows if len(r) > 3}
    note = page.locator("p:has-text('aún no cuenta')").count()
    page.screenshot(path=os.path.join(OUT, "S2-monitor.png"))
    ok = (by_pid.get("42", [None] * 4)[:4] == ["python3.12", "42", "ana", "en marcha"]
          and by_pid.get("77", [None] * 4)[3] == "parado" and by_pid.get("1", [None] * 3)[2] == "helix" and note == 1 and not errors)
    check("S2.4 the Monitor (host)", ok, f"rows {rows}; the note on CPU time ({note})")
    page.close()
    server.stop()


def no_exec():
    """serve.py and what it imports run no program (hito H's rule, for the new files too)."""
    # The calls themselves, read with ast as hito H's H2 does (desktop_test.py): T1's serve_pty.py,
    # which runs the person's shell with --terminal, is H2's to check, and its name in serve.py's
    # comments is not a call.
    import ast
    bad = {}
    for name in ("serve.py", "serve_network.py", "serve_system.py"):
        with open(os.path.join(UI, name), encoding="utf-8") as f:
            tree = ast.parse(f.read())
        found = []
        for node in ast.walk(tree):
            if (isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute) and isinstance(node.func.value, ast.Name)
                    and node.func.value.id == "os" and re.match(r"(exec|spawn|posix_spawn|fork|system|popen)", node.func.attr)):
                found.append("os." + node.func.attr)
            if isinstance(node, ast.Import):
                found += [a.name for a in node.names if a.name in ("subprocess", "pty", "multiprocessing")]
            if isinstance(node, ast.ImportFrom) and node.module in ("subprocess", "pty", "multiprocessing"):
                found.append(node.module)
        if found:
            bad[name] = found
    check("R2/S2 no program run", not bad, f"found {bad}" if bad else "serve.py, serve_network.py and serve_system.py run none")


def main():
    os.makedirs(OUT, exist_ok=True)
    no_exec()
    with sync_playwright() as p:
        browser = p.chromium.launch(channel="msedge", headless=True)
        r2(browser)
        s2_sound(browser)
        s2_clock(browser)
        s2_power(browser)
        s2_about(browser)
        browser.close()
    print(f"{sum(results)} of {len(results)} passed; screenshots in {OUT}")
    return 0 if all(results) else 1


def run():
    try:
        return main()
    except Exception:
        for page in PAGES:
            try:
                page.screenshot(path=os.path.join(OUT, "failure.png"))
            except Exception:  # noqa: BLE001, S110 — a page already closed
                pass
        raise


if __name__ == "__main__":
    sys.exit(run())
