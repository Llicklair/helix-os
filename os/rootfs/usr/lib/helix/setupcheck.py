#!/usr/bin/env python3
"""helix-setupcheck.service (test image): the first boot's assistant (docs/sistema.md, hito I).
It fills the assistant in the way the page does (the same requests to the shell server), checks
what stays on the machine, and reads what the page shows from what the kiosk session says
(kiosk.py's "page:" lines).

On the first boot (no mark yet):
  I1  the page showed the assistant;
  I5  while learning, the assistant said how long it had left; once learned, what it learned,
      with learn.txt's numbers;
  I2  Spanish chosen: the session started again with that layout, and the key that is `;` in
      English, sent by boot-test.sh through QEMU's monitor when this says it is ready, leaves "ñ"
      in the quick note the machine keeps;
  I3  Europe/Madrid chosen: /etc/localtime is that zone, and the page's clock uses it;
  I4  the name in the start menu and on the lock screen; with the password, the desktop locks,
      the server refuses the rest with 423 and the password opens it; only its derivation kept
      (the password is taken away at the end, so that the next boot starts unlocked);
  I6  a layout or a zone not on the list, and a request that is a link, refused, nothing applied.
On the next boots: I1, straight to the desktop, with the layout and the zone kept.
"""

import json
import os
import re
import subprocess
import time
import urllib.error
import urllib.request

SHELL = "http://127.0.0.1:8090"
MARK = "/var/lib/helix/setupcheck-done"
REQUEST = "/run/helix-ui/setup"
FOCUS_NOTE = "/run/helix-desktop/focus-note"
LOCK_FILE = "/var/lib/helix-ui/lock.local.json"
NAME = "Ana"
ZONE = "Europe/Madrid"


def say(text):
    line = f"HELIX-SETUP-CHECK: {text}"
    print(line, flush=True)
    with open("/dev/console", "w") as console:
        console.write(line + "\n")


def call(method, path, body=None):
    req = urllib.request.Request(SHELL + path, method=method, headers={"Content-Type": "application/json"},
                                 data=None if body is None else json.dumps(body).encode())
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        return e.code, {}


def journal(*units_or_tags):
    args = ["journalctl", "-o", "cat", "--no-pager", "-b"]
    for u in units_or_tags:
        args += ["-t", u] if not u.endswith(".service") else ["-u", u]
    return subprocess.run(args, capture_output=True, text=True).stdout.splitlines()


def pages():
    """What the page showed, report by report (kiosk.py), this boot."""
    out = []
    for line in journal("helix-desktop"):
        if line.startswith("helix-desktop: page: "):
            try:
                out.append(json.loads(line.split("page: ", 1)[1]))
            except ValueError:
                pass
    return out


def sessions():
    return sum(1 for l in journal("helix-desktop") if l.startswith("helix-desktop: session started"))


def wait(what, test, seconds):
    end = time.time() + seconds
    while time.time() < end:
        got = test()
        if got:
            return got
        time.sleep(2)
    say(f"waited {seconds} s for {what}: it did not come")
    return None


def read(path):
    try:
        with open(path) as f:
            return f.read()
    except OSError:
        return ""


def zone_now():
    try:
        return os.readlink("/etc/localtime").split("/zoneinfo/", 1)[1]
    except (OSError, IndexError):
        return "UTC"


def layout_of_session():
    """The XKB layout in the environment of the running cage (the desktop's session)."""
    for pid in os.listdir("/proc"):
        if pid.isdigit() and read(f"/proc/{pid}/comm").strip() == "cage":
            env = open(f"/proc/{pid}/environ", "rb").read().split(b"\0")
            for v in env:
                if v.startswith(b"XKB_DEFAULT_LAYOUT="):
                    return v.split(b"=", 1)[1].decode()
            return "(none: us)"
    return None


def apply(body, before):
    """A choice of the assistant, as the page sends it; then the session starts again."""
    code, data = call("POST", "/setup", body)
    started = wait("the desktop's session to start again", lambda: sessions() > before, 180)
    loaded = wait("the shell to load again", lambda: sum(1 for l in journal("helix-desktop")
                                                       if l.startswith("helix-desktop: shell loaded")) >= sessions(), 180)
    return code == 200 and data.get("applying") is True and bool(started) and bool(loaded)


def note():
    status, v = call("GET", "/vfs")
    return (v.get("tree", {}).get("Documentos", {}).get("Nota rápida.txt") or "") if status == 200 else ""


