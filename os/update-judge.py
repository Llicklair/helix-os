#!/usr/bin/env python3
"""Hito J (docs/sistema.md): what update-test.sh reads from the disk from outside the machine,
and its verdict on J1-J6.

  update-judge.py measure <disk image> <out.json>   the partitions, every file of the EFI system
                                                    partition with its SHA-256, and each slot's
                                                    SHA-256, version and e2fsck verdict
  update-judge.py facts <disk image> <out.jsonl>    what helix-updatecheck wrote into Datos
  update-judge.py judge <update out dir>            J1-J6, one line each; update-result.txt
  update-judge.py installed <disk image> <out.json> J7: the disk helix-install left

No loop devices: sgdisk gives each partition's place, mtools reads the EFI system partition at
its offset (image@@offset), debugfs and e2fsck an ext4 one (image?offset=N)."""

import hashlib
import json
import os
import re
import subprocess
import sys


def run(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True)


def partitions(disk):
    out = {}
    for n in range(1, 5):
        info = run("sgdisk", "-i", str(n), disk).stdout
        m = re.search(r"First sector: (\d+).*?Last sector: (\d+).*?Partition name: '(.*?)'", info, re.S)
        if m:
            first, last = int(m.group(1)), int(m.group(2))
            code = re.search(r"Partition GUID code: \S+ \((.*?)\)", info)
            out[m.group(3)] = {"number": n, "offset": first * 512, "bytes": (last - first + 1) * 512,
                               "type": code.group(1) if code else "?",
                               "partuuid": re.search(r"Partition unique GUID: (\S+)", info).group(1).lower()}
    return out


def esp_files(disk, offset):
    image = f"{disk}@@{offset}"
    names = run("mdir", "-/", "-b", "-i", image, "::/").stdout.split()
    files = {}
    for name in names:
        if name.endswith("/") or name.endswith("/random-seed"):
            continue  # the boot loader writes its random seed on every boot
        data = subprocess.run(["mcopy", "-n", "-i", image, name, "-"], capture_output=True).stdout
        files[name[3:]] = {"sha256": hashlib.sha256(data).hexdigest(),
                           **({"text": data.decode(errors="replace")} if name.endswith(".conf") else {})}
    return files


def region_sha256(disk, offset, size):
    h = hashlib.sha256()
    with open(disk, "rb") as f:
        f.seek(offset)
        left = size
        while left:
            chunk = f.read(min(left, 8 << 20))
            if not chunk:
                break
            h.update(chunk)
            left -= len(chunk)
    return h.hexdigest()


def ext4_cat(disk, offset, path):
    # -c: a file system mounted when QEMU stopped has its bitmaps unwritten; its files are read all the same.
    r = run("debugfs", "-c", "-R", f"cat {path}", f"{disk}?offset={offset}")
    # debugfs says 0 for a file that is not there, too.
    return r.stdout if r.returncode == 0 and "not found" not in r.stderr else None


def measure(disk, out):
    parts = partitions(disk)
    m = {"partitions": parts, "esp": esp_files(disk, parts["helix-esp"]["offset"]), "slots": {}}
    for slot, name in (("A", "helix-a"), ("B", "helix-b")):
        p = parts[name]
        version = ext4_cat(disk, p["offset"], "/etc/helix/version")
        fsck = run("e2fsck", "-fn", f"{disk}?offset={p['offset']}") if version is not None else None
        m["slots"][slot] = {"sha256": region_sha256(disk, p["offset"], p["bytes"]),
                            "version": version.strip() if version else None,
                            "fsck": fsck.returncode if fsck else None}
    with open(out, "w") as f:
        json.dump(m, f, indent=1)
    entries = sorted(k for k in m["esp"] if k.startswith("loader/entries/"))
    print(f"[update] the disk now: entries {[e.rsplit('/', 1)[1] for e in entries]}; "
          f"slot A version {m['slots']['A']['version']}, B version {m['slots']['B']['version']}")


def facts(disk, out):
    """Datos was mounted when QEMU stopped: the last writes may be in its journal only. A copy of
    it is read, with its journal replayed (e2fsck); the disk itself is not touched."""
    p = partitions(disk)["helix-data"]
    copy = f"/tmp/datos-{os.getpid()}.img"
    zero = bytes(8 << 20)
    with open(disk, "rb") as src, open(copy, "wb") as dst:
        src.seek(p["offset"])
        left = p["bytes"]
        while left:
            chunk = src.read(min(left, len(zero)))
            if not chunk:
                break
            if chunk == zero[:len(chunk)]:
                dst.seek(len(chunk), 1)  # sparse, like the disk
            else:
                dst.write(chunk)
            left -= len(chunk)
        dst.truncate(p["bytes"])
    try:
        replayed = run("e2fsck", "-fy", copy).returncode
        text = ext4_cat(copy, 0, "/updatecheck.jsonl") or ""
    finally:
        os.remove(copy)
    with open(out, "w") as f:
        f.write(text)
    print(f"[update] Datos read from a copy, its journal replayed (e2fsck {replayed}): {text.count(chr(10))} records")


