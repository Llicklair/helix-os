"""ampliacion.md, S2: the system's settings, for the shell server. Imported by serve.py, which hands
it these routes; standard library only, and no program is run: it talks over sockets (the sound
server's, helix-launch's, helix-time's), reads files (/proc, /etc/helix/version, the zone files)
and writes a proposal to /dev/helix/proposals.

  GET  /sound           {available, volume, muted}
  POST /sound           {volume?, muted?}: helix-sound's volume, kept for this person too
  POST /sound/test      a sound to try it: 0.4 s at 440 Hz and 0.4 s at 660 Hz
  GET  /time            the person's zone, its offset now, when it changes, and the network time
  POST /time            {zone} the person's zone; {sync: true|false} proposes `clock sync on|off`
  POST /power           {action: poweroff|reboot}: through helix-launch (E1), or Hélix Live's unit
  GET  /system          what this machine is (on Hélix's own kernel, from /proc and /proc/helix)
  GET  /processes       every process of /proc: its name, user, state and memory

For the host: --proc-root DIR reads /proc, /etc/passwd and /etc/helix/version under DIR;
--zoneinfo DIR, the zone files there; --home DIR, where the person's zone is kept.
"""

import json
import math
import os
import shutil
import socket
import struct
import threading
import time

import serve_network

PROC_ROOT = None
UPDATE_STATUS = "/run/helix-update/status.json"
STATE_DIR = None
HOME = None
POWER_DIR = None
ZONES = {}
SOUND_SOCKET = "/tmp/helix/sound.sock"
LAUNCH_SOCKET = "/tmp/helix/launch.sock"
TIME_SOCKET = "/tmp/helix/time.sock"
POWER_ACTIONS = ("poweroff", "reboot")
# L1 (docs/ampliacion.md, its note on the system's services): in a person's session the sockets of
# helix-launch and helix-time are the system account's, and the session asks them through
# helix-session (serve_session.broker), which checks what may go. serve.py sets it there.
BROKER = None
# And helix-sound's socket is too: there a connection to it comes from the session (a function
# that gives a connected descriptor, or None). serve.py sets it there.
SOUND_FD = None
# The sound server's control (helix_sound::VOLUME_MAGIC) and what it plays.
HVOL, HSND = b"HVOL", b"HSND"
RATE = 48000
# How often the network time is asked for, at most (helix-time keeps itself in time meanwhile).
SYNC_EVERY_S = 3600


def configure(proc_root=None, update_status=None, state_dir=None, home=None, power_dir=None, zones=None,
              zoneinfo_dir=None, sound_socket=None, launch_socket=None, time_socket=None):
    global PROC_ROOT, UPDATE_STATUS, STATE_DIR, HOME, POWER_DIR, ZONES, SOUND_SOCKET, LAUNCH_SOCKET, TIME_SOCKET
    PROC_ROOT = proc_root
    UPDATE_STATUS = update_status or UPDATE_STATUS
    STATE_DIR = state_dir
    POWER_DIR = power_dir
    ZONES = dict(zones or {})
    SOUND_SOCKET = sound_socket or SOUND_SOCKET
    LAUNCH_SOCKET = launch_socket or LAUNCH_SOCKET
    TIME_SOCKET = time_socket or TIME_SOCKET
    # The person's home: given (tests), or HOME on Hélix's own kernel (L1 starts this server as the
    # person). Never the home of a developer's machine running the prototype.
    HOME = home or (os.environ.get("HOME") if own_kernel() and not PROC_ROOT else None)
    if zoneinfo_dir:
        import zoneinfo
        zoneinfo.reset_tzpath(to=[os.path.abspath(zoneinfo_dir)])
        zoneinfo.ZoneInfo.clear_cache()
    ZONE_CACHE.clear()
    zone = person_zone()
    if zone and hasattr(time, "tzset"):
        os.environ["TZ"] = zone
        time.tzset()
    # The person's volume, back on the sound server for this session.
    kept = stored_sound()
    if kept and sound_available_here():
        threading.Thread(target=restore_volume, args=(kept,), daemon=True).start()


def where(path):
    return os.path.join(PROC_ROOT, path.lstrip("/")) if PROC_ROOT else path


def read(path):
    try:
        with open(where(path), encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError, TypeError):
        return None


def write_atomically(path, text):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path + ".new", "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    os.replace(path + ".new", path)


def own_kernel():
    """Hélix's own kernel (its /proc/helix), not Hélix Live's Linux."""
    return os.path.exists(where("/proc/helix/system"))


