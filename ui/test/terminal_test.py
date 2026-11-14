"""T1.1 and T1.2 (docs/ampliacion.md): the Terminal over a real shell. ui/serve.py runs in an
Ubuntu 24.04 container as `ana`, whose shell is BusyBox's sh, as on Hélix (ui/test/linux.py);
a headless Edge on this machine uses the desktop as a person would. What the screen shows is
read from the emulator (the text and the style of each cell) and from the page (the color each
piece is drawn with).

    python ui/test/terminal_test.py [OUT]
"""

import os
import re
import sys
import tempfile
import time

from playwright.sync_api import sync_playwright

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
sys.path.insert(0, os.path.join(UI, "test"))
import linux  # noqa: E402

OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(tempfile.gettempdir(), "helix-t1")
results = []
TRUECOLOR = 0x1000000
BOLD = 1


def check(name, ok, detail):
    results.append(ok)
    print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)


class Screen:
    """The Terminal of a page: what its active tab shows, and the keys."""

    def __init__(self, page):
        self.page = page

    def text(self):
        return self.page.evaluate("() => document.querySelector('.vt:not([hidden])').vt.screenText()")

    def state(self):
        return self.page.evaluate("""() => { const t = document.querySelector('.vt:not([hidden])').vt;
            return { alt: t.altScreen, cols: t.cols, rows: t.rows, x: t.x, y: t.y, title: t.title }; }""")

    def wait(self, pred, timeout=20, what="the screen"):
        end = time.time() + timeout
        while time.time() < end:
            text = self.text()
            if pred(text):
                return text
            time.sleep(0.2)
        raise AssertionError(f"timed out waiting for {what}; the screen:\n{self.text()}")

    def prompt(self, timeout=20):
        """Until the last non-empty line is the shell's prompt."""
        return self.wait(lambda t: [l for l in t.split("\n") if l.strip()][-1:] and [l for l in t.split("\n") if l.strip()][-1].rstrip().endswith("$"),
                         timeout, "the prompt")

    def run(self, line, timeout=20):
        """Types a line and Enter; waits for the prompt again; gives what the screen shows."""
        self.page.keyboard.type(line)
        self.page.keyboard.press("Enter")
        time.sleep(0.3)
        return self.prompt(timeout)

    def cells(self, word):
        """The cells of the last `word` on the screen, what a program wrote after the line that
        asked for it (the model): [{ch, fg, bg, flags}]."""
        return self.page.evaluate("""(word) => { const t = document.querySelector('.vt:not([hidden])').vt;
            for (const line of [...t.lines].reverse()) { const s = line.chars.join(''); const i = s.indexOf(word);
              if (i >= 0) return line.attrs.slice(i, i + word.length).map((a, k) => ({ ch: line.chars[i + k], ...t.styles[a] })); }
            return null; }""", word)

    def drawn(self, word):
        """How the page draws `word`: the color and background of the piece that has it."""
        return self.page.evaluate("""(word) => { const root = document.querySelector('.vt:not([hidden])');
            const spans = [...root.querySelectorAll('.vt-row span')].filter((s) => s.textContent.includes(word));
            const node = spans.length ? spans[0] : [...root.querySelectorAll('.vt-row')].find((r) => r.textContent.includes(word));
            if (!node) return null; const cs = getComputedStyle(node);
            return { color: cs.color, background: cs.backgroundColor, weight: cs.fontWeight, text: node.textContent }; }""", word)

    def var(self, name):
        """A color of the theme, as the page computes it (rgb(...))."""
        return self.page.evaluate("""(name) => { const p = document.createElement('span'); const root = document.querySelector('.vt:not([hidden])');
            p.style.color = `var(${name})`; root.append(p); const c = getComputedStyle(p).color; p.remove(); return c; }""", name)


def open_terminal(page):
    page.keyboard.press("Control+Alt+t")
    page.wait_for_selector("section.window[aria-label='Terminal'] .vt:not([hidden])")
    screen = Screen(page)
    screen.prompt()
    page.locator("section.window[aria-label='Terminal'] .vt:not([hidden]) .vt-rows").click()
    return screen


