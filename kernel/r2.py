#!/usr/bin/env python3
"""ampliacion.md, R2: the person and the cable for kernel/r2.sh, and what GET /network said against
`linux-check red` (R1's lines), with the standard library only.

  r2.py drive <qmp socket> <serial log> [seconds]
      Does what the boot asks, in order, until it says it is done: "HELIX-R2: approve N",
      Ctrl+Alt+H, A and Esc (the person); "HELIX-R2: unplug", the cable out (QMP set_link of net0);
      "HELIX-R2: plug", in again. Done: "HELIX-R2: done".
  r2.py compare <serial log>
      R2.2: for each phase (with, without), the "S2-NET PHASE {json}" line of GET /network and the
      "R1 PHASE ..." lines of linux-check red say the same MAC, on, cable, address and prefix,
      router and DNS. Exits with 0 only if they do.
"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from n12 import Qmp
from p1 import press

PREFIX = "HELIX-SETTINGS: | "


def text(path):
    try:
        return open(path, "rb").read().decode("utf-8", "replace").replace("\r", "")
    except OSError:
        return ""


def drive(qmp, serial, seconds=1800):
    q = None
    seen = {"approve": 0, "unplug": 0, "plug": 0}
    start = time.time()
    while time.time() - start < seconds:
        t = text(serial)
        if "HELIX-R2: done" in t:
            print(f"[r2] done: approved {seen['approve']}, the cable out {seen['unplug']} and in {seen['plug']} time(s)")
            return 0
        if f"HELIX-R2: approve {seen['approve'] + 1}" in t:
            q = q or Qmp(qmp)
            time.sleep(1)
            press(q, "ctrl", "alt", "h")
            for key in ("a", "esc"):
                press(q, key)
            seen["approve"] += 1
            continue
        for what, up in (("unplug", False), ("plug", True)):
            if t.count(f"HELIX-R2: {what}\n") > seen[what]:
                q = q or Qmp(qmp)
                q.call("set_link", name="net0", up=up)
                print(f"[r2] the cable {'in' if up else 'out'}")
                seen[what] += 1
        time.sleep(1)
    print("[r2] the boot never said it was done")
    return 1


def prefix_of(mask):
    bits = 0
    for part in mask.split("."):
        bits = bits << 8 | int(part)
    return bits.bit_count()


def as_ip(lines, phase):
    """What linux-check red says, in GET /network's words."""
    out = {"mac": None, "on": None, "cable": None, "address": None, "prefix": None, "router": None, "dns": []}
    for line in lines:
        rest = line[len(f"R1 {phase} "):]
        if rest.startswith("sys eth0 address: "):
            out["mac"] = rest.split(": ", 1)[1]
        elif rest.startswith("sys eth0 flags: "):
            out["on"] = bool(int(rest.split(": ", 1)[1], 16) & 1)
        elif rest.startswith("sys eth0 carrier: "):
            value = rest.split(": ", 1)[1]
            out["cable"] = True if value == "1" else False if value == "0" else None
        elif rest.startswith("ioctl eth0: "):
            w = rest.split()
            addr, mask = w[w.index("addr") + 1], w[w.index("mask") + 1]
            if addr != "error" and mask != "error":
                out["address"], out["prefix"] = addr, prefix_of(mask)
        elif rest.startswith("route: 0.0.0.0/0 via "):
            out["router"] = rest.split()[3]
        elif rest.startswith("resolv: nameserver "):
            out["dns"].append(rest.split()[2])
    return out


def compare(serial):
    lines = [line.removeprefix(PREFIX) for line in text(serial).split("\n")]
    fail = 0
    for phase in ("with", "without"):
        net = next((json.loads(line.split(" ", 2)[2]) for line in lines if line.startswith(f"S2-NET {phase} ")), None)
        red = [line for line in lines if line.startswith(f"R1 {phase} ")]
        if net is None or not red:
            print(f"[r2] {phase}: GET /network ({net is not None}) or linux-check red ({len(red)} lines) missing")
            fail = 1
            continue
        ip = as_ip(red, phase)
        said = {k: net.get(k) for k in ip}
        same = said == ip
        print(f"[r2] {phase} the cable: GET /network {said}; linux-check red {ip}: {'the same' if same else 'NOT the same'}")
        fail |= not same
    return fail


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "drive":
        return drive(sys.argv[2], sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 1800)
    if len(sys.argv) == 3 and sys.argv[1] == "compare":
        return compare(sys.argv[2])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