def key_values(text):
    out = {}
    for line in text.splitlines():
        key, _, value = line.partition(" ")
        if key and not key.startswith("#"):
            out[key] = value.strip()
    return out


# --- About: what this machine is ------------------------------------------------------------------

def meminfo():
    out = {}
    for line in read("/proc/meminfo").splitlines():
        key, _, value = line.partition(":")
        if value.strip().endswith("kB"):
            out[key] = int(value.split()[0]) * 1024
    return out


def cpus():
    """The model name of each processor of /proc/cpuinfo."""
    out = []
    for line in read("/proc/cpuinfo").splitlines():
        key, _, value = line.partition(":")
        if key.strip() == "model name":
            out.append(value.strip())
    return out


def space(path):
    """(total, free for anyone) bytes of the volume `path` is on, or None."""
    full = where(path)
    try:
        if hasattr(os, "statvfs"):
            s = os.statvfs(full)
            return s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize
        u = shutil.disk_usage(full)
        return u.total, u.free
    except OSError:
        return None


def helix_volumes():
    """What /proc/helix/disk says of each volume (S2: lines `volume NAME blocks N free M`, blocks of
    4 KiB), by name."""
    out = {}
    for line in read("/proc/helix/disk").splitlines():
        w = line.split()
        if len(w) == 6 and w[0] == "volume" and w[2] == "blocks" and w[4] == "free":
            out[w[1]] = (int(w[3]) * 4096, int(w[5]) * 4096)
    return out


def volumes():
    """The volumes, each with its size and what is free: the system's (/) and, when it is another
    volume, /home's (V1's data volume)."""
    out = []
    root = space("/")
    if root:
        out.append({"name": "Sistema", "path": "/", "total": root[0], "free": root[1]})
    data_volume = "data" in helix_volumes()
    if not own_kernel():
        try:
            data_volume = os.stat(where("/home")).st_dev != os.stat(where("/")).st_dev
        except OSError:
            data_volume = False
    home = space("/home") if data_volume else None
    if home:
        out.append({"name": "Datos", "path": "/home", "total": home[0], "free": home[1]})
    return out


def system_info():
    """What this machine is, as its /proc tells it (not available off a Linux personality)."""
    if not os.path.exists(where("/proc/meminfo")):
        return {"available": False}
    mem = meminfo()
    names = cpus()
    try:
        uname = os.uname()
        hostname, kernel, machine = uname.nodename, uname.release, uname.machine
    except AttributeError:  # not a Unix (the host's tests)
        hostname, kernel, machine = "helix", "", "x86_64"
    vols = volumes()
    out = {
        "available": True,
        "own": own_kernel(),
        "hostname": hostname,
        "kernel": kernel,
        "machine": machine,
        "cpu": names[0] if names else machine,
        "cpus": len(names) or os.cpu_count(),
        "memory_total": mem.get("MemTotal", 0),
        "memory_available": mem.get("MemAvailable", 0),
        "volumes": vols,
        "disk_total": vols[0]["total"] if vols else 0,
        "disk_free": vols[0]["free"] if vols else 0,
        "uptime_s": float((read("/proc/uptime").split() or ["0"])[0]),
    }
    if out["own"]:
        # Hélix's own kernel: its name and version, and the commit its disk was made from.
        said = key_values(read("/proc/helix/system"))
        version = read("/etc/helix/version").strip()
        out.update(system="Hélix", version=version or None, kernel=said.get("kernel", "Hélix"), helix=slots(),
                   secure=secure_boot())
    else:
        release = dict(line.split("=", 1) for line in read("/etc/os-release").splitlines() if "=" in line)
        out.update(system=release.get("PRETTY_NAME", "").strip('"'), version=None, helix=read_json(UPDATE_STATUS))
    return out


