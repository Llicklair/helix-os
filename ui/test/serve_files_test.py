"""F1 (docs/ampliacion.md): ui/serve_files.py on a test home, and /files through a real serve.py
(the session's key, Host, Origin, the lock). On Windows and on Linux (as a person without
privileges: the EACCES checks need one).

    python ui/test/serve_files_test.py [-v]
"""

import http.client
import json
import os
import re
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.parse

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
sys.path.insert(0, UI)
import serve_files as sf  # noqa: E402

POSIX = os.name == "posix"
PNG = (b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89"
       b"\x00\x00\x00\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\x00\x05\x00\x01\xff\x89\x99=\x1d\x00\x00\x00\x00IEND\xaeB`\x82")


def can_symlink(where):
    try:
        os.symlink(where, os.path.join(where, ".probe-link"))
        os.unlink(os.path.join(where, ".probe-link"))
        return True
    except (OSError, NotImplementedError):
        return False


class Home(unittest.TestCase):
    """serve_files itself, on a fresh home each test."""

    def setUp(self):
        self.top = tempfile.mkdtemp(prefix="helix-f1-")
        self.home = os.path.join(self.top, "ana")
        os.mkdir(self.home)
        sf.configure(self.home)
        sf.info()  # as the page does first: the usual folders and the trash

    def tearDown(self):
        shutil.rmtree(self.top, ignore_errors=True)

    def at(self, *parts):
        return os.path.join(sf.HOME, *parts)

    def put(self, rel, data=b"hola\n"):
        full = self.at(*rel.split("/"))
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "wb") as f:
            f.write(data)
        return full

    def refused(self, code, error, fn, *args):
        with self.assertRaises(sf.Refused) as r:
            fn(*args)
        self.assertEqual((r.exception.code, r.exception.error), (code, error))

    def os_error(self, number, fn, *args):
        with self.assertRaises(OSError) as r:
            fn(*args)
        self.assertEqual(r.exception.errno, number)

    # --- D8: the USB sticks, at /media/<name> (here a folder of the test in its place)
    @unittest.skipUnless(POSIX, "the sticks' paths are POSIX ones")
    def test_sticks(self):
        media = os.path.join(self.top, "media")
        stick = os.path.join(media, "HELIXFAT")
        os.makedirs(os.path.join(stick, "Fotos"))
        with open(os.path.join(stick, "nota.txt"), "wb") as f:
            f.write(b"hola\n")
        old, sf.MEDIA = sf.MEDIA, media
        try:
            self.assertEqual(sf.sticks(), [{"name": "HELIXFAT", "path": stick}])
            listed = sf.listing(stick)
            self.assertEqual((listed["path"], sorted(e["name"] for e in listed["entries"])), (stick, ["Fotos", "nota.txt"]))
            self.assertEqual(sf.read(stick + "/nota.txt")["text"], "hola\n")
            sf.make_folder(stick + "/Nueva", False)
            self.assertTrue(os.path.isdir(os.path.join(stick, "Nueva")))
            self.put("Documentos/a.txt")
            self.assertEqual(sf.copy("Documentos/a.txt", stick, None)["path"], stick + "/a.txt")
            self.assertIn(stick + "/Fotos", sf.folders(""))
            self.refused(409, "stick trash", sf.trash, stick + "/nota.txt")
            self.refused(409, "place", sf.rename, stick, "otro")
            self.refused(400, "bad path", sf.resolve, stick + "/../x")
            self.refused(404, "ENOENT", sf.resolve, media + "/OTRA/x")
        finally:
            sf.MEDIA = old

    # --- paths
    def test_bad_paths(self):
        for bad in ["/etc/passwd", "../x", "a/../b", "a//b", "./a", "a/.", "a/", "a\0b", "..", "."]:
            self.refused(400, "bad path", sf.resolve, bad)
        self.assertEqual(sf.resolve(""), sf.HOME)
        self.assertEqual(sf.resolve("Documentos/a.txt"), self.at("Documentos", "a.txt"))

    def test_links_out_of_home(self):
        if not can_symlink(sf.HOME):
            self.skipTest("this system makes no links for this user")
        outside = os.path.join(self.top, "outside.txt")
        with open(outside, "w") as f:
            f.write("secret")
        os.symlink(outside, self.at("fuera.txt"))
        os.symlink(self.top, self.at("arriba"))
        os.symlink(self.at("Documentos"), self.at("docs"))
        self.refused(403, "outside", sf.read, "fuera.txt")
        self.refused(403, "outside", sf.listing, "arriba")
        self.refused(403, "outside", sf.read, "arriba/outside.txt")
        self.refused(403, "outside", sf.write, "fuera.txt", "x", "replace", None)
        self.refused(403, "outside", sf.make_folder, "arriba/nueva", False)
        # A link inside the home is followed; and moved as a link, never through it.
        self.put("Documentos/n.txt", b"dentro")
        self.assertEqual(sf.read("docs/n.txt")["text"], "dentro")
        entry = next(e for e in sf.listing("")["entries"] if e["name"] == "fuera.txt")
        self.assertEqual((entry["type"], entry["link"]), ("link", True))
        sf.rename("fuera.txt", "fuera2.txt")
        self.assertTrue(os.path.islink(self.at("fuera2.txt")))
        with open(outside) as f:
            self.assertEqual(f.read(), "secret")

    # --- the usual folders
    def test_places(self):
        names = sorted(os.listdir(sf.HOME))
        for name in ("Escritorio", "Documentos", "Descargas", "Imágenes", "Música", "Vídeos"):
            self.assertIn(name, names)
        with open(self.at(".config", "user-dirs.dirs"), encoding="utf-8") as f:
            dirs = f.read()
        self.assertIn('XDG_DOCUMENTS_DIR="$HOME/Documentos"', dirs)
        self.assertIn('XDG_PICTURES_DIR="$HOME/Imágenes"', dirs)
        self.assertEqual(stat.S_IMODE(os.stat(self.at(".local", "share", "Trash")).st_mode) & 0o077 if POSIX else 0, 0)

    def test_places_from_user_dirs(self):
        other = os.path.join(self.top, "luis")
        os.makedirs(os.path.join(other, ".config"))
        with open(os.path.join(other, ".config", "user-dirs.dirs"), "w", encoding="utf-8", newline="\n") as f:
            f.write('XDG_DOCUMENTS_DIR="$HOME/Papeles"\nXDG_MUSIC_DIR="/etc"\nXDG_DESKTOP_DIR="$HOME/"\n')
        sf.configure(other)
        info = sf.info()
        places = {p["key"]: p["path"] for p in info["places"]}
        self.assertEqual(places["documents"], "Papeles")
        self.assertEqual(places["music"], "Música")        # outside the home: not used
        self.assertEqual(places["desktop"], "Escritorio")  # "$HOME/" is the home itself: not used
        self.assertTrue(os.path.isdir(os.path.join(other, "Papeles")))

    # --- writing and reading
    def test_write_new_replace_free(self):
        r = sf.write("Documentos/nota.txt", "hola\nñandú", "new", None)
        self.assertEqual(r["path"], "Documentos/nota.txt")
        with open(self.at("Documentos", "nota.txt"), "rb") as f:
            self.assertEqual(f.read(), "hola\nñandú".encode())
        self.refused(409, "EEXIST", sf.write, "Documentos/nota.txt", "x", "new", None)
        got = sf.read("Documentos/nota.txt")
        self.assertEqual(got["text"], "hola\nñandú")
        r2 = sf.write("Documentos/nota.txt", "otra", "replace", got["mtime_ns"])
        self.refused(409, "changed", sf.write, "Documentos/nota.txt", "tarde", "replace", got["mtime_ns"])
        self.assertEqual(sf.read("Documentos/nota.txt")["text"], "otra")
        sf.write("Documentos/nota.txt", "sin mirar", "replace", None)
        self.assertNotEqual(r2["mtime_ns"], None)
        r3 = sf.write("Documentos/nota.txt", "libre", "free", None)
        self.assertEqual(r3["path"], "Documentos/nota (2).txt")
        self.assertEqual(sorted(os.listdir(self.at("Documentos"))), ["nota (2).txt", "nota.txt"])  # no temporary left

    def test_write_keeps_mode(self):
        if not POSIX:
            self.skipTest("modes are POSIX")
        full = self.put("Documentos/script.sh", b"echo 1\n")
        os.chmod(full, 0o750)
        sf.write("Documentos/script.sh", "echo 2\n", "replace", None)
        self.assertEqual(stat.S_IMODE(os.stat(full).st_mode), 0o750)

    def test_write_never_half(self):
        full = self.put("Documentos/a.txt", b"antes")
        real_write = os.write
        calls = []

        def failing(fd, data):
            calls.append(len(data))
            if len(calls) == 1:
                return real_write(fd, bytes(data[:3]))
            raise OSError(28, "No space left on device")
        sf.os.write = failing
        try:
            self.os_error(28, sf.write, "Documentos/a.txt", "después, y más", "replace", None)
        finally:
            sf.os.write = real_write
        with open(full, "rb") as f:
            self.assertEqual(f.read(), b"antes")
        self.assertEqual(os.listdir(self.at("Documentos")), ["a.txt"])

    def test_read_kinds(self):
        self.put("Documentos/bin.dat", b"\x00\x01\x02")
        self.put("Documentos/latin.txt", "año".encode("latin-1"))
        self.refused(415, "not text", sf.read, "Documentos/bin.dat")
        self.refused(415, "not text", sf.read, "Documentos/latin.txt")
        self.refused(400, "EISDIR", sf.read, "Documentos")
        self.os_error(2, sf.read, "Documentos/no.txt")
        old = sf.MAX_TEXT
        sf.MAX_TEXT = 4
        try:
            self.put("Documentos/big.txt", b"12345")
            self.refused(413, "EFBIG", sf.read, "Documentos/big.txt")
        finally:
            sf.MAX_TEXT = old

    def test_listing(self):
        self.put("Documentos/a.txt")
        self.put("Imágenes/p.png", PNG)
        self.put(".oculto")
        entries = {e["name"]: e for e in sf.listing("")["entries"]}
        self.assertTrue(entries[".oculto"]["hidden"])
        self.assertEqual(entries["Documentos"]["kind"], "folder")
        self.assertEqual({e["name"]: e["kind"] for e in sf.listing("Imágenes")["entries"]}, {"p.png": "image"})
        doc = sf.listing("Documentos")["entries"][0]
        self.assertEqual((doc["name"], doc["type"], doc["kind"], doc["size"]), ("a.txt", "file", "text", 5))

    def test_permissions_are_the_kernels(self):
        if not POSIX or os.getuid() == 0:
            self.skipTest("needs a person without privileges on POSIX")
        full = self.put("Documentos/cerrado.txt")
        os.chmod(full, 0)
        self.os_error(13, sf.read, "Documentos/cerrado.txt")
        os.chmod(self.at("Documentos"), 0o500)
        try:
            self.os_error(13, sf.make_folder, "Documentos/x", False)
            self.os_error(13, sf.write, "Documentos/nueva.txt", "x", "new", None)
        finally:
            os.chmod(self.at("Documentos"), 0o700)

    # --- folders
    def test_folders_rename_move_copy(self):
        self.assertEqual(sf.make_folder("Documentos/Carpeta 1", False)["path"], "Documentos/Carpeta 1")
        self.os_error(17, sf.make_folder, "Documentos/Carpeta 1", False)
        self.assertEqual(sf.make_folder("Documentos/Carpeta 1", True)["path"], "Documentos/Carpeta 1 (2)")
        self.put("Documentos/a.txt", b"A")
        self.put("Documentos/b.txt", b"B")
        self.refused(409, "EEXIST", sf.rename, "Documentos/a.txt", "b.txt")
        self.refused(400, "bad name", sf.rename, "Documentos/a.txt", "x/y")
        self.refused(409, "place", sf.rename, "Documentos", "Docs")
        sf.rename("Documentos/a.txt", "c.txt")
        sf.move("Documentos/c.txt", "Documentos/Carpeta 1", None)
        self.assertTrue(os.path.isfile(self.at("Documentos", "Carpeta 1", "c.txt")))
        self.refused(400, "into itself", sf.move, "Documentos/Carpeta 1", "Documentos/Carpeta 1", None)
        sf.make_folder("Documentos/Carpeta 1/dentro", False)
        self.refused(400, "into itself", sf.move, "Documentos/Carpeta 1", "Documentos/Carpeta 1/dentro", None)
        self.put("Descargas/c.txt", b"otro")
        self.refused(409, "EEXIST", sf.move, "Documentos/Carpeta 1/c.txt", "Descargas", None)
        made = sf.copy("Documentos/Carpeta 1", "Descargas", None)
        self.assertEqual(made["path"], "Descargas/Carpeta 1")
        self.assertEqual(sf.copy("Documentos/b.txt", "Documentos", None)["path"], "Documentos/b (2).txt")
        with open(self.at("Descargas", "Carpeta 1", "c.txt"), "rb") as f:
            self.assertEqual(f.read(), b"A")
        self.assertIn("Documentos/Carpeta 1/dentro", sf.folders(""))

    def test_find(self):
        self.put("Documentos/Lista de la compra.txt", b"pan\nleche con canela\n")
        self.put(".escondido/canela.txt", b"x")
        names = [r["name"] for r in sf.find("compra", False)["results"]]
        self.assertEqual(names, ["Lista de la compra.txt"])
        found = sf.find("CANELA", True)["results"]
        self.assertEqual([(r["path"], r.get("line")) for r in found], [("Documentos/Lista de la compra.txt", "leche con canela")])

    # --- the trash
    def trashinfo(self, name):
        with open(self.at(".local", "share", "Trash", "info", name + ".trashinfo"), encoding="utf-8") as f:
            return f.read()

    def test_trash_and_restore(self):
        self.put("Documentos/una ñ.txt", b"1")
        r = sf.trash("Documentos/una ñ.txt")
        self.assertEqual(r["name"], "una ñ.txt")
        self.assertFalse(os.path.exists(self.at("Documentos", "una ñ.txt")))
        self.assertTrue(os.path.isfile(self.at(".local", "share", "Trash", "files", "una ñ.txt")))
        text = self.trashinfo("una ñ.txt")
        lines = text.splitlines()
        self.assertEqual(lines[0], "[Trash Info]")
        origin = urllib.parse.quote(os.fsencode(self.at("Documentos", "una ñ.txt")), safe="/")
        self.assertEqual(lines[1], "Path=" + origin)
        self.assertIn("%20", lines[1])
        self.assertIn("%C3%B1", lines[1])
        self.assertRegex(lines[2], r"^DeletionDate=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d$")
        # The same name again: another name in the trash.
        self.put("Documentos/una ñ.txt", b"2")
        self.assertEqual(sf.trash("Documentos/una ñ.txt")["name"], "una ñ (2).txt")
        items = {i["name"]: i for i in sf.trash_list()["items"]}
        self.assertEqual(items["una ñ.txt"]["origin"], "Documentos/una ñ.txt")
        self.assertTrue(items["una ñ.txt"]["inside"])
        # Back, and the second one beside it under a free name.
        self.assertEqual(sf.restore("una ñ.txt")["path"], "Documentos/una ñ.txt")
        self.assertEqual(sf.restore("una ñ (2).txt")["path"], "Documentos/una ñ (2).txt")
        with open(self.at("Documentos", "una ñ (2).txt"), "rb") as f:
            self.assertEqual(f.read(), b"2")
        self.assertEqual(os.listdir(self.at(".local", "share", "Trash", "info")), [])

    def test_restore_remakes_folders(self):
        self.put("Documentos/viaje/fotos/a.txt")
        sf.trash("Documentos/viaje/fotos/a.txt")
        sf.trash("Documentos/viaje")
        self.assertEqual(sf.restore("a.txt")["path"], "Documentos/viaje/fotos/a.txt")

    def test_trash_refusals(self):
        self.refused(409, "place", sf.trash, "Documentos")
        self.refused(409, "place", sf.trash, "")
        self.refused(400, "trash", sf.trash, ".local")
        self.put(".local/share/Trash/files/x.txt")
        self.refused(400, "trash", sf.trash, ".local/share/Trash/files/x.txt")
        # A record from outside the home is listed, and not restored.
        with open(self.at(".local", "share", "Trash", "info", "x.txt.trashinfo"), "w", encoding="utf-8") as f:
            f.write("[Trash Info]\nPath=/etc/x.txt\nDeletionDate=2026-11-14T10:00:00\n")
        items = {i["name"]: i for i in sf.trash_list()["items"]}
        self.assertEqual((items["x.txt"]["origin"], items["x.txt"]["inside"]), (os.path.normpath("/etc/x.txt"), False))
        self.refused(403, "outside", sf.restore, "x.txt")
        self.refused(400, "bad name", sf.restore, "../x.txt")
        self.refused(404, "ENOENT", sf.restore, "no.txt")

    def test_orphans_delete_empty(self):
        self.put(".local/share/Trash/files/huérfano.txt")
        self.assertEqual([i["origin"] for i in sf.trash_list()["items"]], [None])
        self.assertEqual(sf.restore("huérfano.txt")["path"], "Documentos/huérfano.txt")  # as the prototype
        self.put("Documentos/d/e/f.txt")
        self.put("Documentos/g.txt")
        sf.trash("Documentos/d")
        sf.trash("Documentos/g.txt")
        sf.delete("g.txt")
        self.assertEqual([i["name"] for i in sf.trash_list()["items"]], ["d"])
        self.assertEqual(sf.empty()["removed"], 1)
        trash = self.at(".local", "share", "Trash")
        self.assertEqual((os.listdir(os.path.join(trash, "files")), os.listdir(os.path.join(trash, "info"))), ([], []))

    def test_trash_link_not_followed(self):
        if not can_symlink(sf.HOME):
            self.skipTest("this system makes no links for this user")
        outside = os.path.join(self.top, "keep")
        os.mkdir(outside)
        open(os.path.join(outside, "inside.txt"), "w").close()
        os.symlink(outside, self.at("Documentos", "enlace"))
        sf.trash("Documentos/enlace")
        sf.empty()
        self.assertTrue(os.path.isfile(os.path.join(outside, "inside.txt")))

    def test_images(self):
        self.assertEqual(sf.image_type("a.png", PNG), "image/png")
        self.assertIsNone(sf.image_type("a.png", b"GIF89a....."))
        self.assertEqual(sf.image_type("a.svg", b'<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>'), "image/svg+xml")
        self.assertIsNone(sf.image_type("a.txt", b"hola"))


