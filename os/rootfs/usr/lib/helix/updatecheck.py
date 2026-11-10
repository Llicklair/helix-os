#!/usr/bin/env python3
"""helix-updatecheck.service (test image): what each boot is, for os/update-test.sh to judge
(docs/sistema.md, hito J). On every boot it writes the facts of this boot into Datos
(/var/lib/helix-data/updatecheck.jsonl, which the host reads from the disk afterwards) and one line
on the serial console:

  which version runs, from which slot and boot entry (systemd-boot's LoaderEntrySelected and
  LoaderBootCountPath), the entries on the EFI system partition and the SHA-256 of each, and of
  each slot's kernel and initrd there; where /var/lib/helix, /var/lib/private and /home come
  from; what was learned (its SHA-256), the desktop's file of G4, the keyboard layout and the
  time zone; what helix-update-report said, and what the desktop's /system says of it.

With the helix.update credential (QEMU: -smbios type=11,value=io.systemd.credential:helix.update=
/dev/vdb /dev/vdc), it then updates from each of those disks, unless that version was asked for
already, with `helix-update`, and restarts once what it said is written (with `--reboot`, the
restart stopped this service before it could write it). Before an update it sets a password on the desktop
(J3: it has to be kept); the boot that comes after the update checks it opens the desktop, and
takes it away again, so that the boot tests of the other hitos start unlocked.

Hito L: each boot also says what is under / (dm-verity), whether root can write in /usr, the
machine's identity, and whether what the boot before wrote in /etc and /var is still there; with
the helix.update-then=poweroff credential it powers off after an update instead of restarting."""

import glob
import hashlib
import json
import os
import re
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

SHELL = "http://127.0.0.1:8090"
FACTS = "/var/lib/helix-data/updatecheck.jsonl"
PASSWORD_MARK = "/var/lib/helix-data/updatecheck-password"
PASSWORD = "actualizar-J3"
LOCK_FILE = "/var/lib/private/helix-ui/lock.local.json"
VFS = "/var/lib/private/helix-ui/vfs.local.json"
G4_MARK = "/var/lib/helix/usercheck-g4"
EFIVARS = "/sys/firmware/efi/efivars"
LOADER = "4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"
GLOBAL = "8be4df61-93ca-11d2-aa0d-00e098032b8c"  # UEFI's own variables (SecureBoot)
# L4: what root writes into /etc and into /var (not Datos): gone on the next boot (hito L).
L4_MARKS = ("/etc/helix/l4-mark", "/var/cache/helix-l4-mark")


BOOT = "?"  # this boot's id, short: the test tells the boots apart by it


def say(text):
    line = f"HELIX-UPDATECHECK: boot {BOOT}: {text}"
    print(line, flush=True)
    with open("/dev/console", "w") as console:
        console.write(line + "\n")


def read(path, default=""):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return default


def sha(path):
    try:
        with open(path, "rb") as f:
            return hashlib.sha256(f.read()).hexdigest()
    except OSError:
        return None


def efivar(name):
    try:
        with open(f"{EFIVARS}/{name}-{LOADER}", "rb") as f:
            return f.read()[4:].decode("utf-16-le").rstrip("\0")
    except OSError:
        return None


def secure_boot():
    """K1: what the firmware and the kernel say of Secure Boot, and the kernel's lockdown."""
    try:
        with open(f"{EFIVARS}/SecureBoot-{GLOBAL}", "rb") as f:
            on = f.read()[4:5] == b"\x01"
    except OSError:
        on = None
    lockdown = re.search(r"\[(\w+)\]", read("/sys/kernel/security/lockdown"))
    kernel = [l for l in run("journalctl", "-k", "-b", "-o", "cat", "--no-pager").splitlines()
              if "Secure boot" in l or "locked down" in l]
    return {"secure_boot": on, "lockdown": lockdown.group(1) if lockdown else None, "kernel_said": kernel[:3]}


def run(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True).stdout.strip()


def slot_partition():
    """The running slot's partition: the root is its dm-verity device, the partition is under it,
    from sysfs (hito L; the same as /usr/lib/helix/slot.sh)."""
    root = run("findmnt", "-no", "SOURCE", "/")
    if not root.startswith(("/dev/mapper/", "/dev/dm-")):
        return root
    for d in sorted(glob.glob("/sys/block/dm-*")):
        if read(os.path.join(d, "dm", "name")) == os.path.basename(root) or "/dev/" + os.path.basename(d) == root:
            under = sorted(os.listdir(os.path.join(d, "slaves")))
            if under:
                return "/dev/" + under[0]
    return ""


