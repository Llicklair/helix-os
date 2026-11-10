#!/usr/bin/env python3
"""helix-update-report.service (docs/sistema.md, hito J): on every boot, which version of Hélix
runs, from which slot, and how the last update went, on the serial console and in
/run/helix-update/status.json (the shell's /system, «Acerca de este equipo»).

helix-update leaves what it was asked in Datos (update.json); the slots' UKIs on the EFI system
partition (/EFI/Linux, hito K) tell the rest, as systemd-boot counts them: one with tries left
(helix-a+2-1.efi) is being tried, and one with none (helix-a+0-3.efi) did not come up in them.
Hito M: every boot counts, so a version's entry always has a counter; which version came up well
in each slot is in Datos (boot-good/A, boot-good/B, from helix-boot-good), and a version the
rescue wrote says so in the EFI system partition (/EFI/helix/rescue.json)."""

import glob
import json
import os
import re
import subprocess
import time

ESP = "/efi"
STATE = "/var/lib/helix-data/update.json"
GOOD = "/var/lib/helix-data/boot-good"
RESCUE = os.path.join(ESP, "EFI", "helix", "rescue.json")
OUT = "/run/helix-update/status.json"
ENTRY = re.compile(r"^helix-([ab])(?:\+(\d+)(?:-(\d+))?)?\.efi$")


def say(text):
    line = f"HELIX-UPDATE: {text}"
    print(line, flush=True)
    try:
        with open("/dev/console", "w") as console:
            console.write(line + "\n")
    except OSError:
        pass


def read(path, default=""):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return default


def slot_partition():
    """The running slot's partition: the root is its dm-verity device, the partition is under it,
    from sysfs (hito L; /usr/lib/helix/slot.sh is the same for the shell programs)."""
    root = subprocess.run(["findmnt", "-no", "SOURCE", "/"], capture_output=True, text=True).stdout.strip()
    if not root.startswith(("/dev/mapper/", "/dev/dm-")):
        return root
    for d in sorted(glob.glob("/sys/block/dm-*")):
        if read(os.path.join(d, "dm", "name")) == os.path.basename(root) or "/dev/" + os.path.basename(d) == root:
            under = sorted(os.listdir(os.path.join(d, "slaves")))
            if under:
                return "/dev/" + under[0]
    return ""


def running_slot():
    """The root's partition label: the UKI names no root (the initrd finds it, hito K)."""
    root = slot_partition()
    label = subprocess.run(["blkid", "-o", "value", "-s", "PARTLABEL", root],
                           capture_output=True, text=True).stdout.strip() if root else ""
    return {"helix-a": "A", "helix-b": "B"}.get(label, "?")


def entries():
    """slot -> (file, tries left or None, tries done or None), from the ESP (its automount)."""
    out = {}
    try:
        names = sorted(os.listdir(os.path.join(ESP, "EFI", "Linux")))
    except OSError:
        return out
    for name in names:
        m = ENTRY.match(name)
        if m:
            left = int(m.group(2)) if m.group(2) is not None else None
            done = int(m.group(3) or 0) if left is not None else None
            out[m.group(1).upper()] = (name, left, done)
    return out


def when(t):
    return time.strftime("%d/%m/%Y %H:%M", time.localtime(t))


def came_up_well(slot):
    """The version that last came up well in that slot (helix-boot-good), or None."""
    words = read(os.path.join(GOOD, slot)).split()
    return int(words[0]) if words and words[0].isdigit() else None


def main():
    version = int(read("/etc/helix/version", "0") or 0)
    slot = running_slot()
    found = entries()
    try:
        asked = json.loads(read(STATE, "null"))
    except ValueError:
        asked = None
    try:
        rescued = json.loads(read(RESCUE, "null"))
    except ValueError:
        rescued = None
    update = {"state": "none", "text": "Sin actualizaciones todavía: es la versión con la que se instaló."}
    name, left, done = found.get(slot, (None, None, None))
    good_here = came_up_well(slot) == version
    if (rescued and rescued.get("version") == version and rescued.get("slot") == slot
            and rescued.get("time", 0) >= (asked or {}).get("time", 0)):
        # Hito M: the rescue wrote this version, from an update disk.
        how = "Arrancó bien." if good_here else f"Comprobando que arranca bien (intento {done} de {(done or 0) + (left or 0)})."
        update = {"state": "rescued", "text": f"La versión {version} la escribió el rescate el {when(rescued['time'])}, "
                                              f"desde un disco de actualización. {how}",
                  "from": None, "to": version, "to_slot": slot, "entry": name}
        say(f"version {version} runs from slot {slot}: the rescue wrote it from {rescued.get('disk', 'an update disk')}; "
            + ("it came up well" if good_here else f"checking that it comes up well (try {done} of {(done or 0) + (left or 0)}, entry {name})"))
    elif asked:
        to, frm, to_slot = asked.get("to"), asked.get("from"), asked.get("to_slot")
        name, left, done = found.get(to_slot, (None, None, None))
        if version == to and slot == to_slot:
            if good_here:
                update = {"state": "good", "text": f"Actualizado de la versión {frm} a la {to} el {when(asked['time'])}. Arrancó bien."}
                say(f"version {to} runs from slot {slot}: updated from {frm}; it came up well (entry {name})")
            else:
                update = {"state": "trying", "text": f"Actualizado de la versión {frm} a la {to} el {when(asked['time'])}. "
                                                     f"Comprobando que arranca bien (intento {done} de {(done or 0) + (left or 0)})."}
                say(f"version {to} runs from slot {slot}: updated from {frm}; checking that it comes up well "
                    f"(try {done} of {(done or 0) + (left or 0)}, entry {name})")
        elif version < (to or 0) and left == 0:
            if came_up_well(to_slot) == to:
                # Hito M: it came up well before, and has stopped booting (a byte changed, a UKI refused...).
                update = {"state": "failed", "text": f"La versión {to} arrancó bien antes, pero ahora no arrancó en {done} intentos: "
                                                     f"el equipo volvió solo a la {version}. No se ha perdido nada tuyo."}
                say(f"version {to} in slot {to_slot} came up well before, but did not in {done} tries now: "
                    f"back on version {version} (slot {slot}) by itself")
            else:
                update = {"state": "failed", "text": f"La versión {to} no arrancó bien en {done} intentos: el equipo volvió solo a la {version}. "
                                                     "No se ha perdido nada tuyo."}
                say(f"version {to} did not come up well in {done} tries: back on version {version} (slot {slot}) by itself")
        elif version < (to or 0):
            update = {"state": "pending", "text": f"La versión {to} está escrita en la ranura {to_slot}: el próximo arranque será de ella."}
            say(f"version {to} is written in slot {to_slot}, for the next boot; version {version} runs from slot {slot}")
        update.update({"from": frm, "to": to, "to_slot": to_slot, "entry": name})
    if update["state"] == "none":
        say(f"version {version} runs from slot {slot}; no update asked for")
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    os.chmod(os.path.dirname(OUT), 0o755)
    with open(OUT + ".new", "w") as f:
        json.dump({"version": version, "slot": slot, "entries": {k: v[0] for k, v in found.items()}, "update": update},
                  f, ensure_ascii=False)
    os.chmod(OUT + ".new", 0o644)
    os.replace(OUT + ".new", OUT)


if __name__ == "__main__":
    main()