def slots():
    """N19 (docs/nucleo.md): on a disk with two slots, the release that runs, its slot, and how the
    last update went, from the kernel's /dev/helix/slots, in the shape «Acerca de este equipo» had
    for Hélix Live's hito J; None from a medium or a disk with no slots."""
    said = dict(line.split(" ", 1) for line in read("/dev/helix/slots").splitlines() if " " in line)
    booted = said.get("booted", "-")
    if booted not in ("A", "B"):
        return None
    release = read("/etc/helix/release").strip() or "?"
    back = said.get("rolled-back", "").split()
    refused = said.get("refused", "").split()
    if len(refused) == 2:
        update = {"state": "refused", "text": f"La versión {refused[1]} no estaba firmada con tus claves: el equipo no "
                  f"la arrancó y siguió con la {release}. No se ha perdido nada tuyo."}
    elif len(back) >= 2 and back[2:] == ["well"]:
        # N21: a version that came up well before, and no longer does.
        update = {"state": "rolled-back", "text": f"La versión {back[1]} arrancaba bien, pero dejó de hacerlo en 3 "
                  f"intentos: el equipo volvió solo a la {release}. No se ha perdido nada tuyo."}
    elif len(back) >= 2:
        update = {"state": "rolled-back", "text": f"La versión {back[1]} no arrancó bien en 3 intentos: el equipo "
                  f"volvió solo a la {release}. No se ha perdido nada tuyo."}
    elif said.get("rescued") == "yes":
        update = {"state": "rescued", "text": f"El rescate escribió la versión {release} en esta ranura."}
    elif said.get("good") != booted:
        update = {"state": "trial", "text": f"La versión {release} se está probando: si no arranca bien, el equipo "
                  "vuelve solo a la anterior."}
    else:
        update = {"state": "good", "text": f"La versión {release} arrancó bien."}
    return {"version": release, "slot": booted, "update": update}


def secure_boot():
    """N20 (docs/nucleo.md): whether Secure Boot was on, and whose key signed the kernel that runs, from
    the kernel's /dev/helix/slots (what the loader said); None if the kernel does not say."""
    said = dict(line.split(" ", 1) for line in read("/dev/helix/slots").splitlines() if " " in line)
    if said.get("secure") not in ("on", "off"):
        return None
    return {"on": said["secure"] == "on", "signer": said.get("signer")}


SAMPLES = {}  # pid -> (CPU ticks, when): the CPU share is measured between two reads
SAMPLES_LOCK = threading.Lock()


def users():
    """uid -> name, from /etc/passwd."""
    out = {}
    for line in read("/etc/passwd").splitlines():
        f = line.split(":")
        if len(f) >= 3 and f[2].isdigit():
            out[f[2]] = f[0]
    return out


def processes():
    """Every process of the machine, from /proc/<pid>: its name, user, state, CPU and memory, and
    whether Hélix Live's immune system watches it (its cgroup is under helix.service)."""
    global SAMPLES
    if not os.path.isdir(where("/proc")) or not os.path.exists(where("/proc/meminfo")):
        return {"available": False}
    hz = os.sysconf("SC_CLK_TCK") if hasattr(os, "sysconf") else 100
    page = os.sysconf("SC_PAGE_SIZE") if hasattr(os, "sysconf") else 4096
    now = time.monotonic()
    names, out, fresh = users(), [], {}
    with SAMPLES_LOCK:
        for name in os.listdir(where("/proc")):
            if not name.isdigit():
                continue
            stat = read(f"/proc/{name}/stat")
            if ")" not in stat:
                continue  # it ended while being read
            comm = stat[stat.index("(") + 1:stat.rindex(")")]
            fields = stat[stat.rindex(")") + 2:].split()
            if len(fields) < 22:
                continue
            ticks = int(fields[11]) + int(fields[12])
            pid = int(name)
            fresh[pid] = (ticks, now)
            before = SAMPLES.get(pid)
            cpu = (ticks - before[0]) / hz / (now - before[1]) * 100 if before and now > before[1] else 0.0
            cgroup = read(f"/proc/{name}/cgroup").strip().rpartition("::")[2]
            helix = next((p for p in ("watched", "limited", "quarantine") if f"/helix.service/{p}" in cgroup), None)
            uid = next((line.split()[1] for line in read(f"/proc/{name}/status").splitlines() if line.startswith("Uid:")), "?")
            if uid not in names and not PROC_ROOT:
                try:  # Hélix Live: systemd's dynamic users are not in /etc/passwd
                    import pwd
                    names[uid] = pwd.getpwuid(int(uid)).pw_name
                except (KeyError, ValueError, ImportError):
                    names[uid] = uid
            out.append({"pid": pid, "name": comm, "state": fields[0], "cpu": round(cpu, 1),
                        "memory": int(fields[21]) * page, "user": names.get(uid, uid), "helix": helix})
        SAMPLES = fresh
    return {"available": True, "own": own_kernel(), "processes": out, "memory_total": meminfo().get("MemTotal", 0)}


# --- Sound: helix-sound's volume -------------------------------------------------------------------