def first_boot():
    ok = {}
    # I1, I5: what the page showed until now (the kiosk reports every 15 s from the start).
    wait("the immune system to have learned", lambda: os.path.exists("/var/lib/helix/learn.txt"), 900)
    seen = wait("a report of the page after learning", lambda: [p for p in pages() if p.get("immune") and "aprendido" in p["immune"]], 300) or []
    shown = pages()
    ok["I1"] = any(p.get("assistant") for p in shown)
    learning = [p["immune"] for p in shown if p.get("immune") and "Me quedan" in p["immune"]]
    first = read("/var/lib/helix/learn.txt").splitlines()[0] if read("/var/lib/helix/learn.txt") else ""
    m = re.search(r"learned (\d+) traces .*?(\d+) programs", first)
    told = seen[-1]["immune"] if seen else ""
    t = re.search(r"aprendido (\d+) trazas de (\d+) programa", told)
    ok["I5"] = bool(learning) and bool(m) and bool(t) and t.groups() == m.groups()
    say(f"I1 the assistant was on the screen: {ok['I1']} ({len(shown)} reports)")
    say(f"I5 while learning it said: {learning[0] if learning else 'nothing'!r}; once learned: {told!r}; learn.txt: {first!r}: "
        + ("the same numbers" if ok["I5"] else "NOT the same"))
    # I2, I3: the keyboard, then the zone, each applied by the root unit, the session again.
    keyboard = apply({"keyboard": "es", "step": "zone"}, sessions())
    conf = read("/etc/helix/keyboard.conf")
    layout = layout_of_session()
    zoned = apply({"timezone": ZONE, "step": "you"}, sessions())
    # I4: the name and the password, as the page sends them; then done.
    named = call("POST", "/setup", {"name": NAME, "step": "immune"})[0] == 200
    password = "asistente-" + read("/proc/sys/kernel/random/boot_id").strip()[:8]
    set_password = call("POST", "/password", {"password": password})[0] == 200
    finished = call("POST", "/setup", {"done": True})[0] == 200
    after = wait("a report of the page with the assistant done", lambda: [p for p in pages()[-2:] if not p.get("assistant") and p.get("user") == NAME], 120) or [{}]
    page = after[-1]
    # The machine's time in that zone, now and a minute ago (the page's report may be that old).
    clocks = [subprocess.run(["date", "-d", ago, "+%H:%M"], capture_output=True, text=True, env={"TZ": ZONE}).stdout.strip()
              for ago in ("now", "1 minute ago")]
    clock = clocks[0]
    ok["I3"] = zoned and zone_now() == ZONE and page.get("zone") == ZONE and page.get("time") in clocks
    say(f"I3 time zone: applied {zoned}; /etc/localtime {zone_now()}; the page's clock in {page.get('zone')}, "
        f"showing {page.get('time')} (the machine in {ZONE}: {clock})")
    # I2: the key, sent by the host to the quick note.
    open(FOCUS_NOTE, "w").close()
    focused = wait("the quick note to have the keyboard", lambda: any("focused the quick note: true" in l for l in journal("helix-desktop")), 120)
    before_key = note()
    say("ready for the key")  # boot-test.sh sends `semicolon` through QEMU's monitor now
    typed = wait("the key to reach the quick note", lambda: note() != before_key and note(), 120) or ""
    ok["I2"] = keyboard and "XKB_DEFAULT_LAYOUT=es" in conf and layout == "es" and bool(focused) and typed.endswith("ñ")
    say(f"I2 keyboard: applied {keyboard}; keyboard.conf {conf.strip().splitlines()[-1] if conf.strip() else 'none'!r}; "
        f"the session's layout {layout}; the quick note got {typed[-1:]!r} (want 'ñ')")
    # I4: the name on the menu and on the lock; the lock with the password.
    kept = read(LOCK_FILE)
    locked = call("POST", "/lock")[0]
    refused = call("GET", "/system")[0]
    on_lock = wait("the lock screen with the name", lambda: [p for p in pages()[-2:] if p.get("lock") == NAME], 120)
    wrong = call("POST", "/unlock", {"password": "no-es-esa"})[0]
    right = call("POST", "/unlock", {"password": password})[0]
    removed = call("POST", "/password", {"current": password, "password": None})[0]
    derived = password not in kept and '"hash"' in kept
    ok["I4"] = (named and set_password and finished and page.get("user") == NAME and bool(on_lock) and locked == 200
                and refused == 423 and wrong == 403 and right == 200 and removed == 200 and derived)
    say(f"I4 the name {page.get('user')!r} in the start menu, on the lock screen {bool(on_lock)}; locked {locked}, the rest {refused}, "
        f"a wrong password {wrong}, the right one {right}; kept: a derivation, not the password: {derived}")
    # I6: what the root unit refuses, with nothing applied.
    before = (read("/etc/helix/keyboard.conf"), zone_now())
    refusals = []
    for request in ["keyboard=xx\n", "timezone=../../etc/passwd\n", "keyboard=es\nshell=/bin/sh\n"]:
        n = len([l for l in journal("helix-setup.service") if "refused" in l])
        with open(REQUEST + ".new", "w") as f:
            f.write(request)
        os.replace(REQUEST + ".new", REQUEST)
        refusals.append(bool(wait("the root unit to refuse it", lambda: len([l for l in journal("helix-setup.service") if "refused" in l]) > n, 60)))
    n = len([l for l in journal("helix-setup.service") if "refused" in l])
    os.symlink("/etc/shadow", REQUEST)
    refusals.append(bool(wait("the root unit to refuse a link", lambda: len([l for l in journal("helix-setup.service") if "refused" in l]) > n, 60)))
    unchanged = (read("/etc/helix/keyboard.conf"), zone_now()) == before
    ok["I6"] = all(refusals) and unchanged
    say(f"I6 refused: a layout off the list, a zone off the list, a line that is not theirs, a link: {refusals}; nothing applied: {unchanged}")
    with open(MARK, "w") as f:
        f.write("done\n")
    return ok


def later_boot():
    wait("two reports of the page", lambda: len(pages()) >= 2, 600)
    shown = pages()
    assistant = any(p.get("assistant") for p in shown)
    ok = not assistant and zone_now() == ZONE and shown[-1].get("zone") == ZONE and layout_of_session() == "es"
    say(f"I1 again: the assistant {'on the screen' if assistant else 'not shown'}; the zone {zone_now()} (page: {shown[-1].get('zone')}); "
        f"the session's layout {layout_of_session()}")
    return {"I1 again": ok}


def main():
    for _ in range(900):
        if os.path.exists("/run/helix/selftest.done"):
            break
        time.sleep(1)
    ok = first_boot() if not os.path.exists(MARK) else later_boot()
    say(("PASS" if all(ok.values()) else "FAIL") + f" ({', '.join(f'{k} {v}' for k, v in ok.items())})")


if __name__ == "__main__":
    main()
