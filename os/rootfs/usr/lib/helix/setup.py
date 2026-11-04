#!/usr/bin/env python3
"""helix-setup.service (docs/sistema.md, hito I): applies what the first boot's assistant chose.
helix-shell leaves its request in /run/helix-ui/setup: a line `keyboard=LAYOUT`, a line
`timezone=ZONE`, or both, only of the lists of /usr/lib/helix/ui/setup-lists.json (the same
the shell server and the page read). Anything else, or a request that is a link, is refused
whole, and nothing of it is applied. Then the desktop's session starts again, to take them: the
keyboard layout through /etc/helix/keyboard.conf (helix-desktop.service reads it), the time zone
through /etc/localtime. Both are kept in Datos too (hito J), so that every slot boots with them
(helix-settings.service)."""

import json
import os
import subprocess
import sys

REQUEST = "/run/helix-ui/setup"
LISTS = "/usr/lib/helix/ui/setup-lists.json"
KEYBOARD_CONF = "/etc/helix/keyboard.conf"
ZONEINFO = "/usr/share/zoneinfo"
SETTINGS = "/var/lib/helix-data/settings"  # Datos (hito J): the same for both slots


def say(text):
    line = f"HELIX-SETUP: {text}"
    print(line, flush=True)
    with open("/dev/console", "w") as console:
        console.write(line + "\n")


def refuse(why):
    say(f"refused {why}: nothing applied")
    return 1


def replace(path, text):
    with open(path + ".new", "w") as f:
        f.write(text)
    os.replace(path + ".new", path)


def main():
    if os.path.islink(REQUEST):
        os.remove(REQUEST)  # never follow a link the shell's user could have put there
        return refuse("a request that is a link")
    try:
        with open(REQUEST) as f:
            text = f.read(4096)
    except OSError:
        return 0
    os.remove(REQUEST)
    with open(LISTS) as f:
        lists = json.load(f)
    layouts = {k for k, _ in lists["layouts"]}
    zones = {k for k, _ in lists["zones"]}
    asked = {}
    for line in text.splitlines():
        key, sep, value = line.partition("=")
        if not sep or key not in ("keyboard", "timezone") or key in asked:
            return refuse(f"a line that is not one keyboard= or timezone= ({line[:60]!r})")
        asked[key] = value.strip()
    if "keyboard" in asked and asked["keyboard"] not in layouts:
        return refuse(f"a keyboard layout not on the list ({asked['keyboard'][:40]!r})")
    zone = asked.get("timezone")
    if zone is not None and (zone not in zones or not os.path.isfile(os.path.join(ZONEINFO, zone))):
        return refuse(f"a time zone not on the list ({zone[:60]!r})")
    if not asked:
        return 0
    kept = os.path.isdir(SETTINGS)
    if "keyboard" in asked:
        conf = (f"# Hito I: the desktop's keyboard layout, as the first boot's assistant chose it.\n"
                f"XKB_DEFAULT_LAYOUT={asked['keyboard']}\n")
        replace(KEYBOARD_CONF, conf)
        if kept:
            replace(os.path.join(SETTINGS, "keyboard.conf"), conf)
    if zone is not None:
        os.symlink(os.path.join(ZONEINFO, zone), "/etc/localtime.new")
        os.replace("/etc/localtime.new", "/etc/localtime")
        replace("/etc/timezone", zone + "\n")
        if kept:
            replace(os.path.join(SETTINGS, "timezone"), zone + "\n")
    said = ", ".join(f"{'keyboard' if k == 'keyboard' else 'time zone'} {v}" for k, v in asked.items())
    say(f"applied: {said}; the desktop's session starts again")
    subprocess.run(["systemctl", "restart", "helix-desktop.service"], check=False)
    return 0


if __name__ == "__main__":
    sys.exit(main())