def sound_available_here():
    return hasattr(socket, "AF_UNIX") and os.path.exists(SOUND_SOCKET)


def sound_connection(timeout):
    """A connection to the sound server: from the session (SOUND_FD) in a person's session, or
    the socket itself."""
    if SOUND_FD is not None:
        fd = SOUND_FD()
        if fd is None:
            raise OSError("the session gave no connection to the sound server")
        s = socket.socket(fileno=fd)
    else:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            s.settimeout(timeout)
            s.connect(SOUND_SOCKET)
        except OSError:
            s.close()
            raise
    s.settimeout(timeout)
    return s


def recv_exactly(s, n):
    data = b""
    while len(data) < n:
        part = s.recv(n - len(data))
        if not part:
            raise OSError("the sound server closed")
        data += part
    return data


def volume_request(order, volume=0, muted=False):
    """HVOL to the sound server: order 0 asks, 1 sets. (volume, muted), or None without a server."""
    if not sound_available_here():
        return None
    with sound_connection(5) as s:
        s.sendall(HVOL + struct.pack("<IHHI", order, volume, 1 if muted else 0, 0))
        status, got, mute = struct.unpack("<iHH", recv_exactly(s, 8))
    if status != 0:
        raise ValueError(f"the sound server said {status}")
    return got, bool(mute)


def stored_sound():
    v = read_json(os.path.join(STATE_DIR, "sound.local.json")) if STATE_DIR else None
    if isinstance(v, dict) and isinstance(v.get("volume"), int) and 0 <= v["volume"] <= 100:
        return {"volume": v["volume"], "muted": bool(v.get("muted"))}
    return None


def restore_volume(kept):
    """At the session's start: the person's volume, on the sound server (it may still be starting:
    tried for a minute)."""
    for _ in range(12):
        try:
            if volume_request(1, kept["volume"], kept["muted"]):
                return
        except (OSError, ValueError):
            pass
        time.sleep(5)


def sound_get(_query):
    try:
        got = volume_request(0)
    except (OSError, ValueError) as e:
        return 200, {"available": False, "why": str(e)}
    if got is None:
        return 200, {"available": False, "why": "no sound server on this machine"}
    return 200, {"available": True, "volume": got[0], "muted": got[1]}


def sound_post(data):
    volume, muted = data.get("volume"), data.get("muted")
    if volume is not None and (not isinstance(volume, int) or isinstance(volume, bool) or not 0 <= volume <= 100):
        return 400, {"error": "volume: 0 to 100"}
    if muted is not None and not isinstance(muted, bool):
        return 400, {"error": "muted: true or false"}
    try:
        now = volume_request(0)
        if now is None:
            return 503, {"error": "no sound server on this machine"}
        got = volume_request(1, now[0] if volume is None else volume, now[1] if muted is None else muted)
    except (OSError, ValueError) as e:
        return 503, {"error": f"the sound server: {e}"}
    if STATE_DIR:
        write_atomically(os.path.join(STATE_DIR, "sound.local.json"), json.dumps({"volume": got[0], "muted": got[1]}))
    return 200, {"ok": True, "available": True, "volume": got[0], "muted": got[1]}


def test_tone():
    """0.4 s at 440 Hz, then 0.4 s at 660 Hz, at 48000 Hz, 16 bits, stereo, with 10 ms to rise and
    to fall in each, at a third of the most."""
    frames = []
    for freq in (440, 660):
        n = int(RATE * 0.4)
        ramp = int(RATE * 0.01)
        for i in range(n):
            gain = min(1.0, i / ramp, (n - 1 - i) / ramp)
            v = round(32767 / 3 * gain * math.sin(2 * math.pi * freq * i / RATE))
            frames.append(struct.pack("<hh", v, v))
    return b"".join(frames)


def play(samples):
    """`samples` to the sound server, as helix-play does: its header, its answer, the samples, and
    the frames it took once they are written to the device."""
    with sound_connection(10) as s:
        s.sendall(HSND + struct.pack("<IHHI", RATE, 2, 16, 0))
        if struct.unpack("<i", recv_exactly(s, 4))[0] != 0:
            return
        s.sendall(samples)
        s.shutdown(socket.SHUT_WR)
        recv_exactly(s, 4)


def sound_test(_data):
    if not sound_available_here():
        return 503, {"error": "no sound server on this machine"}
    threading.Thread(target=lambda: _quietly(play, test_tone()), daemon=True).start()
    return 200, {"ok": True}