def main():
    os.makedirs(OUT, exist_ok=True)
    c = linux.Container(terminal=True, home=True).start()
    try:
        with sync_playwright() as p:
            # JITLESS=1: the page without a JIT, as Hélix's WebKit runs it (V8's --jitless, not JSC's)
            browser = p.chromium.launch(channel="msedge", headless=True, args=["--js-flags=--jitless"] if os.environ.get("JITLESS") else [])
            context = browser.new_context(viewport={"width": 1280, "height": 800})
            page = context.new_page()
            page.goto(c.url)
            page.wait_for_selector("#start-button svg")
            s = open_terminal(page)

            # --- T1.1 orders: ls --color, echo and printf with colors.
            st = s.state()
            size = s.run("stty size")
            ident = s.run("id")
            s.run("mkdir -p carpeta && printf '#!/bin/sh\\necho hecho\\n' > programa.sh && chmod +x programa.sh && touch nota.txt")
            listing = s.run("ls --color")
            folder, program, note = s.cells("carpeta"), s.cells("programa.sh"), s.cells("nota.txt")
            drawn_folder, drawn_program = s.drawn("carpeta"), s.drawn("programa.sh")
            blue, green = s.var("--vt-12"), s.var("--vt-10")
            ls_ok = (folder and all(x["fg"] == 4 and x["flags"] & BOLD for x in folder) and program and all(x["fg"] == 2 and x["flags"] & BOLD for x in program)
                     and note and all(x["fg"] == -1 for x in note) and drawn_folder["color"] == blue and drawn_program["color"] == green)
            s.run("echo hola mundo")
            s.run(r"printf '\033[31mrojo\033[0m \033[1;32mverde\033[0m \033[38;5;208mnaranja\033[0m \033[38;2;10;20;30mrgb24\033[0m \033[44mfondo\033[0m\n'")
            red, verde, orange, rgb, fondo = (s.cells(w) for w in ("rojo", "verde", "naranja", "rgb24", "fondo"))
            d_red, d_orange, d_rgb, d_fondo = (s.drawn(w) for w in ("rojo", "naranja", "rgb24", "fondo"))
            colors_ok = (red[0]["fg"] == 1 and verde[0]["fg"] == 2 and verde[0]["flags"] & BOLD and orange[0]["fg"] == 208
                         and rgb[0]["fg"] == TRUECOLOR + 0x0a141e and fondo[0]["bg"] == 4 and fondo[0]["fg"] == -1
                         and d_red["color"] == s.var("--vt-1") and d_orange["color"] == "rgb(255, 135, 0)" and d_rgb["color"] == "rgb(10, 20, 30)"
                         and d_fondo["background"] == s.var("--vt-4") and "hola mundo" in s.text())
            page.screenshot(path=os.path.join(OUT, "T1-colors.png"))
            check("T1.1 orders", ls_ok and colors_ok and "uid=1001(ana)" in ident and f"{st['rows']} {st['cols']}" in size,
                  f"ls --color: carpeta {folder and (folder[0]['fg'], folder[0]['flags'])} drawn {drawn_folder and drawn_folder['color']} (bright blue {blue}), "
                  f"programa.sh {program and (program[0]['fg'], program[0]['flags'])} drawn {drawn_program and drawn_program['color']}, nota.txt default; "
                  f"printf: rojo fg {red[0]['fg']} ({d_red['color']}), verde {verde[0]['fg']}+bold, naranja {orange[0]['fg']} ({d_orange['color']}), "
                  f"rgb24 {hex(rgb[0]['fg'] - TRUECOLOR) if rgb[0]['fg'] >= TRUECOLOR else rgb[0]['fg']} ({d_rgb['color']}), fondo bg {fondo[0]['bg']} ({d_fondo['background']}); "
                  f"stty size said {size.strip().splitlines()[-2] if len(size.strip().splitlines()) > 1 else size!r} for a grid of {st['rows']}x{st['cols']}; id: uid=1001(ana) {'yes' if 'uid=1001(ana)' in ident else 'no'}")

            # --- T1.2 full-screen programs: BusyBox's vi, and top.
            page.keyboard.type("busybox vi escrito.txt")
            page.keyboard.press("Enter")
            s.wait(lambda t: t.count("~") >= 5, what="vi")
            in_alt = s.state()["alt"]
            page.keyboard.type("i")
            page.keyboard.type("hola desde vi, con ñ")
            page.keyboard.press("Enter")
            page.keyboard.type("segunda línea")
            page.keyboard.press("Escape")
            time.sleep(0.3)
            page.screenshot(path=os.path.join(OUT, "T1-vi.png"))
            page.keyboard.type(":wq")
            page.keyboard.press("Enter")
            s.prompt()
            back_from_vi = not s.state()["alt"]
            written = c.exec("cat", f"{linux.HOME}/escrito.txt", check=False).stdout
            page.keyboard.type("busybox top")
            page.keyboard.press("Enter")
            top = s.wait(lambda t: "PID" in t and "Mem:" in t, what="top")
            page.screenshot(path=os.path.join(OUT, "T1-top.png"))
            page.keyboard.press("q")
            after_top = s.prompt(10)
            check("T1.2 full-screen programs", in_alt and back_from_vi and written == "hola desde vi, con ñ\nsegunda línea\n" and "PID" in top,
                  f"vi used the alternate screen ({in_alt}) and left it ({back_from_vi}); the file has {written!r}; "
                  f"top drew {len(top.splitlines())} lines with PID and Mem:, and q went back to the prompt")

            # --- Tabs, paste, copy, and a page loaded again.
            s.run("echo pestaña uno")
            page.keyboard.press("Control+Shift+t")
            page.wait_for_function("() => document.querySelectorAll('.vt-tab').length === 2")
            s.prompt()
            s.run("echo pestaña dos")
            tab2 = s.text()
            page.keyboard.press("Control+PageUp")
            time.sleep(0.3)
            tab1 = s.text()
            page.evaluate("""() => { const dt = new DataTransfer(); dt.setData('text/plain', 'echo pegado\\n');
                document.querySelector('.vt:not([hidden]) .vt-input').dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })); }""")
            pasted = s.wait(lambda t: "\npegado" in t, what="the paste")
            row = page.evaluate("""() => { const t = document.querySelector('.vt:not([hidden])').vt;
                return t.lines.findIndex((l) => l.chars.join('').startsWith('pegado')); }""")
            box = page.locator(".vt:not([hidden]) .vt-rows").bounding_box()
            cw, ch = page.evaluate("() => { const v = document.querySelector('.vt:not([hidden])').view; return [v.cw, v.ch]; }")
            page.mouse.dblclick(box["x"] + 2 * cw + 2, box["y"] + row * ch + ch / 2)
            page.keyboard.press("Control+Shift+c")
            time.sleep(0.2)
            copied = page.evaluate("() => document.querySelector('.vt:not([hidden])').view.copied")
            check("T1 tabs, copy and paste", "pestaña dos" in tab2 and "pestaña uno" not in tab2 and "pestaña dos" not in tab1 and "pestaña uno" in tab1
                  and copied == "pegado",
                  f"a second tab ran its own shell; Ctrl+PageUp went back to the first; a paste ran «echo pegado»; a double click and Ctrl+Shift+C copied {copied!r}")

            page.reload()
            page.wait_for_selector("#start-button svg")
            page.keyboard.press("Control+Alt+t")
            page.wait_for_function("() => document.querySelectorAll('.vt-tab').length === 2")
            s.wait(lambda t: "pegado" in t or "pestaña dos" in t, what="the sessions again")
            tabs_again = page.locator(".vt-tab").count()
            again = s.text()
            s.run("echo sigo aquí")
            page.screenshot(path=os.path.join(OUT, "T1-again.png"))
            check("T1 back to the sessions after a reload", tabs_again == 2 and ("pegado" in again or "pestaña dos" in again),
                  f"{tabs_again} tabs came back, with what they showed")

            # Closing the window ends its shells.
            shells = lambda: c.exec("ps", "-u", "ana", "-o", "comm=", check=False).stdout.split().count("sh")
            had = shells()
            page.locator("section.window[aria-label='Terminal'] .ctl.close").click()
            end = time.time() + 10
            while time.time() < end and shells():
                time.sleep(0.3)
            left = shells()
            check("T1 closing the window ends its shells", had >= 2 and left == 0, f"{had} shells of ana before closing the window, {left} after")

            # Many lines: the time the page takes with them.
            s = open_terminal(page)
            t0 = time.time()
            s.page.keyboard.type("seq 1 20000")
            s.page.keyboard.press("Enter")
            s.wait(lambda t: re.search(r"^20000$", t, re.M) is not None, 60, "seq")
            took = time.time() - t0
            check("T1 a lot of output", True, f"seq 1 20000 drawn in {took:.1f} s ({'Edge without a JIT (V8 --jitless)' if os.environ.get('JITLESS') else 'Edge with its JIT'}, on this machine: not Hélix)")
            browser.close()
    finally:
        log = c.exec("cat", "/tmp/state/serve.log", check=False).stdout
        if any(not r for r in results):
            print("serve.log:", log[-2000:])
        c.stop()
    print(f"{sum(results)} of {len(results)} passed; screenshots in {OUT}")
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
