#!/usr/bin/env python3
"""ampliacion.md, R2 and S2: the desktop's settings asked of the shell server (ui/serve.py at
127.0.0.1:8090) as the page asks them, on Hélix, for tests_settings.rs. Python's standard library;
on the disk at /usr/share/helix/settings-check.py.

  settings-check.py wait SECONDS          until serve.py answers: "serving"
  settings-check.py network [PHASE]       GET /network; with PHASE, as "S2-NET PHASE {json}" (r2.py)
  settings-check.py propose on|off        POST /network
  settings-check.py until STATE SECONDS   until GET /network says STATE
  settings-check.py about SECONDS         GET /system against /proc: "S2.4 PASS" or "S2.4 FAIL ..."
  settings-check.py zone ZONE             POST /time {zone}
  settings-check.py clock                 what the bar's clock shows: "bar HH:MM" (GET /time)
  settings-check.py volume N              POST /sound {volume: N, muted: false}
  settings-check.py power ACTION          POST /power {action}
"""
import json
import sys
import time
import urllib.error
import urllib.request

BASE = "http://127.0.0.1:8090"


def call(method, path, body=None, timeout=30):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(BASE + path, data=data, method=method, headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"{}")


def read(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read()
    except OSError:
        return ""


def wait(seconds):
    end = time.time() + seconds
    while time.time() < end:
        try:
            if call("GET", "/lock", timeout=5)[0] == 200:
                print("serving")
                return 0
        except OSError:
            pass
        time.sleep(1)
    print("not serving")
    return 1


def network(phase=None):
    code, body = call("GET", "/network")
    text = json.dumps(body, sort_keys=True)
    print(f"S2-NET {phase} {text}" if phase else text)
    return 0 if code == 200 else 1


def until(state, seconds):
    end = time.time() + seconds
    body = {}
    while time.time() < end:
        body = call("GET", "/network")[1]
        if body.get("state") == state:
            break
        time.sleep(1)
    print(json.dumps(body, sort_keys=True))
    return 0 if body.get("state") == state else 1


def about(seconds):
    """GET /system against /proc: the same CPU (model name), the same memory (MemTotal) and the
    same volumes (/proc/helix/disk's blocks, of 4 KiB)."""
    end = time.time() + seconds
    while time.time() < end and "volume system" not in read("/proc/helix/disk"):
        time.sleep(1)
    code, s = call("GET", "/system")
    model = next((line.split(":", 1)[1].strip() for line in read("/proc/cpuinfo").splitlines()
                  if line.split(":", 1)[0].strip() == "model name"), None)
    total = next((int(line.split()[1]) * 1024 for line in read("/proc/meminfo").splitlines()
                  if line.startswith("MemTotal:")), None)
    volumes = {}
    for line in read("/proc/helix/disk").splitlines():
        w = line.split()
        if len(w) == 6 and w[0] == "volume":
            volumes[w[1]] = (int(w[3]) * 4096, int(w[5]) * 4096)
    shown = {v["path"]: (v["total"], v["free"]) for v in s.get("volumes", [])}
    want = {"/": volumes.get("system")}
    if "data" in volumes:
        want["/home"] = volumes["data"]
    # The data volume's free blocks may change between two reads: its size, exactly; what is
    # free, within 1 MiB.
    same_volumes = set(shown) == set(want) and all(
        want[p] and shown[p][0] == want[p][0] and abs(shown[p][1] - want[p][1]) <= 1 << 20 for p in want)
    checks = {"cpu": s.get("cpu") == model and model is not None, "memory": s.get("memory_total") == total,
              "volumes": same_volumes, "own": s.get("own") is True and s.get("system") == "Hélix"}
    print(f"S2 about: {json.dumps(s, sort_keys=True)}")
    print(f"S2 proc: model name {model!r}, MemTotal {total}, volumes {volumes}")
    good = code == 200 and all(checks.values())
    print(f"S2.4 {'PASS' if good else 'FAIL'} " + ", ".join(f"{k} {'yes' if v else 'NO'}" for k, v in checks.items()))
    return 0 if good else 1


def clock():
    """The bar's clock as the page draws it (datetime.js): the machine's time plus the zone's
    offset, as UTC; with no offset, the zone's own (not expected on Hélix)."""
    _, t = call("GET", "/time")
    now = time.time()
    if t.get("offset_s") is None:
        print(f"bar none (no offset for {t.get('zone')})")
        return 1
    print("bar " + time.strftime("%H:%M", time.gmtime(now + t["offset_s"])))
    print(f"S2 time: {json.dumps(t, sort_keys=True)[:400]}")
    return 0


def main():
    a = sys.argv[1:]
    if a[:1] == ["wait"] and len(a) == 2:
        return wait(int(a[1]))
    if a[:1] == ["network"]:
        return network(a[1] if len(a) > 1 else None)
    if a[:1] == ["propose"] and len(a) == 2:
        code, body = call("POST", "/network", {"on": a[1] == "on"})
        print(json.dumps(body))
        return 0 if code == 200 else 1
    if a[:1] == ["until"] and len(a) == 3:
        return until(a[1], int(a[2]))
    if a[:1] == ["about"] and len(a) == 2:
        return about(int(a[1]))
    if a[:1] == ["zone"] and len(a) == 2:
        code, body = call("POST", "/time", {"zone": a[1]})
        print(json.dumps(body))
        return 0 if code == 200 else 1
    if a == ["clock"]:
        return clock()
    if a[:1] == ["volume"] and len(a) == 2:
        code, body = call("POST", "/sound", {"volume": int(a[1]), "muted": False})
        print(json.dumps(body))
        return 0 if code == 200 else 1
    if a[:1] == ["power"] and len(a) == 2:
        code, body = call("POST", "/power", {"action": a[1]})
        print(json.dumps(body))
        return 0 if code == 200 else 1
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
