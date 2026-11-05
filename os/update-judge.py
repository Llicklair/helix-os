#!/usr/bin/env python3
"""Hitos J, K, L and M (docs/sistema.md): what the tests read from the disk from outside the
machine, and their verdicts.

  update-judge.py measure <disk image> <out.json>   the partitions, every file of the EFI system
                                                    partition with its SHA-256, and each slot's
                                                    SHA-256, version and e2fsck verdict
  update-judge.py facts <disk image> <out.jsonl>    what helix-updatecheck wrote into Datos
  update-judge.py judge <update out dir>            J1-J6, one line each; update-result.txt
  update-judge.py installed <disk image> <out.json> J7: the disk helix-install left
  update-judge.py own-slot <serial> <disk image> <name>  K3: that boot's root and Datos are the disk's
  update-judge.py secure <out dir>                  K1-K6, one line each; secure/secure-result.txt
  update-judge.py change-byte <disk> <slot> helix|tree|uki <out.json>  L2, L3, M: one byte of a
                                                    slot changed, or of its UKI
  update-judge.py verity <out dir>                  L1-L5, one line each; verity/verity-result.txt
  update-judge.py partition-sha <disk> <label>      M3: one partition's SHA-256
  update-judge.py verify-slots <disk> <out.json>    M4: L1's check from outside, of one disk
  update-judge.py rescue <out dir>                  M1-M5, one line each; rescue/rescue-result.txt

Hito M: every boot counts, so an entry's name carries its counter (helix-a+3.efi, helix-a+2-1.efi):
the verdicts look at an entry by its slot and its contents, not by its exact name.

No loop devices: sgdisk gives each partition's place, mtools reads the EFI system partition at
its offset (image@@offset), debugfs and e2fsck an ext4 one (image?offset=N); pefile reads a
UKI's sections."""

import glob
import hashlib
import json
import os
import re
import subprocess
import sys
import zlib

KEYS = "/work/keys"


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


def uki_sections(data):
    """A UKI's .osrel and .cmdline (hito K), and its .initrd as bytes, from its PE sections."""
    import pefile  # python3-pefile, in the builder

    try:
        pe = pefile.PE(data=data, fast_load=True)
    except pefile.PEFormatError:
        return None
    out = {}
    for section in pe.sections:
        name = section.Name.rstrip(b"\0").decode(errors="replace")
        body = section.get_data()[:section.Misc_VirtualSize]
        if name in (".osrel", ".cmdline"):
            out[name[1:]] = body.rstrip(b"\0").decode(errors="replace").strip()
        elif name == ".initrd":
            out["initrd"] = body
    return out


def slot_entries(esp, slot):
    """{name: file} of the EFI system partition's entries for that slot (helix-a or helix-b),
    whatever counter their name has (hito M)."""
    return {k: v for k, v in esp.items() if re.fullmatch(rf"EFI/Linux/{slot}(\+\d+(-\d+)?)?\.efi", k)}


def uki_version(uki):
    m = re.search(r"^IMAGE_VERSION=(\S+)$", (uki or {}).get("osrel", ""), re.M)
    return m.group(1) if m else None


def esp_files(disk, offset, initrds=None):
    image = f"{disk}@@{offset}"
    names = run("mdir", "-/", "-b", "-i", image, "::/").stdout.split()
    files = {}
    for name in names:
        if name.endswith("/") or name.endswith("/random-seed"):
            continue  # the boot loader writes its random seed on every boot
        data = subprocess.run(["mcopy", "-n", "-i", image, name, "-"], capture_output=True).stdout
        files[name[3:]] = {"sha256": hashlib.sha256(data).hexdigest(),
                           **({"text": data.decode(errors="replace")} if name.endswith(".conf") else {})}
        if name.startswith("::/EFI/Linux/") and name.endswith(".efi"):
            uki = uki_sections(data) or {}
            if initrds is not None and "initrd" in uki:
                initrds[hashlib.sha256(uki["initrd"]).hexdigest()] = uki["initrd"]
            files[name[3:]]["uki"] = {k: v for k, v in uki.items() if k != "initrd"}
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


