#!/usr/bin/env python3
"""Not a test: the host's side of kernel/wakes.sh (development, lost wakeups), standard library only.

  wakes.py <qmp socket> <serial log> <screenshots prefix> [seconds]

Waits until the boot's desktop says its shell loaded, lets it settle, clicks in the quick note
and sends a burst of keys (h, o, l, a, 50 ms apart) with nothing after it; takes the screen at
1, 5 and 15 s after; then moves the pointer, takes it again 3 s later, waits and quits QEMU.
Each thing it does is said with the host's time, and on the serial port the kernel says when
each key reached it and when a program took it. For Z1.3 (docs/ampliacion.md) the boot says what the
quick note keeps when it changes; this says how long after the burst it kept «hola»
("[wakes] Z1.3 ...", judged by kernel/z1.sh).
"""
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp  # noqa: E402
from n13 import click, places, pointer  # noqa: E402


def find(path, text, seconds, also=None):
    """The first line of the log at `path` with `text` (or `also`), waiting `seconds` at most."""
    end = time.time() + seconds
    while time.time() < end:
        try:
            with open(path, "rb") as f:
                for line in f.read().split(b"\n"):
                    if text.encode() in line or also and also.encode() in line:
                        return line.decode("latin-1").strip()
        except OSError:
            pass
        time.sleep(0.5)
    return None


def note_says(path, offset, text):
    """Whether the serial log, from byte `offset` on, says the quick note keeps `text`."""
    try:
        with open(path, "rb") as f:
            f.seek(offset)
            return f'note: "{text}"'.encode() in f.read()
    except OSError:
        return False


def say(t0, what):
    print(f"[wakes] +{time.time() - t0:7.1f} s {what}", flush=True)


def main(qmp, serial, prefix, seconds=3600):
    seconds = float(seconds)
    ready = find(serial, "display: helix-display: ready on", seconds)
    if not ready or "the screen " not in ready:
        print(f"[wakes] helix-display never said it was ready ({ready!r})")
        return 1
    size = tuple(map(int, ready.split("the screen ")[1].split(",")[0].strip().split("x")))
    if not find(serial, "shell loaded: http://127.0.0.1:8090/", seconds):
        print("[wakes] the shell never loaded")
        return 1
    q = Qmp(qmp)
    t0 = time.time()
    say(t0, "the shell loaded; waiting for its start to end (its GET /setup or GET /apps), then 30 s")
    # Z1: the start ends with the assistant's GET /setup (ui/shell.js); GET /apps comes only where
    # the page sees helix-display's control. Whichever first, and 10 minutes at most.
    end = find(serial, "GET /setup ", min(seconds, 600), also="GET /apps ")
    if not end:
        print("[wakes] the shell never asked for /setup or /apps")
    say(t0, f"the shell's start ended ({'GET /apps' if end and 'GET /apps ' in end else 'GET /setup'}); 30 s to settle")
    time.sleep(30)
    q.call("screendump", filename=f"{prefix}-0.ppm")
    at = places(size)
    pointer(q, size, *at["note"])
    click(q)
    say(t0, f"clicked the note at {at['note']}; 8 s")
    time.sleep(8)
    say(t0, "the burst: h o l a")
    for name in ("h", "o", "l", "a"):
        for down in (True, False):
            q.events("kbd0", [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}])
            time.sleep(0.05)
    say(t0, "the burst sent; nothing after it")
    burst = time.time()
    # Z1.3 (docs/ampliacion.md): when the note keeps «hola», as the boot says it
    # ('WAKES <ms> note: "hola"', what the shell server keeps, looked at every quarter of a second).
    after = os.path.getsize(serial)
    kept = None
    for n, at_s in ((1, 2), (2, 5), (3, 10), (4, 20), (5, 40), (6, 60)):
        while time.time() < burst + at_s:
            if kept is None and note_says(serial, after, "hola"):
                kept = time.time() - burst
                say(t0, f"the note keeps «hola», {kept:.1f} s after the burst")
            time.sleep(0.1)
        q.call("screendump", filename=f"{prefix}-{n}.ppm")
        say(t0, f"screen {n}, {at_s} s after the burst")
    if kept is None and note_says(serial, after, "hola"):
        kept = time.time() - burst
    print("[wakes] Z1.3 the note keeps «hola» " + (f"{kept:.1f} s after the burst" if kept is not None else
          "not even 60 s after the burst"), flush=True)
    pointer(q, size, at["note"][0] - 40, at["note"][1] + 30)
    say(t0, "the pointer moved")
    time.sleep(5)
    q.call("screendump", filename=f"{prefix}-7.ppm")
    say(t0, "screen 7, 5 s after the pointer moved; 10 s more")
    time.sleep(10)
    q.call("quit")
    say(t0, "quit")
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