def verity():
    """L1 and L4 (hito L): what is under / (the slot's dm-verity device, mounted read-only), whether
    root can write in /usr, the machine's identity, and whether what an earlier boot wrote in /etc
    and /var is still there (then this boot writes it again, for the next one to look)."""
    probe = "/usr/lib/helix/l1-probe"
    try:
        with open(probe, "w") as f:
            f.write("hito L\n")
        os.remove(probe)
        usr = "written"
    except OSError as e:
        usr = f"refused: {e.strerror}"
    left = [p for p in L4_MARKS if os.path.exists(p)]
    marked = []
    for p in L4_MARKS:
        try:
            with open(p, "w") as f:
                f.write(f"written by boot {BOOT}\n")
            marked.append(p)
        except OSError:
            pass
    slot = slot_partition()
    return {"root_source": run("findmnt", "-no", "SOURCE", "/"), "root_options": run("findmnt", "-no", "OPTIONS", "/"),
            "verity_table": run("dmsetup", "table", "helix-root"), "verity_status": run("dmsetup", "status", "helix-root"),
            "slot_partition": slot, "slot_label": run("blkid", "-o", "value", "-s", "PARTLABEL", slot),
            "slot_majmin": run("lsblk", "-dno", "MAJ:MIN", slot), "usr_write": usr,
            "etc_fs": run("findmnt", "-no", "FSTYPE", "/etc"), "var_fs": run("findmnt", "-no", "FSTYPE", "/var"),
            "machine_id": read("/etc/machine-id"), "left_from_before": left, "marked": marked}


def call(method, path, body=None):
    req = urllib.request.Request(SHELL + path, method=method, headers={"Content-Type": "application/json"},
                                 data=None if body is None else json.dumps(body).encode())
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.load(r)
    except urllib.error.HTTPError as e:
        return e.code, None
    except Exception:
        return 0, None


def wait_shell():
    for _ in range(600):
        if call("GET", "/lock")[0] == 200:
            return True
        time.sleep(1)
    return False


def g4():
    token = read(G4_MARK)
    if not token:
        return "no mark"
    try:
        tree = json.loads(read(VFS, "{}"))
    except ValueError:
        return "unreadable"
    kept = tree.get("tree", tree).get("Documentos", {}).get("prueba-G4.txt")
    return "there, unchanged" if kept == token else ("changed" if kept else "gone")


def facts(boot):
    status = json.loads(read("/run/helix-update/status.json", "null") or "null")
    entries = {os.path.basename(p): sha(p) for p in sorted(glob.glob("/efi/EFI/Linux/*.efi"))}
    esp = {p[len("/efi/"):]: sha(p) for p in sorted(glob.glob("/efi/EFI/BOOT/*"))}
    mounts = {m: run("findmnt", "-no", "SOURCE", m) for m in
              ("/var/lib/helix-data", "/var/lib/helix", "/var/lib/private", "/home", "/")}
    data_dev = re.sub(r"\[.*$", "", mounts["/var/lib/helix-data"])
    learned_now = "first boot: learning" in run("journalctl", "-b", "-u", "helix.service", "-o", "cat", "--no-pager")
    health = [l for l in run("journalctl", "-b", "-o", "cat", "--no-pager", "-t", "health.sh").splitlines()
              if l.startswith("HELIX-HEALTH")]
    return dict(boot, version=int(read("/etc/helix/version", "0") or 0), slot=(status or {}).get("slot"),
                selected=efivar("LoaderEntrySelected"), count_path=efivar("LoaderBootCountPath"),
                entries=entries, esp=esp, mounts=mounts, data_label=run("blkid", "-o", "value", "-s", "PARTLABEL", data_dev),
                learned=sha("/var/lib/helix/state.json"), learned_this_boot=learned_now, g4=g4(),
                keyboard=re.sub(r"(?s).*XKB_DEFAULT_LAYOUT=(\S+).*", r"\1", read("/etc/helix/keyboard.conf")),
                zone=os.path.realpath("/etc/localtime").replace("/usr/share/zoneinfo/", ""),
                settings={n: read(f"/var/lib/helix-data/settings/{n}") for n in ("keyboard.conf", "timezone")},
                password_kept=sha(LOCK_FILE), update=(status or {}).get("update"), health=health,
                cmdline=read("/proc/cmdline"), esp_source=run("findmnt", "-no", "SOURCE", "/efi"),
                root_partuuid=run("blkid", "-o", "value", "-s", "PARTUUID", slot_partition()),
                data_partuuid=run("blkid", "-o", "value", "-s", "PARTUUID", data_dev),
                # Hito M: which version came up well in each slot, and what the rescue wrote.
                boot_good={s: read(f"/var/lib/helix-data/boot-good/{s}") or None for s in ("A", "B")},
                rescue_note=read("/efi/EFI/helix/rescue.json") or None,
                # Whether helix-boot-good ran, and what systemd said of its job (the probes of hito M:
                # a stop of the ESP's automounted mount cancelled it once).
                boot_good_unit=run("systemctl", "show", "helix-boot-good.service", "-p", "ActiveState,SubState,Result"),
                boot_good_journal=[l for l in run("journalctl", "-b", "-o", "cat", "--no-pager").splitlines()
                                   if "helix-boot-good" in l][:20],
                **secure_boot(), **verity())


def gpt_auto():
    """Why systemd's gpt-auto does not mount the ESP by itself (a finding of hito J): what its
    generator says in debug, as if /etc/fstab were empty. Only told, not judged."""
    with tempfile.TemporaryDirectory() as out:
        r = subprocess.run(["/usr/lib/systemd/system-generators/systemd-gpt-auto-generator", out, out, out],
                           capture_output=True, text=True, timeout=60,
                           env=dict(os.environ, SYSTEMD_LOG_LEVEL="debug", SYSTEMD_LOG_TARGET="console",
                                    SYSTEMD_FSTAB="/dev/null"))
        return {"code": r.returncode, "said": (r.stdout + r.stderr).strip().splitlines()[-25:],
                "units": sorted(os.listdir(out))}