# --- the verdict -----------------------------------------------------------------------------
def judge(outdir):
    def load(name):
        with open(os.path.join(outdir, name)) as f:
            return json.load(f)

    def serial(phase):
        try:
            with open(os.path.join(outdir, phase, "serial.log"), "rb") as f:
                text = f.read().decode(errors="replace").replace("\r", "")
        except OSError:
            return []
        # Not systemd's echo of the console lines (with a timestamp), only the lines themselves.
        return [l for l in text.splitlines() if not re.match(r"^\[ *\d+\.\d+\] HELIX", l)]

    def said(phase, pattern):
        return [l for l in serial(phase) if re.search(pattern, l)]

    m0, m1, m2, m3, m4 = (load(f"disk-{n}.json") for n in ("0-before", "1-after-2", "2-again", "3-refused", "4-back"))
    records = [json.loads(l) for l in open(os.path.join(outdir, "facts.jsonl")) if l.strip()]
    boots = {r["boot_id"][:8]: r for r in records if r["kind"] == "boot"}

    def of(phase, kind="boot"):
        ids = []
        for l in serial(phase):
            m = re.search(r"HELIX-UPDATECHECK: boot ([0-9a-f]{8}):", l)
            if m and m.group(1) not in ids:
                ids.append(m.group(1))
        if kind == "boot":
            return [boots[i] for i in ids if i in boots]
        return [r for r in records if r["kind"] == kind and r["boot_id"][:8] in ids]

    def entries(m):
        return sorted(k.rsplit("/", 1)[1] for k in m["esp"] if k.startswith("loader/entries/"))

    def esp_same(a, b):
        return {k: v["sha256"] for k, v in a["esp"].items()} == {k: v["sha256"] for k, v in b["esp"].items()}

    def in_datos(b):
        mounts, dev = b["mounts"], b["mounts"]["/var/lib/helix-data"]
        return (b["data_label"] == "helix-data" and mounts["/var/lib/helix"] == f"{dev}[/helix]"
                and mounts["/var/lib/private"] == f"{dev}[/private]" and mounts["/home"] == f"{dev}[/home]")

    def person(b, before):
        """What is the person's, as it was right before the update (helix-updatecheck's "before")."""
        return {"learned the same": b["learned"] is not None and b["learned"] == before.get("learned"),
                "learned again": b["learned_this_boot"], "G4 file": b["g4"],
                "keyboard": b["keyboard"], "zone": b["zone"],
                "password kept": before.get("password_kept") is not None and b["password_kept"] == before["password_kept"],
                "it opens the desktop": b.get("password_opens")}

    def person_ok(p):
        return (p["learned the same"] and not p["learned again"] and p["G4 file"] == "there, unchanged"
                and p["keyboard"] == "es" and p["zone"] == "Europe/Madrid" and p["password kept"] and p["it opens the desktop"] == 200)

    verdict = {}

    def check(name, ok, detail):
        verdict[name] = bool(ok)
        print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)

    u1, u2, u3, u4 = of("1-to-2"), of("2-again"), of("3-refused"), of("4-to-3-back")
    one, two = (u1 + [None, None])[:2]
    pw1 = (of("1-to-2", "before") or [{}])[0]
    up1 = (of("1-to-2", "update") or [{}])[0]

    # J1: the disk, booted from A with version 1, what is the person's in Datos.
    names = list(m0["partitions"])
    try:
        layout = (names == ["helix-esp", "helix-a", "helix-b", "helix-data"]
                  and m0["partitions"]["helix-a"]["bytes"] == m0["partitions"]["helix-b"]["bytes"])
        j1 = (layout and one and one["version"] == 1 and one["slot"] == "A" and one["selected"] == "helix-a.conf"
              and in_datos(one) and "XKB_DEFAULT_LAYOUT=es" in one["settings"]["keyboard.conf"]
              and one["settings"]["timezone"] == "Europe/Madrid" and one["learned"] and one["g4"] == "there, unchanged"
              and pw1.get("password_set") == 200 and pw1.get("password_kept"))
        check("J1 the disk", j1,
              f"partitions {names}, A and B {m0['partitions']['helix-a']['bytes'] >> 20} MiB each; booted version {one and one['version']} "
              f"from slot {one and one['slot']} (entry {one and one['selected']}); mounts {one and one['mounts']}; Datos keeps the keyboard "
              f"{one and one['settings']['keyboard.conf'].splitlines()[-1:]} and the zone {one and one['settings']['timezone']!r}, "
              f"what was learned ({bool(one and one['learned'])}), the G4 file ({one and one['g4']}), and the desktop's password, "
              f"in /var/lib/private (set {pw1.get('password_set')})")
    except (KeyError, TypeError) as e:
        check("J1 the disk", False, f"a fact is missing: {e!r}")

    # J2: version 2 checked and written into B with 3 tries, A and its entry untouched; the next boot is 2 from B.
    try:
        a_entry = lambda m: {k: v["sha256"] for k, v in m["esp"].items() if k in ("loader/entries/helix-a.conf", "A/vmlinuz", "A/initrd.img")}
        j2 = (up1.get("code") == 0 and any("written into slot B" in l and "helix-b+3.conf" in l for l in up1.get("said", []))
              and two and two["version"] == 2 and two["slot"] == "B" and (two["count_path"] or "").endswith("helix-b+2-1.conf")
              and len(a_entry(m0)) == 3 and a_entry(m0) == a_entry(m1) and m1["slots"]["A"]["version"] == "1" and m1["slots"]["A"]["fsck"] == 0)
        check("J2 updating", j2,
              f"helix-update said {up1.get('said')}; the next boot: version {two and two['version']} from slot {two and two['slot']} "
              f"(counting in {two and two['count_path']}); A's entry, kernel and initrd the same ({a_entry(m0) == a_entry(m1)}), "
              f"A still version {m1['slots']['A']['version']} and clean (e2fsck {m1['slots']['A']['fsck']})")
    except (KeyError, TypeError) as e:
        check("J2 updating", False, f"a fact is missing: {e!r}")

    # J3: on version 2, nothing of the person's was lost.
    try:
        p = person(two, pw1)
        learning = said("1-to-2", r"helix: first boot: learning")
        check("J3 nothing is lost", person_ok(p) and not learning,
              f"on version 2: {p}; the console said it was learning: {bool(learning)}")
    except (KeyError, TypeError) as e:
        check("J3 nothing is lost", False, f"a fact is missing: {e!r}")

    # J4: version 2 came up well, its entry lost its counter, and the next boot is it again.
    try:
        healthy = said("1-to-2", r"HELIX-HEALTH: PASS: version 2")
        again = u2[0] if u2 else None
        boot_test = open(os.path.join(outdir, "2-again", "result.txt")).read().strip()
        j4 = (healthy and "helix-b.conf" in entries(m1) and not any(e.startswith("helix-b+") for e in entries(m1))
              and again and again["version"] == 2 and again["slot"] == "B" and again["selected"] == "helix-b.conf"
              and not again["count_path"] and boot_test == "pass")
        check("J4 the good one stays", j4,
              f"{healthy[:1]}; the entries then {entries(m1)}; the next boot: version {again and again['version']} from slot "
              f"{again and again['slot']} (entry {again and again['selected']}, counting {again and again['count_path']}), "
              f"with the checks of the other hitos: {boot_test}")
    except (KeyError, TypeError, OSError) as e:
        check("J4 the good one stays", False, f"a fact is missing: {e!r}")

    # J6: a piece changed and a version that is not newer, refused, nothing written.
    try:
        tried = of("3-refused", "update")
        bad = [r for r in tried if r["disk"] == "/dev/vdb"]
        old = [r for r in tried if r["disk"] == "/dev/vdc"]
        bad_said = " ".join(bad[0]["said"]) if bad else ""
        old_said = " ".join(old[0]["said"]) if old else ""
        after = u4[0] if u4 else None
        j6 = (bad and bad[0]["code"] != 0 and "vmlinuz does not match its SHA-256: nothing written" in bad_said
              and old and old[0]["code"] != 0 and "is not newer than 2" in old_said
              and esp_same(m2, m3) and m2["slots"]["A"]["sha256"] == m3["slots"]["A"]["sha256"]
              and after and (after["update"] or {}).get("to") == 2)
        check("J6 only what is checked", j6,
              f"a piece changed (version 3): {bad_said!r}; an older version: {old_said!r}; the EFI system partition the same "
              f"({esp_same(m2, m3)}), slot A the same ({m2['slots']['A']['sha256'] == m3['slots']['A']['sha256']}), "
              f"the last update asked still version {after and (after['update'] or {}).get('to')}")
    except (KeyError, TypeError) as e:
        check("J6 only what is checked", False, f"a fact is missing: {e!r}")

    # J5: version 3 boots but Hélix does not watch; 3 tries, then back to 2 by itself, which says so.
    try:
        up3 = (of("4-to-3-back", "update") or [{}])[0]
        pw3 = (of("4-to-3-back", "before") or [{}])[0]
        failed = said("4-to-3-back", r"HELIX-HEALTH: FAIL: version 3")
        kernels = said("4-to-3-back", r"Linux version")
        told = said("4-to-3-back", r"HELIX-UPDATE: version 3 did not come up well in 3 tries: back on version 2")
        last = u4[-1] if u4 else None
        about = ((last or {}).get("about") or {}).get("helix") if isinstance((last or {}).get("about"), dict) else None
        p = person(last, pw3) if last else {}
        j5 = (up3.get("code") == 0 and any("written into slot A" in l and "helix-a+3.conf" in l for l in up3.get("said", []))
              and len(failed) == 3 and len(kernels) == 5 and told and last and last["version"] == 2 and last["slot"] == "B"
              and (last["update"] or {}).get("state") == "failed" and "helix-a+0-3.conf" in entries(m4)
              and about and about["update"]["state"] == "failed" and about["update"]["text"] == last["update"]["text"]
              and person_ok(p))
        check("J5 back by itself", j5,
              f"helix-update said {up3.get('said')}; health said {[l.split(': ', 2)[-1] for l in failed]}; {len(kernels)} boots in one "
              f"machine; then version {last and last['version']} from slot {last and last['slot']}, which said {told[:1]}; the entries "
              f"{entries(m4)}; «Acerca de este equipo» reads {about and about['update']}; the person's: {p}")
        if about:
            with open(os.path.join(outdir, "about-system.json"), "w") as f:
                json.dump(last["about"], f, ensure_ascii=False, indent=1)
    except (KeyError, TypeError) as e:
        check("J5 back by itself", False, f"a fact is missing: {e!r}")

    ok = all(verdict.values()) and len(verdict) == 6
    with open(os.path.join(outdir, "update-result.txt"), "w") as f:
        f.write("pass\n" if ok else "fail\n")
    print(f"[update] {'pass' if ok else 'fail'}: {sum(verdict.values())} of 6")
    return 0 if ok else 1