def read_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def wait_up(port):
    """serve.py says it is there before it listens: wait until it does."""
    for _ in range(100):
        try:
            socket.create_connection(("127.0.0.1", port), timeout=1).close()
            return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError("serve.py did not start")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Http(unittest.TestCase):
    """/files through serve.py, as the page reaches it."""

    @classmethod
    def setUpClass(cls):
        cls.top = tempfile.mkdtemp(prefix="helix-f1-http-")
        cls.home = os.path.join(cls.top, "ana")
        cls.state = os.path.join(cls.top, "state")
        os.makedirs(cls.home)
        os.makedirs(cls.state)
        with open(os.path.join(cls.state, "setup.local.json"), "w") as f:
            json.dump({"done": True}, f)
        cls.port = free_port()
        cls.key_file = os.path.join(cls.top, "key.json")
        cls.proc = subprocess.Popen([sys.executable, "-u", os.path.join(UI, "serve.py"), "--state-dir", cls.state, "--port", str(cls.port),
                                     "--home", cls.home, "--key-file", cls.key_file],
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=dict(os.environ, PYTHONIOENCODING="utf-8"))
        cls.said = cls.proc.stdout.readline().decode("utf-8", "replace")
        wait_up(cls.port)
        cls.key = read_json(cls.key_file)["key"]
        cls.bare = None

    @classmethod
    def tearDownClass(cls):
        cls.proc.terminate()
        cls.proc.wait(10)
        cls.proc.stdout.close()
        if cls.bare:
            cls.bare.terminate()
            cls.bare.wait(10)
            cls.bare.stdout.close()
        shutil.rmtree(cls.top, ignore_errors=True)

    def ask(self, method, path, body=None, headers=None, port=None, raw=False):
        c = http.client.HTTPConnection("127.0.0.1", port or self.port, timeout=10)
        h = {"Host": f"127.0.0.1:{port or self.port}", "Cookie": f"helix-key-{self.port}={self.key}"}
        if body is not None:
            h["Content-Type"] = "application/json"
        h.update(headers or {})
        h = {k: v for k, v in h.items() if v is not None}
        c.request(method, path, body=None if body is None else (body if isinstance(body, bytes) else json.dumps(body)), headers=h)
        r = c.getresponse()
        data = r.read()
        c.close()
        if raw:
            return r, data
        return r.status, (json.loads(data) if data and r.getheader("Content-Type", "").startswith("application/json") else data)

    def test_key_file_and_output(self):
        self.assertTrue(self.said.startswith("Hélix shell:"), self.said)
        self.assertNotIn(self.key, self.said)
        if POSIX:
            self.assertEqual(stat.S_IMODE(os.stat(self.key_file).st_mode), 0o600)
        url = read_json(self.key_file)["url"]
        self.assertEqual(url, f"http://127.0.0.1:{self.port}/?key={self.key}")

    def test_enter_with_key(self):
        r, _ = self.ask("GET", f"/?key={self.key}&open=files", headers={"Cookie": None}, raw=True)
        self.assertEqual(r.status, 303)
        self.assertEqual(r.getheader("Location"), "/?open=files")
        self.assertEqual(r.getheader("Set-Cookie"), f"helix-key-{self.port}={self.key}; Path=/; HttpOnly; SameSite=Strict")
        r, data = self.ask("GET", "/?key=wrong", headers={"Cookie": None}, raw=True)
        self.assertEqual((r.status, b"<!doctype html>" in data[:40]), (200, True))

    def test_guard(self):
        self.assertEqual(self.ask("GET", "/files/info")[0], 200)
        self.assertEqual(self.ask("GET", "/files/info", headers={"Cookie": None}), (403, {"error": "key"}))
        self.assertEqual(self.ask("GET", "/files/info", headers={"Cookie": f"helix-key-{self.port}=nope"})[1], {"error": "key"})
        self.assertEqual(self.ask("GET", "/files/info", headers={"Host": "evil.example:80"})[1], {"error": "host"})
        self.assertEqual(self.ask("GET", "/files/info", headers={"Origin": "http://evil.example"})[1], {"error": "origin"})
        self.assertEqual(self.ask("GET", "/files/info", headers={"Sec-Fetch-Site": "cross-site"})[1], {"error": "origin"})
        self.assertEqual(self.ask("POST", "/files/mkdir", b'{"path": "x"}', headers={"Content-Type": "text/plain"})[1],
                         {"error": "content type"})
        same = self.ask("POST", "/files/mkdir", {"path": "Descargas/y"}, headers={"Origin": f"http://127.0.0.1:{self.port}"})
        self.assertEqual(same, (200, {"ok": True, "path": "Descargas/y"}))

    def test_paths_and_errors(self):
        self.ask("GET", "/files/info")
        self.assertEqual(self.ask("GET", "/files/read?path=../x"), (400, {"error": "bad path"}))
        self.assertEqual(self.ask("GET", "/files/read?path=" + urllib.parse.quote("/etc/passwd")), (400, {"error": "bad path"}))
        self.assertEqual(self.ask("GET", "/files/read?path=Documentos/no.txt"), (404, {"error": "ENOENT"}))
        self.assertEqual(self.ask("POST", "/files/mkdir", {"path": "Documentos"}), (409, {"error": "EEXIST"}))
        self.assertEqual(self.ask("POST", "/files/write", {"path": "Documentos/n.txt", "text": "á", "mode": "new"})[0], 200)
        with open(os.path.join(self.home, "Documentos", "n.txt"), "rb") as f:
            self.assertEqual(f.read(), "á".encode())
        self.assertEqual(self.ask("GET", "/files/nothing")[0], 404)
        self.assertEqual(self.ask("POST", "/files/write", b"[1]")[0], 400)

    def test_raw_images(self):
        os.makedirs(os.path.join(self.home, "Imágenes"), exist_ok=True)
        with open(os.path.join(self.home, "Imágenes", "p.png"), "wb") as f:
            f.write(PNG)
        with open(os.path.join(self.home, "Imágenes", "falsa.png"), "wb") as f:
            f.write(b"<html><script>alert(1)</script>")
        r, data = self.ask("GET", "/files/raw?path=" + urllib.parse.quote("Imágenes/p.png"), raw=True)
        self.assertEqual((r.status, r.getheader("Content-Type"), data), (200, "image/png", PNG))
        self.assertEqual(r.getheader("X-Content-Type-Options"), "nosniff")
        self.assertIn("sandbox", r.getheader("Content-Security-Policy"))
        self.assertEqual(self.ask("GET", "/files/raw?path=" + urllib.parse.quote("Imágenes/falsa.png"))[0], 415)

    def test_no_terminal_without_flag(self):
        self.assertEqual(self.ask("POST", "/pty", {"cols": 80, "rows": 24}), (404, {"error": "no terminal here"}))

    def test_without_home(self):
        port = free_port()
        state = tempfile.mkdtemp(prefix="helix-f1-bare-", dir=self.top)
        type(self).bare = subprocess.Popen([sys.executable, "-u", os.path.join(UI, "serve.py"), "--state-dir", state, "--port", str(port)],
                                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.bare.stdout.readline()
        wait_up(port)
        self.assertEqual(self.ask("GET", "/files/info", port=port), (404, {"error": "no real files here"}))
        self.assertFalse(os.path.exists(os.path.join(state, "key.local.json")))

    def test_zz_locked(self):
        """While the desktop is locked, /files answers 423 as everything else (last: it locks)."""
        self.assertEqual(self.ask("POST", "/password", {"password": "clave-1234"})[0], 200)
        self.assertEqual(self.ask("POST", "/lock", {})[0], 200)
        self.assertEqual(self.ask("GET", "/files/info")[0], 423)
        self.assertEqual(self.ask("POST", "/unlock", {"password": "clave-1234"})[0], 200)
        self.assertEqual(self.ask("GET", "/files/info")[0], 200)


if __name__ == "__main__":
    unittest.main()