def _quietly(fn, *args):
    try:
        fn(*args)
    except (OSError, ValueError):
        pass


# --- The time: the person's zone, and the network's time --------------------------------------------

def zone_file():
    return os.path.join(HOME, ".config", "helix", "timezone") if HOME else None


def person_zone():
    """The person's zone: what their home keeps (~/.config/helix/timezone), or what the first
    boot's assistant chose (setup.local.json), or None."""
    path = zone_file()
    if path:
        try:
            with open(path, encoding="utf-8") as f:
                zone = f.read().strip()
            if zone:
                return zone
        except OSError:
            pass
    s = read_json(os.path.join(STATE_DIR, "setup.local.json")) if STATE_DIR else None
    zone = s.get("timezone") if isinstance(s, dict) else None
    return zone if isinstance(zone, str) and zone else None


def save_zone(zone):
    """Keeps the person's zone in their home, where the session (L1) reads it for TZ; and this
    server's own TZ follows it."""
    path = zone_file()
    if path:
        write_atomically(path, zone + "\n")
    if hasattr(time, "tzset"):
        os.environ["TZ"] = zone
        time.tzset()


ZONE_CACHE = {}  # zone -> (offset_s, abbr, next_change_ms, valid until ms)


def offset_of(zone, now_s):
    """(offset in seconds, its abbreviation) of `zone` at `now_s` (UTC seconds), from the zone files
    (zoneinfo, as `date` reads them); None without them."""
    import datetime
    import zoneinfo
    try:
        tz = zoneinfo.ZoneInfo(zone)
    except (zoneinfo.ZoneInfoNotFoundError, ValueError, OSError):
        return None
    local = datetime.datetime.fromtimestamp(now_s, datetime.timezone.utc).astimezone(tz)
    return int(local.utcoffset().total_seconds()), local.tzname()


def next_change(zone, now_s, offset):
    """When the offset of `zone` next changes, to the second, within a year and a half: a week at a
    time (no zone changes twice in a week), then halving: few looks at the zone files, which matters
    on an emulated machine. None if it does not."""
    step, t = 7 * 86400, now_s
    for _ in range(80):
        nxt = t + step
        o = offset_of(zone, nxt)
        if o and o[0] != offset:
            lo, hi = t, nxt
            while hi - lo > 1:
                mid = (lo + hi) // 2
                if offset_of(zone, mid)[0] == offset:
                    lo = mid
                else:
                    hi = mid
            return hi
        t = nxt
    return None


def zone_now(zone):
    now_ms = int(time.time() * 1000)
    hit = ZONE_CACHE.get(zone)
    if hit and now_ms < hit[3]:
        return hit[:3]
    now_s = now_ms // 1000
    o = offset_of(zone, now_s)
    if o is None:
        return None, None, None
    change = next_change(zone, now_s, o[0])
    ZONE_CACHE[zone] = (o[0], o[1], change * 1000 if change else None, change * 1000 if change else now_ms + 3600_000)
    return ZONE_CACHE[zone][:3]


LAST_SYNC = {"asked_s": 0.0, "said": None}


def sync_state():
    """Whether the person approved the network time (/proc/helix/system's clock_sync), when the
    kernel last moved the clock, and whether the network is on with an address."""
    said = key_values(read("/proc/helix/system"))
    net = key_values(read("/proc/helix/net"))
    clock_set = said.get("clock_set", "").split()
    wanted = None
    for how in ("on", "off"):
        if serve_network.pending(["clock", "sync", how]) is not None:
            wanted = how
    return {
        "available": "clock_sync" in said,
        "allowed": said.get("clock_sync") == "on",
        "network": net.get("on") == "yes" and net.get("address", "0.0.0.0") != "0.0.0.0",
        "set_ms": int(clock_set[0]) if clock_set and clock_set[0].isdigit() else None,
        "moved_ms": int(clock_set[1]) if len(clock_set) > 1 and clock_set[1].lstrip("-").isdigit() else None,
        "pending": wanted,
        "last": LAST_SYNC["said"],
    }