def bundle_version(disk):
    with tempfile.TemporaryDirectory() as mnt:
        if subprocess.run(["mount", "-o", "ro", disk, mnt]).returncode != 0:
            return None
        try:
            return int(read(os.path.join(mnt, "version"), "0") or 0)
        finally:
            subprocess.run(["umount", mnt])


def record(entry):
    with open(FACTS, "a") as f:
        f.write(json.dumps(entry, ensure_ascii=False) + "\n")
    os.sync()  # the test may stop the machine as soon as it reads the console


def main():
    global BOOT
    boot = {"kind": "boot", "boot_id": read("/proc/sys/kernel/random/boot_id"), "time": int(time.time())}
    BOOT = boot["boot_id"][:8]
    shell = wait_shell()
    f = facts(boot)
    landed = (f["update"] or {}).get("state") in ("good", "failed", "rescued")
    # J3: the password set before the update opens the desktop after it; then it is taken away.
    # Hito M: with the helix.keep-password credential it stays, for the rescue's test (M4) to find
    # it still there after the rescue.
    creds = os.environ.get("CREDENTIALS_DIRECTORY")
    keep = bool(creds) and read(os.path.join(creds, "helix.keep-password")) == "1"
    if landed and os.path.exists(PASSWORD_MARK) and shell:
        f["password_opens"] = call("POST", "/unlock", {"password": PASSWORD})[0]
        if not keep:
            f["password_removed"] = call("POST", "/password", {"current": PASSWORD, "password": None})[0]
            os.remove(PASSWORD_MARK)
    code, system = call("GET", "/system")
    f["about"] = system if code == 200 else f"/system answered {code}"  # what «Acerca de este equipo» reads
    try:
        f["gpt_auto"] = gpt_auto()
    except (OSError, subprocess.SubprocessError) as e:
        f["gpt_auto"] = str(e)
    record(f)
    say(f"version {f['version']} from slot {f['slot']} (entry {f['selected']}, counting {f['count_path'] or 'none'}); "
        f"entries {' '.join(f['entries']) or 'none'}; learned again: {f['learned_this_boot']}; G4 file: {f['g4']}; "
        f"keyboard {f['keyboard'] or '-'}, zone {f['zone']}; update: {(f['update'] or {}).get('state')}"
        + (f"; the password opened the desktop ({f['password_opens']}) and was "
           + (f"taken away ({f['password_removed']})" if "password_removed" in f else "kept (helix.keep-password)")
           if "password_opens" in f else ""))

    creds = os.environ.get("CREDENTIALS_DIRECTORY")
    disks = read(os.path.join(creds, "helix.update")).split() if creds else []
    for disk in disks:
        version = bundle_version(disk)
        asked = json.loads(read("/var/lib/helix-data/update.json", "null") or "null") or {}
        if version is not None and asked.get("to") == version:
            say(f"{disk}: version {version} was asked for already: nothing to do")
            continue
        setting = version is not None and version > f["version"] and shell and not os.path.exists(LOCK_FILE)
        set_code = None
        if setting:
            set_code = call("POST", "/password", {"password": PASSWORD})[0]
            with open(PASSWORD_MARK, "w") as m:
                m.write("set before the update\n")
        # What is the person's right before the update, for the boot after it to compare.
        record({"kind": "before", "boot_id": boot["boot_id"], "disk": disk, "password_set": set_code,
                "password_kept": sha(LOCK_FILE), "learned": sha("/var/lib/helix/state.json"), "g4": g4()})
        say(f"{disk}: helix-update (its version {version}, this one {f['version']})")
        r = subprocess.run(["helix-update", disk], capture_output=True, text=True)
        record({"kind": "update", "boot_id": boot["boot_id"], "disk": disk, "version": version, "code": r.returncode,
                "said": r.stdout.strip().splitlines()})
        if r.returncode != 0 and setting:
            # Writing a slot can take longer than the idle lock: open the desktop, then take it away.
            opened = call("POST", "/unlock", {"password": PASSWORD})[0]
            removed = call("POST", "/password", {"current": PASSWORD, "password": None})[0]
            record({"kind": "password back", "boot_id": boot["boot_id"], "opened": opened, "removed": removed})
            os.remove(PASSWORD_MARK)
        if r.returncode == 0:
            # L3: with helix.update-then=poweroff, the machine stops instead, for the test to
            # change the slot it wrote before its first boot.
            if read(os.path.join(creds, "helix.update-then")) == "poweroff":
                say(f"{disk}: version {version} written: powering off before its first boot")
                subprocess.run(["systemctl", "poweroff"])
                return
            say(f"{disk}: version {version} written: restarting into it")
            subprocess.run(["systemctl", "reboot"])
            return
    say(f"done on version {f['version']}")


if __name__ == "__main__":
    main()
