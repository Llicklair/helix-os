"""F1.1 (docs/ampliacion.md): Archivos, Notas and the Papelera over real files, used as a person
would, in a headless Edge (Playwright), against ui/serve.py with an empty test home. It makes a
folder and a note, renames the note, takes it to the trash, brings it back and edits it (also
after the file changed on the disk); opens an image and a file with no program for it; empties
the trash; and checks each time that the disk has what the screen says, .trashinfo included.
Then, what serve.py refuses (F1.3 on this machine) and a page without the session's key.

    python ui/test/files_test.py [OUT]            serve.py on this machine
    python ui/test/files_test.py --linux [OUT]    serve.py in Ubuntu 24.04, as ana (ui/test/linux.py)
"""

import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.parse

from playwright.sync_api import sync_playwright

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
sys.path.insert(0, os.path.join(UI, "test"))
LINUX = "--linux" in sys.argv
ARGS = [a for a in sys.argv[1:] if a != "--linux"]
OUT = ARGS[0] if ARGS else os.path.join(tempfile.gettempdir(), "helix-f1")
PNG = (b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89"
       b"\x00\x00\x00\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\x00\x05\x00\x01\xff\x89\x99=\x1d\x00\x00\x00\x00IEND\xaeB`\x82")
results = []


def check(name, ok, detail):
    results.append(ok)
    print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Local:
    """serve.py on this machine, with a fresh home; the disk read with this machine's calls."""

    def __init__(self):
        self.top = tempfile.mkdtemp(prefix="helix-f1-ui-")
        self.home = os.path.join(self.top, "ana")
        state = os.path.join(self.top, "state")
        os.makedirs(self.home)
        os.makedirs(state)
        with open(os.path.join(state, "setup.local.json"), "w") as f:
            json.dump({"done": True}, f)
        self.port = free_port()
        key_file = os.path.join(self.top, "key.json")
        self.proc = subprocess.Popen([sys.executable, os.path.join(UI, "serve.py"), "--state-dir", state, "--port", str(self.port),
                                      "--home", self.home, "--key-file", key_file], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            try:
                socket.create_connection(("127.0.0.1", self.port), timeout=1).close()
                break
            except OSError:
                time.sleep(0.1)
        with open(key_file, encoding="utf-8") as f:
            self.url = json.load(f)["url"]
        self.base = f"http://127.0.0.1:{self.port}"
        self.absolute_home = os.path.realpath(self.home)

    def full(self, rel):
        return os.path.join(self.home, *rel.split("/")) if rel else self.home

    def listdir(self, rel):
        try:
            return sorted(os.listdir(self.full(rel)))
        except OSError:
            return None

    def read(self, rel):
        try:
            with open(self.full(rel), "rb") as f:
                return f.read()
        except OSError:
            return None

    def put(self, rel, data):
        with open(self.full(rel), "wb") as f:
            f.write(data)

    def stop(self):
        self.proc.terminate()
        self.proc.wait(10)
        shutil.rmtree(self.top, ignore_errors=True)


class InLinux:
    """serve.py in the Ubuntu container, as ana; the disk read inside it."""

    def __init__(self):
        import linux
        self.c = linux.Container(terminal=False).start()
        self.url, self.base, self.absolute_home = self.c.url, self.c.base, linux.HOME

    def listdir(self, rel):
        return self.c.python("import json, os, sys\ntry: print(json.dumps(sorted(os.listdir(sys.argv[1]))))\nexcept OSError: print('null')",
                             self.full(rel))

    def full(self, rel):
        return self.absolute_home + ("/" + rel if rel else "")

    def read(self, rel):
        r = self.c.exec("cat", self.full(rel), check=False)
        return r.stdout.encode("utf-8") if r.returncode == 0 else None

    def put(self, rel, data):
        subprocess.run(["docker", "exec", "-i", "-u", "ana", self.c.name, "sh", "-c", 'cat > "$1"', "sh", self.full(rel)],
                       input=data, check=True)

    def stop(self):
        self.c.stop()


def open_app(page, name):
    page.click("#start-button")
    page.click(f"#start .tile:has-text('{name}')")
    allow = page.locator("#dialog:not([hidden]) .dialog-box button:has-text('Permitir')")
    if allow.count():
        allow.click()
    page.wait_for_selector(f"section.window[aria-label='{name}']")
    return page.locator(f"section.window[aria-label='{name}']")


def shown(win):
    """The names Archivos shows now."""
    return sorted(win.locator(".grid .item").evaluate_all("items => items.map((i) => i.title)"))


def wait_shown(win, want, timeout=8000):
    """Until Archivos shows `want` (a predicate on its names); gives what it shows."""
    end = time.time() + timeout / 1000
    names = shown(win)
    while not want(names) and time.time() < end:
        time.sleep(0.2)
        names = shown(win)
    return names


def main():
    os.makedirs(OUT, exist_ok=True)
    disk = InLinux() if LINUX else Local()
    where = "serve.py in Ubuntu 24.04 as ana" if LINUX else "serve.py on this machine"
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(channel="msedge", headless=True)
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            page.goto(disk.url)
            page.wait_for_selector("#start-button svg")
            redirected = page.url == disk.base + "/"
            files = open_app(page, "Archivos")
            files.locator(".grid .item, .grid p").first.wait_for()
            sides = files.locator(".side-item").all_inner_texts()
            home = disk.listdir("")
            usual = ["Escritorio", "Documentos", "Descargas", "Imágenes", "Música", "Vídeos"]
            dirs = (disk.read(".config/user-dirs.dirs") or b"").decode("utf-8")
            check("F1.1 the usual folders", redirected and [s.strip() for s in sides] == ["Carpeta personal", *usual, "Papelera"]
                  and all(n in (home or []) for n in usual) and 'XDG_DOCUMENTS_DIR="$HOME/Documentos"' in dirs,
                  f"{where}; the key's address became {page.url!r}; the side shows {sides}; the home has {home}")

            # A folder, and a note from Notas.
            files.locator("button:has-text('Nueva carpeta')").click()
            names = wait_shown(files, lambda n: "Carpeta 1" in n)
            folder_ok = "Carpeta 1" in names and disk.listdir("Documentos/Carpeta 1") == []
            files.locator("button:has-text('Nueva nota')").click()
            notes = page.locator("section.window[aria-label='Notas']")
            notes.wait_for()
            notes.locator("input.name").fill("lista.txt")
            notes.locator("textarea.paper").fill("pan\nleche")
            notes.locator("button:has-text('Guardar')").click()
            notes.locator("span[role=status]:has-text('Guardada en')").wait_for()
            saved = disk.read("Documentos/lista.txt")
            page.locator("section.window[aria-label='Notas'] .ctl.close").click()
            names = wait_shown(files, lambda n: "lista.txt" in n)
            check("F1.1 make a folder and a note", folder_ok and saved == b"pan\nleche" and "lista.txt" in names,
                  f"Archivos shows {names}; on the disk Documentos/Carpeta 1 is {disk.listdir('Documentos/Carpeta 1')} and lista.txt is {saved!r}")

            # Rename it.
            files.locator(".item[title='lista.txt']").click()
            files.locator("button:has-text('Renombrar')").click()
            files.locator(".ask input").fill("compra.txt")
            files.locator(".ask button:has-text('Renombrar')").click()
            names = wait_shown(files, lambda n: "compra.txt" in n)
            docs = disk.listdir("Documentos")
            check("F1.1 rename", "compra.txt" in names and "lista.txt" not in names and docs == ["Carpeta 1", "compra.txt"],
                  f"Archivos shows {names}; Documentos on the disk: {docs}")

            # To the trash, and back.
            files.locator(".item[title='compra.txt']").click()
            files.locator("button:has-text('Mover a la papelera')").click()
            names = wait_shown(files, lambda n: "compra.txt" not in n)
            info = (disk.read(".local/share/Trash/info/compra.txt.trashinfo") or b"").decode("utf-8")
            in_trash = disk.read(".local/share/Trash/files/compra.txt")
            origin = urllib.parse.quote((disk.absolute_home + "/Documentos/compra.txt").encode("utf-8"), safe="/") if LINUX \
                else urllib.parse.quote(os.fsencode(os.path.join(disk.absolute_home, "Documentos", "compra.txt")), safe="/")
            lines = info.splitlines()
            info_ok = len(lines) == 3 and lines[0] == "[Trash Info]" and lines[1] == "Path=" + origin \
                and re.fullmatch(r"DeletionDate=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d", lines[2]) is not None
            files.locator(".side-item:has-text('Papelera')").click()
            names_trash = wait_shown(files, lambda n: "compra.txt" in n)
            files.locator(".item[title='compra.txt']").click()
            restore = files.locator("button:has-text('Restaurar')")
            restore_label = files.locator(".files-where").inner_text()
            page.screenshot(path=os.path.join(OUT, "F1-trash.png"))
            restore.click()
            wait_shown(files, lambda n: "compra.txt" not in n)
            back = disk.read("Documentos/compra.txt")
            check("F1.1 to the trash and back", "compra.txt" not in names and in_trash == b"pan\nleche" and info_ok
                  and names_trash == ["compra.txt"] and "Documentos" in restore_label and back == b"pan\nleche"
                  and disk.listdir(".local/share/Trash/info") == [] and disk.listdir(".local/share/Trash/files") == [],
                  f"its .trashinfo said {lines}; the Papelera showed {names_trash}, «{restore_label}»; back in Documentos: {back!r}")

            # Edit it in Notas; then once more after it changed on the disk.
            files.locator(".side-item:has-text('Documentos')").click()
            wait_shown(files, lambda n: "compra.txt" in n)
            files.locator(".item[title='compra.txt']").dblclick()
            notes = page.locator("section.window[aria-label='Notas']")
            paper = notes.locator("textarea.paper")
            page.wait_for_function("() => document.querySelector(\"section.window[aria-label='Notas'] textarea\")?.value === 'pan\\nleche'")
            paper.fill("pan\nleche\nhuevos")
            paper.press("Control+s")
            notes.locator("span[role=status]:has-text('Guardada en')").wait_for()
            edited = disk.read("Documentos/compra.txt")
            time.sleep(1.1)  # another change time
            disk.put("Documentos/compra.txt", b"escrito por otro programa\n")
            paper.fill("pan\nleche\nhuevos\nsal")
            paper.press("Control+s")
            notes.locator("span[role=status]:has-text('cambió en el disco')").wait_for()
            kept_other = disk.read("Documentos/compra.txt")
            notes.locator("button:has-text('Guardar de todos modos')").click()
            notes.locator("span[role=status]:has-text('Guardada en')").wait_for()
            forced = disk.read("Documentos/compra.txt")
            page.screenshot(path=os.path.join(OUT, "F1-notes.png"))
            page.locator("section.window[aria-label='Notas'] .ctl.close").click()
            check("F1.1 edit a note", edited == b"pan\nleche\nhuevos" and kept_other == b"escrito por otro programa\n"
                  and forced == b"pan\nleche\nhuevos\nsal",
                  f"saved {edited!r}; changed on the disk, Notas asked first (the disk kept {kept_other!r}), then wrote {forced!r}")

            # Open by kind: an image in the viewer, and a file with no program for it.
            disk.put("Imágenes/punto.png", PNG)
            disk.put("Descargas/datos.bin", b"\x00\x01\x02\x03")
            files.locator(".side-item:has-text('Imágenes')").click()
            wait_shown(files, lambda n: "punto.png" in n)
            files.locator(".item[title='punto.png']").dblclick()
            viewer = page.locator("section.window[aria-label='Visor de imágenes']")
            viewer.wait_for()
            page.wait_for_function("() => document.querySelector('.viewer-image')?.naturalWidth > 0")
            size = page.evaluate("() => [document.querySelector('.viewer-image').naturalWidth, document.querySelector('.viewer-image').naturalHeight]")
            page.screenshot(path=os.path.join(OUT, "F1-viewer.png"))
            page.locator("section.window[aria-label='Visor de imágenes'] .ctl.close").click()
            files.locator(".side-item:has-text('Descargas')").click()
            wait_shown(files, lambda n: "datos.bin" in n)
            files.locator(".item[title='datos.bin']").dblclick()
            toast = page.locator(".toast:has-text('No hay ningún programa para abrir esto')")
            toast.wait_for(timeout=5000)
            check("F1.1 open by kind", size == [1, 1] and toast.count() == 1,
                  f"punto.png in the viewer, {size[0]}x{size[1]}; datos.bin: «{toast.first.locator('p').inner_text() if toast.count() else ''}»")

            # The screen and the disk, and an emptied trash.
            files.locator(".side-item:has-text('Documentos')").click()
            on_screen = wait_shown(files, lambda n: "compra.txt" in n)
            on_disk = [n for n in disk.listdir("Documentos") if not n.startswith(".")]
            files.locator(".item[title='Carpeta 1']").click()
            files.locator("button:has-text('Mover a la papelera')").click()
            wait_shown(files, lambda n: "Carpeta 1" not in n)
            files.locator(".side-item:has-text('Papelera')").click()
            wait_shown(files, lambda n: "Carpeta 1" in n)
            files.locator("button:has-text('Vaciar la papelera')").click()
            emptied = wait_shown(files, lambda n: not n)
            check("F1.1 the screen is the disk", on_screen == sorted(on_disk) and emptied == []
                  and disk.listdir(".local/share/Trash/files") == [] and disk.listdir(".local/share/Trash/info") == [],
                  f"Documentos shows {on_screen}, the disk has {sorted(on_disk)}; after emptying, the trash folders hold "
                  f"{disk.listdir('.local/share/Trash/files')} and {disk.listdir('.local/share/Trash/info')}")

            # F1.3, what serve.py refuses (here; on Hélix, ui/test/session_check.py).
            codes = page.evaluate("""async () => {
                const get = async (p) => (await fetch('/files/read?path=' + encodeURIComponent(p))).status;
                const post = async (u, b) => (await fetch(u, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b) })).status;
                return { up: await get('../x'), absolute: await get('/etc/passwd'), dots: await get('Documentos/../../x'),
                         write_up: await post('/files/write', { path: '../fuera.txt', text: 'x', mode: 'new' }),
                         restore_up: await post('/files/restore', { name: '../x' }) };
            }""")
            check("F1.3 outside the home, refused by serve.py (here)", all(c == 400 for c in codes.values()), f"{codes}")

            # Another page, without the session's key: no files.
            other = browser.new_context().new_page()
            other.goto(disk.base + "/")
            other.wait_for_selector("#start-button svg")
            status = other.evaluate("async () => (await fetch('/files/info')).status")
            open_app(other, "Archivos")
            said = other.locator("section.window[aria-label='Archivos'] .empty-state h2").inner_text()
            check("F1.1 only the session's page", status == 403 and said == "Sin la llave de la sesión",
                  f"/files/info said {status} to a page without the key, and Archivos «{said}»")
            other.screenshot(path=os.path.join(OUT, "F1-no-key.png"))
            browser.close()
    finally:
        disk.stop()
    print(f"{sum(results)} of {len(results)} passed; screenshots in {OUT}")
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
