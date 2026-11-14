#!/usr/bin/env python3
"""A look at Hélix in a browser, for kernel/preview.sh: not a test. Standard library only.

  preview.py <qmp socket> <serial log> [port]

serves, on the port (8080), a page with the machine's screen (a QMP screendump, as PNG, every
moment) and passes the keys typed there to its keyboard (QMP input-send-event). It also shows
the last lines of the serial port. Ctrl+Alt+H, the person's console, has a button of its own:
a browser may keep some keys for itself.
"""
import http.server
import json
import os
import struct
import sys
import threading
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp  # noqa: E402

# The browser's KeyboardEvent.code, as QEMU's qcodes.
CODES = {f"Key{c}": c.lower() for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ"}
CODES.update({f"Digit{d}": d for d in "0123456789"})
CODES.update({
    "Enter": "ret", "Backspace": "backspace", "Tab": "tab", "Space": "spc", "Escape": "esc",
    "ShiftLeft": "shift", "ShiftRight": "shift_r", "ControlLeft": "ctrl", "ControlRight": "ctrl_r",
    "AltLeft": "alt", "AltRight": "alt_r", "ArrowUp": "up", "ArrowDown": "down", "ArrowLeft": "left",
    "ArrowRight": "right", "Home": "home", "End": "end", "PageUp": "pgup", "PageDown": "pgdn",
    "Delete": "delete", "Insert": "insert", "Minus": "minus", "Equal": "equal", "BracketLeft": "bracket_left",
    "BracketRight": "bracket_right", "Backslash": "backslash", "Semicolon": "semicolon", "Quote": "apostrophe",
    "Backquote": "grave_accent", "Comma": "comma", "Period": "dot", "Slash": "slash", "IntlBackslash": "less",
    **{f"F{n}": f"f{n}" for n in range(1, 13)},
})

PAGE = """<!doctype html>
<html lang="es"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Hélix</title>
<style>
:root { --bg: #04070c; --fg: #d0d6e0; --dim: #7a8496; --accent: #3df5c4; }
body { margin: 0; background: var(--bg); color: var(--fg); font: 14px system-ui, sans-serif; }
main { max-width: 1100px; margin: 0 auto; padding: 16px; }
h1 { font-size: 18px; margin: 0 0 8px; color: var(--accent); }
p { color: var(--dim); margin: 4px 0 12px; }
#screen { width: 100%; image-rendering: pixelated; border: 1px solid #1c2533; outline: none; display: block; }
#screen:focus { border-color: var(--accent); }
.bar { display: flex; gap: 8px; margin: 10px 0; flex-wrap: wrap; }
button { background: #0d1520; color: var(--fg); border: 1px solid #2a3648; padding: 6px 12px; border-radius: 6px; cursor: pointer; }
button:hover { border-color: var(--accent); }
pre { background: #070b12; border: 1px solid #1c2533; padding: 8px; height: 180px; overflow: auto; font-size: 12px; color: var(--dim); white-space: pre-wrap; }
</style></head>
<body><main>
<h1>Hélix</h1>
<p>Haz clic en la pantalla y escribe: las teclas y el ratón van a la máquina. Cuentas de prueba:
<b>helix</b> / puerta-helix y <b>ana</b> / puerta-ana. El escritorio, sobre el núcleo de Hélix, tarda en
cargar: WebKit va sin JIT y Mesa sin compilar, como piden las reglas de Hélix.</p>
<img id="screen" tabindex="0" alt="La pantalla de Hélix" src="/screen.png">
<div class="bar">
<button id="person">Consola de la persona (Ctrl+Alt+H)</button>
<button id="ctrlc">Ctrl+C</button>
</div>
<pre id="serial"></pre>
</main>
<script>
const screen = document.getElementById("screen");
function refresh() {
  const next = new Image();
  next.onload = () => { screen.src = next.src; setTimeout(refresh, 400); };
  next.onerror = () => setTimeout(refresh, 1500);
  next.src = "/screen.png?" + Date.now();
}
setTimeout(refresh, 400);
function key(code, down) {
  fetch("/key", { method: "POST", body: JSON.stringify({ code, down }) });
}
screen.addEventListener("keydown", e => { e.preventDefault(); key(e.code, true); });
screen.addEventListener("keyup", e => { e.preventDefault(); key(e.code, false); });
screen.addEventListener("click", () => screen.focus());
// The mouse, as QEMU's tablet: where it is, from 0 to 1 of the screen, and its buttons.
function mouse(e, down) {
  const r = screen.getBoundingClientRect();
  const x = (e.clientX - r.left) / r.width, y = (e.clientY - r.top) / r.height;
  fetch("/mouse", { method: "POST", body: JSON.stringify({ x, y, button: e.button, down }) });
}
let moved = 0;
screen.addEventListener("mousemove", e => { const now = Date.now(); if (now - moved > 60) { moved = now; mouse(e, null); } });
screen.addEventListener("mousedown", e => { e.preventDefault(); screen.focus(); mouse(e, true); });
screen.addEventListener("mouseup", e => { e.preventDefault(); mouse(e, false); });
screen.addEventListener("contextmenu", e => e.preventDefault());
screen.addEventListener("wheel", e => { e.preventDefault(); fetch("/mouse", { method: "POST", body: JSON.stringify({ wheel: e.deltaY > 0 ? "wheel-down" : "wheel-up" }) }); }, { passive: false });
function combo(codes) {
  fetch("/combo", { method: "POST", body: JSON.stringify({ codes }) });
  screen.focus();
}
document.getElementById("person").onclick = () => combo(["ControlLeft", "AltLeft", "KeyH"]);
document.getElementById("ctrlc").onclick = () => combo(["ControlLeft", "KeyC"]);
async function serial() {
  try {
    const r = await fetch("/serial");
    const box = document.getElementById("serial");
    const end = box.scrollTop + box.clientHeight >= box.scrollHeight - 4;
    box.textContent = await r.text();
    if (end) box.scrollTop = box.scrollHeight;
  } catch (e) {}
  setTimeout(serial, 2000);
}
serial();
</script>
</body></html>
"""


def png(ppm):
    """A P6 PPM (QEMU's screendump) as a PNG."""
    fields, at = [], 0
    while len(fields) < 4:
        while ppm[at:at + 1].isspace():
            at += 1
        end = at
        while not ppm[end:end + 1].isspace():
            end += 1
        fields.append(ppm[at:end])
        at = end
    w, h, pixels = int(fields[1]), int(fields[2]), ppm[at + 1:]
    rows = b"".join(b"\0" + pixels[y * w * 3:(y + 1) * w * 3] for y in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 1)) + chunk(b"IEND", b""))