def ext4_bytes(disk, offset, path):
    r = subprocess.run(["debugfs", "-c", "-R", f"cat {path}", f"{disk}?offset={offset}"], capture_output=True)
    return r.stdout if r.returncode == 0 and b"not found" not in r.stderr else None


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
    entries = sorted(k for k in m["esp"] if k.startswith("EFI/Linux/"))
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
        return sorted(k.rsplit("/", 1)[1] for k in m["esp"] if k.startswith("EFI/Linux/"))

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
        j1 = (layout and one and one["version"] == 1 and one["slot"] == "A" and (one["selected"] or "").startswith("helix-a")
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
        a_entry = lambda m: sorted(v["sha256"] for v in slot_entries(m["esp"], "helix-a").values())
        j2 = (up1.get("code") == 0 and any("written into slot B" in l and "helix-b+3.efi" in l for l in up1.get("said", []))
              and two and two["version"] == 2 and two["slot"] == "B" and (two["count_path"] or "").endswith("helix-b+2-1.efi")
              and len(a_entry(m0)) == 1 and a_entry(m0) == a_entry(m1) and m1["slots"]["A"]["version"] == "1" and m1["slots"]["A"]["fsck"] == 0)
        check("J2 updating", j2,
              f"helix-update said {up1.get('said')}; the next boot: version {two and two['version']} from slot {two and two['slot']} "
              f"(counting in {two and two['count_path']}); A's UKI the same ({a_entry(m0) == a_entry(m1)}), "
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
        good = said("1-to-2", r"HELIX-BOOT-GOOD: PASS: version 2 came up well from slot B: its entry has its 3 tries again")
        j4 = (healthy and good and "helix-b+3.efi" in entries(m1)
              and again and again["version"] == 2 and again["slot"] == "B" and (again["selected"] or "").startswith("helix-b")
              and (again["count_path"] or "").endswith("helix-b+2-1.efi") and boot_test == "pass")
        check("J4 the good one stays", j4,
              f"{healthy[:1]}; {good[:1]}; the entries then {entries(m1)}; the next boot: version {again and again['version']} from slot "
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
        j6 = (bad and bad[0]["code"] != 0 and "root.img does not match its SHA-256: nothing written" in bad_said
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
        j5 = (up3.get("code") == 0 and any("written into slot A" in l and "helix-a+3.efi" in l for l in up3.get("said", []))
              and len(failed) == 3 and len(kernels) == 5 and told and last and last["version"] == 2 and last["slot"] == "B"
              and (last["update"] or {}).get("state") == "failed" and "helix-a+0-3.efi" in entries(m4)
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
    uki = (m["esp"].get("EFI/Linux/helix-a+3.efi") or {}).get("uki")
    entry_version = uki_version(uki)
    a, b = m["slots"]["A"], m["slots"]["B"]
    data = m["partitions"].get("helix-data")
    leftover = [n for n in ("/updatecheck.jsonl", "/update.json", "/helix/audit.jsonl")
                if data and ext4_cat(disk, data["offset"], n) is not None]
    ok = (names == ["helix-esp", "helix-a", "helix-b", "helix-data"]
          and m["partitions"]["helix-a"]["bytes"] == m["partitions"]["helix-b"]["bytes"]
          and sorted(k for k in m["esp"] if k.startswith("EFI/Linux/")) == ["EFI/Linux/helix-a+3.efi", "EFI/Linux/helix-rescue.efi"]
          and "reboot-on-error auto" in m["esp"].get("loader/loader.conf", {}).get("text", "")
          and "EFI/BOOT/BOOTX64.EFI" in m["esp"] and "root=" not in (uki or {}).get("cmdline", "root=")
          and "default helix-*" in m["esp"].get("loader/loader.conf", {}).get("text", "")
          and entry_version and a["version"] == entry_version and a["fsck"] == 0
          and b["version"] is None and not leftover)
    print(f"J7 the installed disk: {'PASS' if ok else 'FAIL'} (partitions {names}; entries "
          f"{[k.rsplit('/', 1)[1] for k in m['esp'] if k.startswith('EFI/Linux/')]}, A's UKI for version "
          f"{entry_version}, its command line {(uki or {}).get('cmdline')!r}; slot A version {a['version']} (e2fsck {a['fsck']}), B {b['version']}; "
          f"left in Datos from the live session: {leftover or 'nothing'})", flush=True)
    return 0 if ok else 1


# --- hito K ----------------------------------------------------------------------------------
def own_slot(serial, disk, name):
    """K3: with another Hélix disk in the machine, the boot on <serial> found its root on <disk>
    (the one the firmware booted from), in the slot of its entry, and mounted that disk's Datos.
    The facts are that boot's own record in the disk's Datos (by its id on the console)."""
    with open(serial, "rb") as f:
        text = f.read().decode(errors="replace").replace("\r", "")
    # The initrd's console line has it after its own messages ("Begin: Running /scripts/local-top ...").
    said = ["HELIX-ROOT: " + s for s in re.findall(r"HELIX-ROOT: ([^\n]*)", text)]
    ids = set(re.findall(r"HELIX-UPDATECHECK: boot ([0-9a-f]{8}):", text))
    parts = partitions(disk)
    slots = {parts[n]["partuuid"]: n for n in ("helix-a", "helix-b") if n in parts}
    data = parts.get("helix-data", {}).get("partuuid")
    m = re.search(r"entry (\S+): (helix-[ab]) on (\S+) \((\S+), PARTUUID (\S+)\)", said[-1]) if said else None
    tmp = f"/tmp/own-{os.getpid()}.jsonl"
    facts(disk, tmp)
    with open(tmp) as f:
        boots = [r for r in (json.loads(l) for l in f if l.strip()) if r["kind"] == "boot" and r["boot_id"][:8] in ids]
    os.remove(tmp)
    b = boots[-1] if boots else {}
    ok = bool(m and slots.get(m.group(5)) == m.group(2) and m.group(1).startswith(m.group(2))
              and b.get("root_partuuid") == m.group(5) and b.get("data_partuuid") == data
              and "root=" not in b.get("cmdline", "root="))
    line = (f"K3 the {name} disk boots its own slot: {'PASS' if ok else 'FAIL'} (the initrd said {said[-1:]}; the disk's "
            f"slots {slots}; that boot's record: root {b.get('root_partuuid')}, Datos {b.get('data_partuuid')} (the disk's "
            f"{data}), command line {b.get('cmdline')!r})")
    print(line, flush=True)
    with open(os.path.join(os.path.dirname(serial), "own-slot.txt"), "w") as f:
        f.write(line + "\n")
    return 0 if ok else 1


def common_name(text):
    m = re.search(r"CN\s*=\s*([^,/\n]+)", text)
    return m.group(1).strip() if m else None


def firmware_keys(vars_file):
    """K1: the common names of the certificates in the test firmware's PK, KEK, db and dbx."""
    out = run("virt-fw-vars", "--input", vars_file, "--print", "--verbose").stdout
    keys, var = {}, None
    for line in out.splitlines():
        m = re.match(r"name=(\S+) ", line)
        if m:
            var = m.group(1)
        elif var in ("PK", "KEK", "db", "dbx") and re.match(r"\s+subject ", line):
            keys.setdefault(var, []).append(common_name(line))
    return keys


def secrets():
    """What would give a private key away, for grep -F: two lines of its PEM text and two pieces
    of its DER (40 bytes without a newline). They stay in /tmp, inside the builder."""
    pats = []
    for key in sorted(glob.glob(f"{KEYS}/*.key")):
        with open(key) as f:
            body = [l for l in f.read().splitlines() if l and not l.startswith("-----")]
        pats += [body[1].encode(), body[len(body) // 2].encode()]
        der = subprocess.run(["openssl", "pkey", "-in", key, "-outform", "DER"], capture_output=True).stdout
        for at in (len(der) // 3, 2 * len(der) // 3):
            while b"\n" in der[at:at + 40]:
                at += 1
            pats.append(der[at:at + 40])
    path = f"/tmp/secrets-{os.getpid()}"
    with open(path, "wb") as f:
        f.write(b"\n".join(pats) + b"\n")
    return path, len(glob.glob(f"{KEYS}/*.key"))


def found_in(patterns, *paths, recursive=False):
    """The files among paths where any pattern is, byte for byte."""
    args = ["grep", "-a", "-F", "-l", "-f", patterns] + (["-r", "--exclude-dir=target"] if recursive else [])
    r = subprocess.run(args + list(paths), capture_output=True, env=dict(os.environ, LC_ALL="C"))
    return r.stdout.decode(errors="replace").split()


def initrd_files(data):
    """The files inside an initrd, as the kernel reads it: newc cpio archives one after another,
    each as it is or compressed (gzip, zstd). Ubuntu's has its modules first, each compressed with
    zstd (.ko.zst), then the rest in one compressed archive."""
    pos = 0
    while pos < len(data):
        if data[pos:pos + 6] == b"070701":
            namesize = int(data[pos + 94:pos + 102], 16)
            filesize = int(data[pos + 54:pos + 62], 16)
            name = data[pos + 110:pos + 110 + namesize - 1].decode(errors="replace")
            start = (pos + 110 + namesize + 3) & ~3
            body = data[start:start + filesize]
            pos = (start + filesize + 3) & ~3
            if name == "TRAILER!!!":
                while pos < len(data) and data[pos] == 0:
                    pos += 1
                continue
            if name.endswith(".zst"):
                body = subprocess.run(["zstd", "-dcq"], input=body, capture_output=True).stdout
            yield name, body
        elif data[pos:pos + 3] == b"\x1f\x8b\x08":
            yield from initrd_files(zlib.decompressobj(16 + zlib.MAX_WBITS).decompress(data[pos:]))
            return
        elif data[pos:pos + 4] == b"\x28\xb5\x2f\xfd":
            yield from initrd_files(subprocess.run(["zstd", "-dcq"], input=data[pos:], capture_output=True).stdout)
            return
        else:
            yield "(not cpio)", data[pos:]  # searched as it is
            return


def initrd_found(patterns, initrd):
    """The initrd inside a UKI, as it is and opened file by file: where a piece is, how many files
    and MiB were searched."""
    raw = f"/tmp/initrd-{os.getpid()}"
    with open(raw, "wb") as f:
        f.write(initrd)
    hits = found_in(patterns, raw)
    files, size = 0, 0
    with open(raw, "wb") as f:
        for name, body in initrd_files(initrd):
            f.write(name.encode() + b"\n" + body + b"\n")
            files += 1
            size += len(body)
    hits += [f"{h} (opened)" for h in found_in(patterns, raw)]
    os.remove(raw)
    return hits, files, size


def secure(outdir):
    verdict = {}

    def check(name, ok, detail):
        verdict[name] = bool(ok)
        print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)

    def load(path, default=None):
        try:
            with open(path) as f:
                return json.load(f)
        except (OSError, ValueError):
            return default

    def text(path):
        try:
            with open(path, "rb") as f:
                return f.read().decode(errors="replace").replace("\r", "")
        except OSError:
            return ""

    upd = os.path.join(outdir, "update")
    try:
        with open(os.path.join(upd, "facts.jsonl")) as f:
            records = [json.loads(l) for l in f if l.strip()]
    except OSError:
        records = []
    boots = [r for r in records if r["kind"] == "boot"]

    # K1: only the person's keys in the firmware; Secure Boot on, the kernel locked down, helix watching.
    try:
        want = {v: [common_name(run("openssl", "x509", "-in", f"{KEYS}/{v}.crt", "-noout", "-subject",
                                    "-nameopt", "RFC2253").stdout)] for v in ("PK", "KEK", "db")}
        keys = firmware_keys(f"{KEYS}/ovmf-vars.fd")
        on = [b for b in boots if b.get("secure_boot") is True and b.get("lockdown") not in (None, "none")
              and any("Secure boot enabled" in l for l in b.get("kernel_said", []))]
        watched = [p for p in ("boot1", "boot2", "update/2-again")
                   if "HELIX-SELFTEST: PASS" in text(os.path.join(outdir, p, "serial.log"))]
        check("K1 only their keys", keys == want and boots and len(on) == len(boots) and len(watched) == 3,
              f"the firmware's PK, KEK and db: {keys}; Secure Boot on, the kernel locked down "
              f"({sorted({b.get('lockdown') for b in boots})}) and saying so in {len(on)} of {len(boots)} boots; "
              f"helix watching and blocking (A3) in {watched}")
    except (KeyError, TypeError, IndexError) as e:
        check("K1 only their keys", False, f"a fact is missing: {e!r}")

    # K2: what the person's db did not sign does not boot: no kernel line, systemd-boot refused it.
    seen = {}
    for case in ("byte-changed", "other-key", "ubuntu-kernel"):
        log = text(os.path.join(outdir, "secure", f"k2-{case}", "serial.log"))
        # systemd-boot 255 said "Error loading \EFI\…"; 259 (hito M) says "Error loading EFI binary \EFI\…".
        refused = re.findall(r"Error loading (?:EFI binary )?(\S+): (Access denied|Security Violation)", log)
        seen[case] = {"kernel lines": log.count("Linux version"), "refused": sorted(set(refused)), "ran": bool(log)}
    check("K2 what they did not sign does not boot",
          all(v["ran"] and v["kernel lines"] == 0 and v["refused"] for v in seen.values()), f"{seen}")

    # K3: no UKI names a root (the final disk's, the installed disk's, every update's), and each
    # disk booted its own slot with the other one in the machine (install-test.sh).
    initrds = {}
    ukis = {}
    disk = "/work/helix-live.img"
    for where, img in (("live", disk), ("installed", "/work/installed.img")):
        if os.path.exists(img):
            parts = partitions(img)
            for k, v in esp_files(img, parts["helix-esp"]["offset"], initrds).items():
                if "uki" in v:
                    ukis[f"{where}:{k}"] = v["uki"].get("cmdline")
    for img in sorted(glob.glob("/work/update-*.img")):
        data = ext4_bytes(img, 0, "/helix.efi")
        uki = uki_sections(data) if data else None
        if uki:
            initrds[hashlib.sha256(uki["initrd"]).hexdigest()] = uki["initrd"]
        ukis[os.path.basename(img)] = (uki or {}).get("cmdline")
    own = {n: text(os.path.join(outdir, n, "own-slot.txt")).strip() for n in ("installed", "live-with-installed")}
    rooted = [k for k, v in ukis.items() if v is None or "root=" in v]
    check("K3 the same image on any disk",
          ukis and not rooted and all(": PASS" in v for v in own.values()),
          f"{len(ukis)} UKIs, with root= or unreadable: {rooted or 'none'}; their command line {sorted(set(ukis.values()))}; "
          f"{' | '.join(v.split(' (')[0] for v in own.values() if v) or 'no boot with two disks'}")

    # K4: four updates not signed right, refused, nothing written.
    ids = set(re.findall(r"HELIX-UPDATECHECK: boot ([0-9a-f]{8}):", text(os.path.join(upd, "3-refused", "serial.log"))))
    tried = {r["disk"]: r for r in records if r["kind"] == "update" and r["boot_id"][:8] in ids}
    expect = {"/dev/vdd": "SHA256SUMS has no signature: nothing written",
              "/dev/vde": "SHA256SUMS is not signed with this machine's update key: nothing written",
              "/dev/vdf": "SHA256SUMS is not signed with this machine's update key: nothing written",
              "/dev/vdg": "helix.efi is not signed with this machine's Secure Boot key (db): nothing written"}
    said = {d: " ".join(tried.get(d, {}).get("said", [])) for d in expect}
    m2, m3 = load(os.path.join(upd, "disk-2-again.json")), load(os.path.join(upd, "disk-3-refused.json"))
    same = bool(m2 and m3 and {k: v["sha256"] for k, v in m2["esp"].items()} == {k: v["sha256"] for k, v in m3["esp"].items()}
                and m2["slots"]["A"]["sha256"] == m3["slots"]["A"]["sha256"])
    check("K4 signed updates",
          all(tried.get(d, {}).get("code") not in (None, 0) and expect[d] in said[d] for d in expect) and same,
          f"unsigned: {said['/dev/vdd']!r}; another key: {said['/dev/vde']!r}; SHA256SUMS changed: {said['/dev/vdf']!r}; "
          f"a UKI not signed with db: {said['/dev/vdg']!r}; the EFI system partition and slot A the same: {same}")

    # K5: hito J with Secure Boot (update-judge.py judge).
    j = text(os.path.join(upd, "update-result.txt")).strip()
    check("K5 hito J with Secure Boot", j == "pass", f"J1-J6: {j or 'no result'}")

    # K6: no private key anywhere it could go: the disks, the updates, the initrds inside the
    # UKIs (decompressed), the repository's files and its history.
    patterns, nkeys = secrets()
    try:
        images = [p for p in [disk, "/work/installed.img"] + sorted(glob.glob("/work/update-*.img")) if os.path.exists(p)]
        hits = found_in(patterns, *images)
        opened = []
        for initrd in initrds.values():
            h, files, size = initrd_found(patterns, initrd)
            hits += h
            opened.append(f"{files} files, {size >> 20} MiB")
            if not files or not size:
                hits.append("an initrd that could not be opened")
        hits += found_in(patterns, "/src", recursive=True)
        history = "no history here"
        if os.path.isdir("/git"):
            # Every object of the repository (every version of every file, of every branch), decompressed.
            git = subprocess.Popen(["git", "-c", "safe.directory=*", "--git-dir=/git", "cat-file",
                                    "--batch-all-objects", "--batch"], stdout=subprocess.PIPE)
            grep = subprocess.run(["grep", "-a", "-F", "-c", "-f", patterns], stdin=git.stdout,
                                  capture_output=True, env=dict(os.environ, LC_ALL="C"))
            git.stdout.close()
            objects = int(run("git", "-c", "safe.directory=*", "--git-dir=/git", "cat-file", "--batch-all-objects",
                              "--batch-check").stdout.count("\n"))
            matched = int(grep.stdout.strip() or 0)
            history = f"{objects} objects, {matched} lines with a piece (git {git.wait()})"
            if matched or git.returncode != 0 or objects == 0:
                hits.append("git history")
        check("K6 the private keys do not leave", not hits,
              f"{nkeys} private keys, 4 pieces of each, searched byte for byte in {len(images)} disks, "
              f"{len(initrds)} initrds opened ({'; '.join(opened)}), the repository's files and its history ({history}): "
              f"found in {hits or 'nothing'}")
    finally:
        os.remove(patterns)

    ok = all(verdict.values()) and len(verdict) == 6
    os.makedirs(os.path.join(outdir, "secure"), exist_ok=True)
    with open(os.path.join(outdir, "secure", "secure-result.txt"), "w") as f:
        f.write("pass\n" if ok else "fail\n")
    print(f"[secure] {'pass' if ok else 'fail'}: {sum(verdict.values())} of 6")
    return 0 if ok else 1


# --- hito L ----------------------------------------------------------------------------------
def verity_param(cmdline):
    """helix.verity=<data blocks>,<root hash>,<salt> of a command line, as a dict (or None)."""
    m = re.search(r"(?:^|\s)helix\.verity=(\d+),([0-9a-f]+),([0-9a-f]+)(?:\s|$)", cmdline or "")
    return {"blocks": int(m.group(1)), "hash": m.group(2), "salt": m.group(3)} if m else None


def sparse_copy(disk, offset, size, dst):
    zero = bytes(8 << 20)
    with open(disk, "rb") as src, open(dst, "wb") as out:
        src.seek(offset)
        left = size
        while left:
            chunk = src.read(min(left, len(zero)))
            if not chunk:
                break
            if chunk == zero[:len(chunk)]:
                out.seek(len(chunk), 1)
            else:
                out.write(chunk)
            left -= len(chunk)
        out.truncate(size)


def verify_slots(disk):
    """L1, from outside: every slot that has an entry on the disk's EFI system partition, against
    the root hash of that entry's UKI (veritysetup verify reads the whole slot)."""
    parts = partitions(disk)
    out = {}
    for name, f in esp_files(disk, parts["helix-esp"]["offset"]).items():
        m = re.match(r"EFI/Linux/(helix-[ab])[^/]*\.efi$", name)
        if not m:
            continue
        p = parts[m.group(1)]
        v = verity_param((f.get("uki") or {}).get("cmdline"))
        if not v:
            out[name] = {"slot": m.group(1), "verified": False, "said": "no helix.verity in its UKI"}
            continue
        copy = f"/tmp/slot-{os.getpid()}.img"
        try:
            sparse_copy(disk, p["offset"], p["bytes"], copy)
            r = run("veritysetup", "verify", "--no-superblock", f"--data-blocks={v['blocks']}",
                    f"--hash-offset={v['blocks'] * 4096}", f"--salt={v['salt']}", copy, copy, v["hash"])
        finally:
            if os.path.exists(copy):
                os.remove(copy)
        out[name] = {"slot": m.group(1), "version": uki_version(f.get("uki")), "verified": r.returncode == 0,
                     "said": (r.stdout + r.stderr).strip()[-200:]}
    return out


def change_byte(disk, label, where, out):
    """L2 and L3: one byte of a slot changed from outside the machine, inside the program helix
    (the first block of /usr/bin/helix) or in the hash tree (its first block, the top of the
    tree). It says where, and what the byte was."""
    parts = partitions(disk)
    p = parts[label]
    if where == "uki":
        # Hito M: a byte of the slot's UKI, at the place hito K changed one (it is in the signed image).
        image = f"{disk}@@{parts['helix-esp']['offset']}"
        names = [n for n in run("mdir", "-/", "-b", "-i", image, "::/EFI/Linux").stdout.split()
                 if re.search(rf"/{label}(\+\d+(-\d+)?)?\.efi$", n)]
        data = bytearray(subprocess.run(["mcopy", "-n", "-i", image, names[0], "-"], capture_output=True).stdout)
        at = 20000000
        was = data[at]
        data[at] ^= 0xFF
        tmp = f"/tmp/uki-{os.getpid()}.efi"
        with open(tmp, "wb") as f:
            f.write(data)
        run("mcopy", "-o", "-i", image, tmp, names[0])
        os.remove(tmp)
        told = {"disk": disk, "slot": label, "where": "uki", "file": names[0][3:], "offset_in_file": at,
                "was": was, "now": was ^ 0xFF}
        with open(out, "w") as f:
            json.dump(told, f, indent=1)
        print(f"[rescue] changed one byte of {names[0][3:]} (byte {at}): {was:#04x} -> {was ^ 0xFF:#04x}", flush=True)
        return
    if where == "helix":
        r = run("debugfs", "-c", "-R", "bmap /usr/bin/helix 0", f"{disk}?offset={p['offset']}")
        block = int(r.stdout.split()[-1])
        at = p["offset"] + block * 4096 + 100
    else:
        stats = run("debugfs", "-c", "-R", "stats", f"{disk}?offset={p['offset']}").stdout
        block = int(re.search(r"Block count:\s+(\d+)", stats).group(1))  # the tree starts right after the data
        at = p["offset"] + block * 4096 + 100
    with open(disk, "r+b") as f:
        f.seek(at)
        was = f.read(1)[0]
        f.seek(at)
        f.write(bytes([was ^ 0xFF]))
    told = {"disk": disk, "slot": label, "where": where, "block": block, "offset_in_slot": at - p["offset"],
            "was": was, "now": was ^ 0xFF}
    with open(out, "w") as f:
        json.dump(told, f, indent=1)
    print(f"[verity] changed one byte of {label} ({'in /usr/bin/helix' if where == 'helix' else 'in the hash tree'}, "
          f"block {block}, byte {at - p['offset']} of the slot): {was:#04x} -> {was ^ 0xFF:#04x}", flush=True)


def verity(outdir):
    verdict = {}

    def check(name, ok, detail):
        verdict[name] = bool(ok)
        print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)

    def text(path):
        try:
            with open(path, "rb") as f:
                return f.read().decode(errors="replace").replace("\r", "")
        except OSError:
            return ""

    def load(path, default=None):
        try:
            with open(path) as f:
                return json.load(f)
        except (OSError, ValueError):
            return default

    def records_of(disk):
        tmp = f"/tmp/l-facts-{os.getpid()}.jsonl"
        try:
            facts(disk, tmp)
            with open(tmp) as f:
                return [json.loads(l) for l in f if l.strip()]
        except (OSError, KeyError):
            return []
        finally:
            if os.path.exists(tmp):
                os.remove(tmp)

    V = os.path.join(outdir, "verity")
    os.makedirs(V, exist_ok=True)
    live = [r for r in records_of("/work/helix-live.img") if r["kind"] == "boot"]
    installed = [r for r in records_of("/work/installed.img") if r["kind"] == "boot"] if os.path.exists("/work/installed.img") else []

    # L1: in every boot, / is dm-verity over the entry's slot, with its UKI's root hash, read-only;
    # root cannot write in /usr. From outside, every slot with an entry verifies whole.
    def root_ok(b):
        v = verity_param(b.get("cmdline"))
        table = (b.get("verity_table") or "").split()
        majmin = b.get("slot_majmin") or "?"
        entry_slot = (b.get("selected") or "")[:7]
        return bool(v and b.get("root_source") == "/dev/mapper/helix-root"
                    and "ro" in (b.get("root_options") or "").split(",")
                    and len(table) >= 14 and table[2] == "verity" and table[4] == majmin and table[5] == majmin
                    and table[8] == str(v["blocks"]) and table[9] == str(v["blocks"]) and table[10] == "sha256"
                    and table[11] == v["hash"] and table[12] == v["salt"] and "restart_on_corruption" in table
                    and (b.get("verity_status") or "").split()[-1:] == ["V"]
                    and b.get("slot_label") == entry_slot and "Read-only" in (b.get("usr_write") or ""))

    boots = live + installed
    bad = [(b["boot_id"][:8], {k: b.get(k) for k in ("root_source", "root_options", "verity_status", "slot_label",
                                                       "selected", "usr_write")}) for b in boots if not root_ok(b)]
    with open(os.path.join(V, "verified-boots.json"), "w") as f:
        json.dump([{k: b.get(k) for k in ("boot_id", "version", "slot", "selected", "root_source", "root_options",
                                          "verity_table", "verity_status", "slot_partition", "slot_label", "usr_write")}
                   for b in boots], f, indent=1)
    outside = {}
    for where, img in (("built", "/work/after-firstboot.img"), ("live, after the updates", "/work/helix-live.img"),
                       ("installed", "/work/installed.img")):
        if os.path.exists(img):
            for name, r in verify_slots(img).items():
                outside[f"{where}: {name.rsplit('/', 1)[1]}"] = r
    with open(os.path.join(V, "slots-from-outside.json"), "w") as f:
        json.dump(outside, f, indent=1)
    written = [k for k in outside if k.startswith("live")]
    check("L1 the root is the signed one",
          boots and not bad and outside and all(r["verified"] for r in outside.values()) and len(written) >= 2
          and any(k.startswith("built") for k in outside) and any(k.startswith("installed") for k in outside),
          f"{len(live)} boots of the live disk and {len(installed)} of the installed one; not on a verified, read-only "
          f"root: {bad or 'none'}; root writing in /usr: {sorted({b.get('usr_write') for b in boots})}; from outside, "
          f"{ {k: (r.get('version'), r['verified']) for k, r in outside.items()} }")

    # L2: a byte changed in the slot (in helix) and one in the tree: the kernel says the block does
    # not match and restarts; helix does not run.
    seen = {}
    for case in ("l2-data", "l2-tree"):
        log = text(os.path.join(V, case, "serial.log"))
        changed = load(os.path.join(V, f"{case}.json"), {})
        corrupted = re.findall(r"device-mapper: verity: [\d:]+: (data|metadata) block (\d+) is corrupted", log)
        seen[case] = {"changed block": changed.get("block"), "the kernel said": sorted(set(corrupted))[:3],
                      "restarted": "dm-verity device corrupted" in log,
                      "QEMU ended by itself": text(os.path.join(V, case, "result.txt")).strip() == "qemu-exited",
                      "helix ran": bool(re.search(r"^helix: |HELIX-SELFTEST|HELIX-HEALTH: PASS", log, re.M)),
                      "kernel lines": log.count("Linux version")}
    l2 = (seen["l2-data"]["the kernel said"] and seen["l2-tree"]["the kernel said"]
          and ("data", str(seen["l2-data"]["changed block"])) in seen["l2-data"]["the kernel said"]
          and any(k == "metadata" for k, _ in seen["l2-tree"]["the kernel said"])
          and all(s["restarted"] and s["QEMU ended by itself"] and not s["helix ran"] and s["kernel lines"] == 1
                  for s in seen.values()))
    check("L2 a changed byte is not used", l2, f"{seen}")

    # L3: version 2 in B with a byte changed: 3 tries stopped by dm-verity, then version 1 in A by
    # itself, which says so; nothing of the person's lost.
    try:
        recs = [json.loads(l) for l in open(os.path.join(V, "l3-facts.jsonl")) if l.strip()]
        ids = lambda case: list(dict.fromkeys(re.findall(r"HELIX-UPDATECHECK: boot ([0-9a-f]{8}):",
                                                          text(os.path.join(V, case, "serial.log")))))
        first_ids, back_ids = ids("l3-update"), ids("l3-back")
        up = [r for r in recs if r["kind"] == "update" and r["boot_id"][:8] in first_ids]
        before = [r for r in recs if r["kind"] == "before" and r["boot_id"][:8] in first_ids]
        back = [r for r in recs if r["kind"] == "boot" and r["boot_id"][:8] in back_ids]
        log = text(os.path.join(V, "l3-back", "serial.log"))
        corrupted = re.findall(r"device-mapper: verity: [\d:]+: data block (\d+) is corrupted", log)
        changed = load(os.path.join(V, "l3-changed.json"), {})
        told = re.findall(r"HELIX-UPDATE: (version 2 did not come up well in 3 tries: back on version 1[^\n]*)", log)
        m_back = load(os.path.join(V, "l3-disk-back.json"), {})
        entries = sorted(k.rsplit("/", 1)[1] for k in m_back.get("esp", {}) if k.startswith("EFI/Linux/"))
        last = back[-1] if back else {}
        person = {}
        if last and before:
            b0 = before[0]
            person = {"learned the same": last.get("learned") is not None and last["learned"] == b0.get("learned"),
                      "learned again": last.get("learned_this_boot"), "G4 file": last.get("g4"),
                      "keyboard": last.get("keyboard"), "zone": last.get("zone"),
                      "password kept": b0.get("password_kept") is not None and last.get("password_kept") == b0["password_kept"],
                      "it opens the desktop": last.get("password_opens")}
        person_ok = (person.get("learned the same") and not person.get("learned again") and person.get("G4 file") == "there, unchanged"
                     and person.get("keyboard") == "es" and person.get("zone") == "Europe/Madrid" and person.get("password kept")
                     and person.get("it opens the desktop") == 200)
        written = bool(up and up[0]["code"] == 0 and any("written into slot B" in l and "helix-b+3.efi" in l for l in up[0]["said"]))
        l3 = (written and len(corrupted) >= 3 and set(corrupted) == {str(changed.get("block"))}
              and log.count("Linux version") == 4 and log.count("dm-verity device corrupted") == 3
              and last.get("version") == 1 and last.get("slot") == "A" and (last.get("update") or {}).get("state") == "failed"
              and told and "helix-b+0-3.efi" in entries and person_ok)
        check("L3 and it goes back to the other slot", l3,
              f"helix-update said {up[0]['said'] if up else None}; byte changed in block {changed.get('block')} of B; "
              f"dm-verity stopped {len(corrupted)} boots (blocks {sorted(set(corrupted))}); {log.count('Linux version')} kernels in "
              f"one machine; then version {last.get('version')} from slot {last.get('slot')}, which said {told[:1]}; the entries "
              f"{entries}; the person's: {person}")
    except (OSError, KeyError, TypeError, IndexError, ValueError) as e:
        check("L3 and it goes back to the other slot", False, f"a fact is missing: {e!r}")

    # L4: /etc and /var are the image's again on every boot; the machine's identity stays, and is
    # another on the installed disk.
    def ids_of(bs):
        return sorted({b.get("machine_id") for b in bs})
    left = [(b["boot_id"][:8], b.get("left_from_before")) for b in boots if b.get("left_from_before")]
    unmarked = [b["boot_id"][:8] for b in boots if len(b.get("marked") or []) != 2]
    fs = sorted({(b.get("etc_fs"), b.get("var_fs")) for b in boots})
    live_ids, inst_ids = ids_of(live), ids_of(installed)
    from_datos = all(b.get("machine_id") == (b.get("data_partuuid") or "").replace("-", "") for b in boots)
    slots_seen = sorted({b.get("slot") for b in live})
    check("L4 the system goes back to the image; the person's stays",
          boots and not left and not unmarked and fs == [("overlay", "overlay")]
          and len(live_ids) == 1 and live_ids[0] and re.fullmatch(r"[0-9a-f]{32}", live_ids[0]) and slots_seen == ["A", "B"]
          and len(inst_ids) == 1 and inst_ids[0] and inst_ids != live_ids and from_datos
          and text(os.path.join(outdir, "update", "update-result.txt")).strip() == "pass",
          f"what an earlier boot wrote in /etc and /var, still there in: {left or 'no boot'} (written in every boot: "
          f"{not unmarked}); /etc and /var: {fs}; the machine's identity in the live disk's {len(live)} boots (slots "
          f"{slots_seen}): {live_ids}, in the installed one's: {inst_ids}, each Datos's PARTUUID: {from_datos}; J3 (Datos keeps "
          f"the person's): {text(os.path.join(outdir, 'update', 'update-result.txt')).strip() or 'no result'}")

    # L5: the earlier hitos, with the root verified.
    results = {name: text(os.path.join(outdir, path)).strip() or "no result" for name, path in
               (("A, C, D, G, H, I (first boots)", "firstboot-result.txt"), ("J", "update/update-result.txt"),
                ("K", "secure/secure-result.txt"), ("B (installed)", "install-result.txt"))}
    check("L5 the rest, the same", all(v == "pass" for v in results.values()), f"{results}")

    ok = all(verdict.values()) and len(verdict) == 5
    with open(os.path.join(V, "verity-result.txt"), "w") as f:
        f.write("pass\n" if ok else "fail\n")
    print(f"[verity] {'pass' if ok else 'fail'}: {sum(verdict.values())} of 5")
    return 0 if ok else 1


# --- hito M ----------------------------------------------------------------------------------
def partition_sha(disk, label):
    p = partitions(disk)[label]
    print(region_sha256(disk, p["offset"], p["bytes"]))


def rescue(outdir):
    verdict = {}

    def check(name, ok, detail):
        verdict[name] = bool(ok)
        print(f"{name}: {'PASS' if ok else 'FAIL'} ({detail})", flush=True)

    def text(path):
        try:
            with open(path, "rb") as f:
                return f.read().decode(errors="replace").replace("\r", "")
        except OSError:
            return ""

    def load(path, default=None):
        try:
            with open(path) as f:
                return json.load(f)
        except (OSError, ValueError):
            return default

    D = os.path.join(outdir, "rescue")
    os.makedirs(D, exist_ok=True)

    def lines(case):
        # Not systemd's echo of the console lines (with a timestamp), only the lines themselves.
        return [l for l in text(os.path.join(D, case, "serial.log")).splitlines() if not re.match(r"^\[ *\d+\.\d+\] HELIX", l)]

    def said(case, pattern):
        return [l for l in lines(case) if re.search(pattern, l)]

    def entries(name):
        return sorted(k.rsplit("/", 1)[1] for k in (load(os.path.join(D, name), {}) or {}).get("esp", {}) if k.startswith("EFI/Linux/"))

    def records(name):
        try:
            return [json.loads(l) for l in open(os.path.join(D, name)) if l.strip()]
        except (OSError, ValueError):
            return []

    def boots_in(case, recs):
        ids = list(dict.fromkeys(re.findall(r"HELIX-UPDATECHECK: boot ([0-9a-f]{8}):", text(os.path.join(D, case, "serial.log")))))
        return [r for r in recs if r["kind"] == "boot" and r["boot_id"][:8] in ids]

    def person(last, before):
        return {"learned the same": last.get("learned") is not None and last["learned"] == before.get("learned"),
                "learned again": last.get("learned_this_boot"), "G4 file": last.get("g4"),
                "keyboard": last.get("keyboard"), "zone": last.get("zone"),
                "password kept": before.get("password_kept") is not None and last.get("password_kept") == before["password_kept"],
                "it opens the desktop": last.get("password_opens")}

    def person_ok(p):
        return (p.get("learned the same") and not p.get("learned again") and p.get("G4 file") == "there, unchanged"
                and p.get("keyboard") == "es" and p.get("zone") == "Europe/Madrid" and p.get("password kept")
                and p.get("it opens the desktop") == 200)

    came_back = r"HELIX-UPDATE: (version 2 in slot B came up well before, but did not in 3 tries now: back on version 1[^\n]*)"

    # M1: the entry of version 2 in B gets its 3 tries back when it comes up well; with a byte
    # changed in B, 3 tries stopped by dm-verity, then version 1 in A, which says 2 came up well before.
    try:
        good = said("m-good", r"HELIX-BOOT-GOOD: PASS: version 2 came up well from slot B: its entry has its 3 tries again")
        log = "\n".join(lines("m1"))
        changed = load(os.path.join(D, "m1-changed.json"), {})
        corrupted = re.findall(r"device-mapper: verity: [\d:]+: data block (\d+) is corrupted", log)
        told = re.findall(came_back, log)
        last = (boots_in("m1", records("m1-facts.jsonl")) or [{}])[-1]
        m1 = (good and "helix-b+3.efi" in entries("m-good-disk.json") and len(corrupted) >= 3
              and set(corrupted) == {str(changed.get("block"))} and log.count("dm-verity device corrupted") == 3
              and log.count("Linux version") == 4 and told and last.get("version") == 1 and last.get("slot") == "A"
              and "helix-b+0-3.efi" in entries("m1-disk.json"))
        check("M1 what came up well counts too", m1,
              f"{good[:1]}; the entries then {entries('m-good-disk.json')}; byte changed in block {changed.get('block')} of B; "
              f"dm-verity stopped {log.count('dm-verity device corrupted')} boots (blocks {sorted(set(corrupted))}); "
              f"{log.count('Linux version')} kernels in one machine; then version {last.get('version')} from slot {last.get('slot')}, "
              f"which said {told[:1]}; the entries {entries('m1-disk.json')}")
    except (KeyError, TypeError, IndexError) as e:
        check("M1 what came up well counts too", False, f"a fact is missing: {e!r}")

    # M2: a byte of B's UKI changed: refused 3 times, systemd-boot restarts each time, then version 1
    # in A, which says so; B's kernel never runs.
    try:
        log = "\n".join(lines("m2"))
        changed = load(os.path.join(D, "m2-changed.json"), {})
        # systemd-boot's line for the firmware's refusal names the entry and the firmware's status.
        refused = re.findall(r"(\S*helix-b[^\s:]*)[^\n]*(Access denied|Security Violation)", log)
        restarted = log.count("Failed to start boot entry")
        told = re.findall(came_back, log)
        last = (boots_in("m2", records("m2-facts.jsonl")) or [{}])[-1]
        m2 = (changed.get("file", "").startswith("EFI/Linux/helix-b") and len(refused) >= 3 and restarted == 3
              and log.count("Linux version") == 1 and "HELIX-ROOT: entry helix-b" not in log
              and told and last.get("version") == 1 and last.get("slot") == "A" and "helix-b+0-3.efi" in entries("m2-disk.json"))
        check("M2 a refused UKI gives way too", m2,
              f"byte {changed.get('offset_in_file')} of {changed.get('file')} changed; the firmware refused {refused}; "
              f"systemd-boot said it would restart {restarted} times; {log.count('Linux version')} kernels in one machine; "
              f"then version {last.get('version')} from slot {last.get('slot')}, which said {told[:1]}; the entries {entries('m2-disk.json')}")
    except (KeyError, TypeError, IndexError) as e:
        check("M2 a refused UKI gives way too", False, f"a fact is missing: {e!r}")

    # M3: with a byte changed in A too, after A's tries the rescue boots by itself, mounting no slot
    # and not Datos; it says each slot's version, no tries left, its UKI signed with db, and the
    # block that does not match, on the screen and the serial console; then it waits 3 minutes.
    try:
        log = "\n".join(lines("m3"))
        before_rescue = log.split("HELIX-RESCUE:", 1)[0]
        ca, cb = load(os.path.join(D, "m3-changed-a.json"), {}), load(os.path.join(D, "m3-changed-b.json"), {})
        wait = load(os.path.join(D, "m3-wait.json"), {})
        slot_said = {s: (said("m3", rf"HELIX-RESCUE: slot {s} ") or [""])[0] for s in "AB"}
        screen = {s: (said("m3", rf"HELIX-RESCUE-SCREEN:\s+Ranura {s}:") or [""])[0] for s in "AB"}
        want = {"A": ("1", ca.get("block")), "B": ("2", cb.get("block"))}
        slots_ok = all(f"version {v}," in slot_said[s] and "0 of 3 tries left" in slot_said[s] and "its UKI is signed with db" in slot_said[s]
                       and f"data block {b} does not match its root hash" in slot_said[s]
                       and f"versión {v};" in screen[s] and "le quedan 0 de 3 intentos" in screen[s] and "su UKI la firmó tu clave" in screen[s]
                       and f"el bloque {b} no cuadra con su firma" in screen[s] for s, (v, b) in want.items())
        mounts = (said("m3", r"HELIX-RESCUE: mounted: ") or [""])[0]
        parts = load(os.path.join(D, "m3-disk.json"), {}).get("partitions", {})
        nums = {n: v["number"] for n, v in parts.items()}
        mounted_bad = [n for n in ("helix-a", "helix-b", "helix-data") if n in nums and re.search(rf"/dev/vda{nums[n]}\b", mounts)]
        m3 = (said("m3", r"HELIX-RESCUE: no slot has tries left: the rescue booted by itself") and slots_ok
              and before_rescue.count("dm-verity device corrupted") == 6 and before_rescue.count("Linux version") == 7
              and mounts and not mounted_bad and f"/dev/vda{nums.get('helix-esp')}" in mounts
              and wait.get("QEMU still running") == "yes" and wait.get("kernels when it waited") == wait.get("kernels 3 minutes later")
              and wait.get("times it said it waits") == 1
              and wait.get("Datos sha256 when it waited") and wait.get("Datos sha256 when it waited") == wait.get("Datos sha256 3 minutes later")
              and os.path.exists(os.path.join(D, "m3", "rescue.png")))
        check("M3 with both slots broken, the rescue boots by itself", m3,
              f"dm-verity stopped {before_rescue.count('dm-verity device corrupted')} boots, {before_rescue.count('Linux version')} kernels "
              f"up to the rescue's; it said {[l.split('HELIX-RESCUE: ', 1)[-1] for l in slot_said.values()]}; on the screen "
              f"{[l.split('HELIX-RESCUE-SCREEN: ', 1)[-1].strip() for l in screen.values()]}; changed blocks A {ca.get('block')}, "
              f"B {cb.get('block')}; {mounts.split('HELIX-RESCUE: ', 1)[-1]} (slots or Datos among them: {mounted_bad or 'none'}); "
              f"waiting: {wait}")
    except (KeyError, TypeError, IndexError, AttributeError) as e:
        check("M3 with both slots broken, the rescue boots by itself", False, f"a fact is missing: {e!r}")

    # M4: it refuses the disk without a signature, saying why, offers version 2, and with the key
    # checks it whole, writes it into a slot that does not match, with 3 tries, and restarts.
    # Version 2 comes up well from that slot and says the rescue wrote it; the person's is as before.
    try:
        refused = said("m3", r"HELIX-RESCUE: update /dev/vdb: refused: SHA256SUMS has no signature")
        offered = said("m3", r"HELIX-RESCUE: update /dev/vdc: version 2, signed with the update key, its UKI with db")
        typed = said("m3", r"HELIX-RESCUE: the person typed 'e'")
        checked = said("m3", r"HELIX-RESCUE: version 2 checked \(signed, its UKI too, every piece\); writing it into slot A")
        written = said("m3", r"HELIX-RESCUE: version 2 written into slot A, its entry with 3 tries \(helix-a\+3\.efi\): restarting")
        after = log.split("written into slot A", 1)[-1] if written else ""
        told = re.findall(r"HELIX-UPDATE: (version 2 runs from slot A: the rescue wrote it from /dev/vdc[^\n]*)", after)
        healthy = re.findall(r"HELIX-HEALTH: PASS: version 2 came up well", after)
        recs = records("m3-facts.jsonl")
        before = [r for r in records("m3-facts.jsonl") if r["kind"] == "before"]
        last = (boots_in("m3", recs) or [{}])[-1]
        p = person(last, before[-1]) if last and before else {}
        m = load(os.path.join(D, "m3-disk.json"), {})
        a_uki = (m.get("esp", {}).get("EFI/Linux/helix-a+3.efi") or {}).get("uki")
        note = last.get("rescue_note")
        outside = load(os.path.join(D, "m3-slots.json"), {}) or {}
        a_ok = [r for k, r in outside.items() if k.startswith("EFI/Linux/helix-a")]
        m4 = (refused and offered and typed and checked and written and told and healthy and after.count("Linux version") == 1
              and last.get("version") == 2 and last.get("slot") == "A" and (last.get("update") or {}).get("state") == "rescued"
              and uki_version(a_uki) == "2" and "helix-b+0-3.efi" in entries("m3-disk.json")
              and a_ok and all(r["verified"] for r in a_ok) and person_ok(p))
        check("M4 the rescue mends from an update disk", m4,
              f"{[l.split('HELIX-RESCUE: ', 1)[-1] for l in refused + offered + typed + checked + written]}; then "
              f"{after.count('Linux version')} kernel, version {last.get('version')} from slot {last.get('slot')}, which said {told[:1]} "
              f"and {healthy[:1]}; A's entry is version {uki_version(a_uki)}, the entries {entries('m3-disk.json')}; slot A from outside: "
              f"{[(r.get('version'), r['verified']) for r in a_ok]}; the rescue's note {note}; the person's: {p}")
    except (KeyError, TypeError, IndexError, ValueError) as e:
        check("M4 the rescue mends from an update disk", False, f"a fact is missing: {e!r}")

    # M5: the earlier hitos, with systemd-boot 259 and the rescue entry.
    results = {name: text(os.path.join(outdir, path)).strip() or "no result" for name, path in
               (("A, C, D, G, H, I (first boots)", "firstboot-result.txt"), ("J", "update/update-result.txt"),
                ("K", "secure/secure-result.txt"), ("L", "verity/verity-result.txt"), ("B (installed)", "install-result.txt"))}
    check("M5 the rest, the same", all(v == "pass" for v in results.values()), f"{results}")

    ok = all(verdict.values()) and len(verdict) == 5
    with open(os.path.join(D, "rescue-result.txt"), "w") as f:
        f.write("pass\n" if ok else "fail\n")
    print(f"[rescue] {'pass' if ok else 'fail'}: {sum(verdict.values())} of 5")
    return 0 if ok else 1


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "measure":
        measure(sys.argv[2], sys.argv[3])
    elif what == "facts":
        facts(sys.argv[2], sys.argv[3])
    elif what == "installed":
        sys.exit(installed(sys.argv[2], sys.argv[3]))
    elif what == "own-slot":
        sys.exit(own_slot(sys.argv[2], sys.argv[3], sys.argv[4]))
    elif what == "secure":
        sys.exit(secure(sys.argv[2]))
    elif what == "change-byte":
        change_byte(sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5])
    elif what == "verity":
        sys.exit(verity(sys.argv[2]))
    elif what == "partition-sha":
        partition_sha(sys.argv[2], sys.argv[3])
    elif what == "verify-slots":
        with open(sys.argv[3], "w") as f:
            json.dump(verify_slots(sys.argv[2]), f, indent=1)
    elif what == "rescue":
        sys.exit(rescue(sys.argv[2]))
    else:
        sys.exit(judge(sys.argv[2]))
