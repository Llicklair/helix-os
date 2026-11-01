#!/usr/bin/env python3
"""Converts a LID-DS 2021 scenario into helix captures (docs/fase1.md, gate 1a'').

  python3 -I lidds_export.py <scenario dir> <out dir>

A scenario holds training/*.zip, validation/*.zip and test/*/*.zip; each recording is a
zip with <name>.sc (one syscall event per line) and <name>.json (its metadata), as the
official LID-DS loader reads them (dataloader/recording_2021.py, syscall_2021.py):

  <timestamp> <user id> <process id> <process name> <thread id> <syscall> <dir> <params...>

where <dir> is '>' on entry and '<' on exit. Each recording becomes
<out>/<split>/<name>.log in the line format of helix's bus (crates/helix/src/sensor.rs):

  A <tid> <name>          the first time a thread shows up
  F <parent> <tid> <pid>  a thread born of a clone seen in the recording (instead of A)
  E <tid> <name> ?        a thread changed its name (exec)
  S <tid> <nr>            each syscall entry, numbered as on x86_64
  X <tid>                 procexit

and <out>/<split>/<name>.json with the attack (if any) as a line number of the capture.
Members of the zips are read in memory, by their expected names only: nothing from the
archives is extracted to disk.
"""

import json
import os
import re
import sys
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TABLE = os.path.join(ROOT, "crates", "helix-immune", "src", "syscall_table.rs")
CLONES = {"clone", "clone3", "fork", "vfork"}


def x86_64_numbers():
    text = open(TABLE, encoding="utf-8").read()
    body = text[text.index("static X86_64"):]
    body = body[: body.index("];")]
    return {name: int(nr) for nr, name in re.findall(r'\((\d+), "([a-z0-9_]+)"\)', body)}


def metadata(raw):
    """The recording's JSON. The official loader swaps ' for " before parsing it."""
    text = raw.decode("utf-8", errors="replace")
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return json.loads(text.replace("'", '"'))


def exploit_ns(meta):
    """When the attack started, in the .sc's nanoseconds, or None for a normal recording."""
    if not meta.get("exploit"):
        return None
    starts = [e.get("absolute") for e in meta.get("time", {}).get("exploit", []) if e.get("absolute") is not None]
    if not starts:
        raise ValueError("an exploit recording without an exploit time")
    t = float(min(starts))
    return int(t * 1e9) if t < 1e12 else int(t)  # seconds, or already nanoseconds


def convert(zip_path, numbers, out_dir, split):
    name = os.path.splitext(os.path.basename(zip_path))[0]
    with zipfile.ZipFile(zip_path) as z:
        meta = metadata(z.read(f"{name}.json"))
        attack_at = exploit_ns(meta)
        names, born_of, written = {}, {}, []
        skipped, unknown, exploit_line = 0, {}, None
        with z.open(f"{name}.sc") as sc:
            for raw in sc:
                f = raw.decode("utf-8", errors="replace").rstrip("\n").split(" ", 7)
                if len(f) < 7 or not f[0].isdigit() or not f[2].isdigit() or not f[4].isdigit():
                    skipped += 1
                    continue
                ts, pid, pname, tid, call, way = int(f[0]), int(f[2]), f[3], int(f[4]), f[5], f[6]
                if attack_at is not None and exploit_line is None and ts >= attack_at:
                    exploit_line = len(written)
                if tid not in names:
                    parent = born_of.pop(tid, None)
                    written.append(f"F {parent} {tid} {pid}" if parent is not None else f"A {tid} {pname}")
                    names[tid] = pname
                elif names[tid] != pname:
                    written.append(f"E {tid} {pname} ?")
                    names[tid] = pname
                if call == "procexit":
                    written.append(f"X {tid}")
                    names.pop(tid, None)
                    continue
                if way == "<" and call in CLONES and len(f) > 7:
                    m = re.search(r"\bres=(\d+)", f[7])
                    if m and int(m.group(1)) > 0:
                        born_of[int(m.group(1))] = tid
                    continue
                if way != ">":
                    continue
                if call not in numbers:
                    unknown[call] = unknown.get(call, 0) + 1
                    continue
                written.append(f"S {tid} {numbers[call]}")
    os.makedirs(os.path.join(out_dir, split), exist_ok=True)
    with open(os.path.join(out_dir, split, f"{name}.log"), "w", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(written) + "\n")
    info = {"name": name, "split": split, "exploit": attack_at is not None, "exploit_line": exploit_line,
            "lines": len(written), "skipped_lines": skipped, "not_syscalls": unknown}
    if attack_at is not None and exploit_line is None:
        info["note"] = "the attack starts after the last event"
    with open(os.path.join(out_dir, split, f"{name}.json"), "w", encoding="utf-8", newline="\n") as out:
        json.dump(info, out, indent=1)
    return info


def main():
    scenario, out_dir = sys.argv[1], sys.argv[2]
    numbers = x86_64_numbers()
    total = {}
    for split, pattern in (("training", "training"), ("validation", "validation"), ("test", "test")):
        base = os.path.join(scenario, pattern)
        zips = []
        for d, _, files in os.walk(base):
            zips += [os.path.join(d, f) for f in files if f.endswith(".zip")]
        for zp in sorted(zips):
            info = convert(zp, numbers, out_dir, split)
            t = total.setdefault(split, {"recordings": 0, "attacks": 0, "lines": 0})
            t["recordings"] += 1
            t["attacks"] += int(info["exploit"])
            t["lines"] += info["lines"]
    print(json.dumps(total, indent=1))


if __name__ == "__main__":
    main()