def installed(disk, out):
    """J7, the disk helix-install left: the same as Hélix Live's, with the running version in A,
    B empty, one entry (A's), and Datos without the live session's record of updates."""
    measure(disk, out)
    with open(out) as f:
        m = json.load(f)
    names = list(m["partitions"])
    entry = (m["esp"].get("loader/entries/helix-a.conf") or {}).get("text", "")
    entry_version = re.search(r"^version (\d+)$", entry, re.M)
    a, b = m["slots"]["A"], m["slots"]["B"]
    data = m["partitions"].get("helix-data")
    leftover = [n for n in ("/updatecheck.jsonl", "/update.json", "/helix/audit.jsonl")
                if data and ext4_cat(disk, data["offset"], n) is not None]
    ok = (names == ["helix-esp", "helix-a", "helix-b", "helix-data"]
          and m["partitions"]["helix-a"]["bytes"] == m["partitions"]["helix-b"]["bytes"]
          and sorted(k for k in m["esp"] if k.startswith("loader/entries/")) == ["loader/entries/helix-a.conf"]
          and {"EFI/BOOT/BOOTX64.EFI", "A/vmlinuz", "A/initrd.img"} <= set(m["esp"])
          and "default helix-*" in m["esp"].get("loader/loader.conf", {}).get("text", "")
          and entry_version and a["version"] == entry_version.group(1) and a["fsck"] == 0
          and b["version"] is None and not leftover)
    print(f"J7 the installed disk: {'PASS' if ok else 'FAIL'} (partitions {names}; entries "
          f"{[k.rsplit('/', 1)[1] for k in m['esp'] if k.startswith('loader/entries/')]}, A's for version "
          f"{entry_version and entry_version.group(1)}; slot A version {a['version']} (e2fsck {a['fsck']}), B {b['version']}; "
          f"left in Datos from the live session: {leftover or 'nothing'})", flush=True)
    return 0 if ok else 1


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "measure":
        measure(sys.argv[2], sys.argv[3])
    elif what == "facts":
        facts(sys.argv[2], sys.argv[3])
    elif what == "installed":
        sys.exit(installed(sys.argv[2], sys.argv[3]))
    else:
        sys.exit(judge(sys.argv[2]))