class Machine:
    def __init__(self, qmp, serial):
        self.q = Qmp(qmp)
        self.serial = serial
        self.lock = threading.Lock()

    def screen(self):
        with self.lock:
            self.q.call("screendump", filename="/tmp/preview.ppm")
            data = open("/tmp/preview.ppm", "rb").read()
        return png(data)

    def key(self, code, down):
        name = CODES.get(code)
        if not name:
            return
        with self.lock:
            self.q.events("kbd0", [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}])

    def mouse(self, body):
        events = []
        if "x" in body and "y" in body:
            x = max(0, min(32767, int(float(body["x"]) * 32767)))
            y = max(0, min(32767, int(float(body["y"]) * 32767)))
            events += [{"type": "abs", "data": {"axis": "x", "value": x}}, {"type": "abs", "data": {"axis": "y", "value": y}}]
        if body.get("down") is not None:
            name = {0: "left", 1: "middle", 2: "right"}.get(body.get("button"), "left")
            events.append({"type": "btn", "data": {"down": bool(body["down"]), "button": name}})
        if body.get("wheel"):
            for down in (True, False):
                events.append({"type": "btn", "data": {"down": down, "button": body["wheel"]}})
        if events:
            with self.lock:
                self.q.events("tab0", events)

    def combo(self, codes):
        for down in (True, False):
            for code in codes if down else reversed(codes):
                self.key(code, down)

    def tail(self):
        try:
            data = open(self.serial, "rb").read()[-12000:]
        except OSError:
            return b""
        return b"\n".join(line.rstrip(b"\r") for line in data.split(b"\n")[-60:])


def serve(machine, port):
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def answer(self, body, kind):
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            path = self.path.split("?")[0]
            if path == "/":
                self.answer(PAGE.encode(), "text/html; charset=utf-8")
            elif path == "/screen.png":
                self.answer(machine.screen(), "image/png")
            elif path == "/serial":
                self.answer(machine.tail(), "text/plain; charset=latin-1")
            else:
                self.send_error(404)

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
            if self.path == "/key":
                machine.key(body.get("code", ""), bool(body.get("down")))
            elif self.path == "/combo":
                machine.combo(body.get("codes", []))
            elif self.path == "/mouse":
                machine.mouse(body)
            self.answer(b"ok", "text/plain")

    server = http.server.ThreadingHTTPServer(("0.0.0.0", port), Handler)
    print(f"[preview] open http://localhost:{port} in a browser", flush=True)
    server.serve_forever()


def main():
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    serve(Machine(sys.argv[1], sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 8080)
    return 0


if __name__ == "__main__":
    sys.exit(main())
