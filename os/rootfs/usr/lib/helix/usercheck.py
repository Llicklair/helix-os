#!/usr/bin/env python3
"""helix-usercheck.service (test image): after the boot self-test, asks the shell server
what the desktop shows, the way the desktop asks it, and compares it with the machine
(docs/sistema.md, hito G):

  G2  /system says what /proc and the kernel say;
  G3  /processes lists the real processes and marks the protected service as watched;
  G4  a file saved through /vfs is still there after a restart: written on the first boot
      that runs this, checked on the next one.
"""

import json
import os
import time
import urllib.request

SHELL = "http://127.0.0.1:8090"
MARK = "/var/lib/helix/usercheck-g4"  # the token the first boot saved, for the next one
FILE = "prueba-G4.txt"


def say(text):
    line = f"HELIX-USER: {text}"
    print(line, flush=True)
    with open("/dev/console", "w") as console:
        console.write(line + "\n")


def get(path):
    with urllib.request.urlopen(SHELL + path, timeout=10) as r:
        return json.load(r)


def put(path, value):
    req = urllib.request.Request(SHELL + path, data=json.dumps(value).encode(), method="PUT",
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=10) as r:
        return json.load(r)


def read(path):
    with open(path) as f:
        return f.read()


def system_check():
    s = get("/system")
    u = os.uname()
    mem = int(next(l for l in read("/proc/meminfo").splitlines() if l.startswith("MemTotal:")).split()[1]) * 1024
    disk = os.statvfs("/")
    release = dict(l.split("=", 1) for l in read("/etc/os-release").splitlines() if "=" in l)
    uptime = float(read("/proc/uptime").split()[0])
    checks = {
        "kernel": s.get("kernel") == u.release,
        "hostname": s.get("hostname") == u.nodename,
        "system": s.get("system") == release.get("PRETTY_NAME", "").strip('"'),
        "processors": s.get("cpus") == sum(1 for l in read("/proc/cpuinfo").splitlines() if l.startswith("processor")),
        "memory": s.get("memory_total") == mem,
        "disk": s.get("disk_total") == disk.f_blocks * disk.f_frsize,
        "uptime": abs(s.get("uptime_s", -1e9) - uptime) < 10,
    }
    wrong = [k for k, ok in checks.items() if not ok]
    say(f"G2 about this machine: kernel {s.get('kernel')}, {s.get('cpus')} processors, "
        f"{s.get('memory_total', 0) >> 20} MiB, disk {s.get('disk_total', 0) >> 20} MiB, up {s.get('uptime_s', 0):.0f} s: "
        + ("as /proc says" if not wrong else f"DIFFERENT in {', '.join(wrong)}"))
    return not wrong


def processes_check():
    get("/processes")  # the first read only starts the CPU measurement
    time.sleep(2)
    p = get("/processes")
    listed = {x["pid"]: x for x in p.get("processes", [])}
    real = {int(n) for n in os.listdir("/proc") if n.isdigit()}
    service = [int(n) for n in real if "service/app.py" in read_quietly(f"/proc/{n}/cmdline")]
    marked = [pid for pid in service if listed.get(pid, {}).get("helix") == "watched"]
    missing = len(real - set(listed))
    busy = sum(1 for x in listed.values() if x["cpu"] > 0)
    ok = bool(service) and marked == service and missing <= 5 and busy > 0
    say(f"G3 monitor: {len(listed)} processes listed, {len(real)} in /proc ({missing} not listed: started since); "
        f"the service ({service}) marked watched: {marked == service and bool(service)}; {busy} using CPU")
    return ok


def read_quietly(path):
    try:
        with open(path, "rb") as f:
            return f.read().replace(b"\0", b" ").decode(errors="replace")
    except OSError:
        return ""


def files_check():
    if not os.path.exists(MARK):
        token = read("/proc/sys/kernel/random/boot_id").strip()
        try:
            tree = get("/vfs")["tree"]
        except Exception:
            tree = {"Documentos": {}}
        tree.setdefault("Documentos", {})[FILE] = token
        put("/vfs", {"tree": tree})
        with open(MARK, "w") as f:
            f.write(token)
        say(f"G4 files: saved Documentos/{FILE} through the desktop's interface; the next boot checks it")
        return True
    token = read(MARK).strip()
    kept = get("/vfs")["tree"].get("Documentos", {}).get(FILE)
    say(f"G4 files: after the restart, Documentos/{FILE} is " + ("there, unchanged" if kept == token else f"{'changed' if kept else 'gone'}"))
    return kept == token


def main():
    for _ in range(900):
        if os.path.exists("/run/helix/selftest.done"):
            break
        time.sleep(1)
    for _ in range(120):
        try:
            get("/system")
            break
        except Exception:
            time.sleep(1)
    results = []
    for check in (system_check, processes_check, files_check):
        try:
            results.append(check())
        except Exception as e:
            say(f"{check.__name__} could not run: {e}")
            results.append(False)
    say("PASS" if all(results) else "FAIL")


if __name__ == "__main__":
    main()