def ask_time(force=False):
    """helix-time, on its socket (it starts on demand): it puts the clock in time and says how. At
    most every SYNC_EVERY_S, unless `force`; only if the person allowed it."""
    if not hasattr(socket, "AF_UNIX") or not os.path.exists(TIME_SOCKET):
        return
    if not force and time.time() - LAST_SYNC["asked_s"] < SYNC_EVERY_S:
        return
    LAST_SYNC["asked_s"] = time.time()
    if BROKER is not None:
        line = (BROKER("time", "sync") or "error no answer through the session").strip()
        LAST_SYNC["said"] = {"time_ms": int(time.time() * 1000), "line": line[:300]}
        return
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(20)
            s.connect(TIME_SOCKET)
            s.sendall(b"sync\n")
            line = s.makefile("r", encoding="utf-8", errors="replace").readline().strip()
    except OSError as e:
        line = f"error {e}"
    LAST_SYNC["said"] = {"time_ms": int(time.time() * 1000), "line": line[:300]}


def time_get(_query):
    zone = person_zone() or "UTC"
    offset, abbr, change = zone_now(zone)
    sync = sync_state()
    if sync["allowed"] and sync["network"]:
        threading.Thread(target=ask_time, daemon=True).start()
    return 200, {"zone": zone, "label": ZONES.get(zone, zone), "zones": [[k, v] for k, v in ZONES.items()],
                 "offset_s": offset, "abbr": abbr, "next_change_ms": change, "now_ms": int(time.time() * 1000),
                 "kept": bool(zone_file()), "sync": sync, "can_propose": serve_network.can_propose()}


def time_post(data):
    if "zone" in data:
        zone = data.get("zone")
        if zone not in ZONES:
            return 400, {"error": "a time zone of the list"}
        if zone != "UTC" and offset_of(zone, int(time.time())) is None and not zone_files_missing():
            return 400, {"error": f"no zone file for {zone}"}
        save_zone(zone)
        return 200, {"ok": True, "zone": zone, "kept": bool(zone_file())}
    if "sync" in data:
        if not isinstance(data["sync"], bool):
            return 400, {"error": "sync: true or false"}
        how = "on" if data["sync"] else "off"
        made = serve_network.propose(f"clock sync {how}\nfrom the desktop: the clock in time by the network (SNTP)\n",
                                     ["clock", "sync", how])
        if made is None:
            return 501, {"error": "no person's channel here (/dev/helix/proposals): not Hélix's own kernel"}
        return 200, {"ok": True, "proposal": made["id"], "again": made["again"], "sync": how}
    if data.get("now") is True:
        sync = sync_state()
        if not (sync["allowed"] and sync["network"]):
            return 409, {"error": "the network time is not allowed, or the network is off"}
        ask_time(force=True)
        return 200, {"ok": True, "said": LAST_SYNC["said"]}
    return 400, {"error": "zone, sync or now"}


def zone_files_missing():
    """Python has no zone files at all here (the prototype on Windows): the page uses Intl."""
    import zoneinfo
    try:
        zoneinfo.ZoneInfo("UTC")
        return False
    except (zoneinfo.ZoneInfoNotFoundError, ValueError, OSError):
        return True


# --- Power ---------------------------------------------------------------------------------------

def power(data):
    action = data.get("action")
    if action not in POWER_ACTIONS:
        return 400, {"error": "the shell can only ask to power off or restart"}
    if POWER_DIR:
        # Hélix Live: a root unit carries it out (helix-power.path, hito G).
        write_atomically(os.path.join(POWER_DIR, "power"), action + "\n")
        return 200, {"ok": True, "action": action}
    if BROKER is not None:
        # A person's session (L1): helix-session takes it to helix-launch, if it is the session
        # in front.
        answer = (BROKER("launch", action) or "error no answer through the session").strip()
        if not answer.startswith("ok:"):
            return 503, {"error": f"helix-launch said: {answer}"}
        return 200, {"ok": True, "action": action, "said": answer}
    if hasattr(socket, "AF_UNIX") and os.path.exists(LAUNCH_SOCKET):
        # Hélix's own kernel (E1): helix-launch stops every service, then powers off or restarts.
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
                s.settimeout(5)
                s.connect(LAUNCH_SOCKET)
                s.sendall(action.encode() + b"\n")
                answer = s.makefile("r", encoding="utf-8", errors="replace").readline().strip()
        except OSError as e:
            return 503, {"error": f"helix-launch: {e}"}
        if not answer.startswith("ok:"):
            return 503, {"error": f"helix-launch said: {answer}"}
        return 200, {"ok": True, "action": action, "said": answer}
    return 501, {"error": "not a Hélix machine: nothing here can be powered off"}


GET = {"/sound": sound_get, "/time": time_get, "/system": lambda q: (200, system_info()),
       "/processes": lambda q: (200, processes())}
POST = {"/sound": sound_post, "/sound/test": sound_test, "/time": time_post, "/power": power}
