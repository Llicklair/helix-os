"""ampliacion.md, R2 and S2: trees of files standing for a Hélix machine's, for the host's tests
(settings_test.py and serve_system_test.py): its network as R1 gives it, its /proc as S2's kernel
gives it, and zone files. Standard library only."""

import os
import shutil
import struct

MAC = "52:54:00:12:34:56"


def write(root, path, text):
    full = os.path.join(root, path.lstrip("/"))
    os.makedirs(os.path.dirname(full), exist_ok=True)
    with open(full, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def network_tree(root, state):
    """A machine's network files in one of R2's five states, as R1's kernel gives them."""
    for part in ("sys", "proc/net", "etc/resolv.conf", "ioctl"):
        full = os.path.join(root, part)
        if os.path.isdir(full):
            shutil.rmtree(full)
        elif os.path.exists(full):
            os.remove(full)
    lo = "/sys/class/net/lo/"
    for name, value in (("type", "772"), ("flags", "0x9"), ("address", "00:00:00:00:00:00"), ("carrier", "1")):
        write(root, lo + name, value + "\n")
    write(root, "/proc/net/route", "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n")
    if state == "none":
        return
    eth = "/sys/class/net/eth0/"
    write(root, eth + "type", "1\n")
    write(root, eth + "address", MAC + "\n")
    write(root, eth + "flags", ("0x1002" if state == "off" else "0x1003") + "\n")
    if state != "off":
        write(root, eth + "carrier", ("0" if state == "unplugged" else "1") + "\n")
    if state == "connected":
        write(root, "/ioctl/eth0", "addr 10.0.2.15\nmask 255.255.255.0\n")
        # 10.0.2.2 as the kernel writes it: hex, its bytes in little-endian order.
        write(root, "/proc/net/route", "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n"
              "eth0\t00000000\t0202000A\t0003\t0\t0\t0\t00000000\t0\t0\t0\n"
              "eth0\t0002000A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n")
        write(root, "/etc/resolv.conf", "nameserver 10.0.2.3\n")


def proc_tree(root):
    """A Hélix machine's /proc, /etc/passwd and /etc/helix/version, as S2's kernel gives them."""
    write(root, "/proc/meminfo", "MemTotal:        1048576 kB\nMemFree:          524288 kB\nMemAvailable:     524288 kB\n")
    write(root, "/proc/uptime", "3725.50 0.00\n")
    write(root, "/proc/cpuinfo", "processor\t: 0\nvendor_id\t: GenuineIntel\ncpu family\t: 6\nmodel\t\t: 85\n"
          "model name\t: Intel(R) Xeon(R) CPU TEST @ 2.00GHz\nstepping\t: 7\nflags\t\t: fpu sse sse2\n\n")
    write(root, "/proc/helix/system", "kernel Hélix 0.1.0\nuptime_ms 3725500\nclock_sync off\n")
    write(root, "/proc/helix/disk", "started yes\ndriver virtio-blk\nbytes 2147483648\nrestarts 0\n"
          "volume system blocks 524288 free 131072\nvolume data blocks 16384 free 16000\n")
    write(root, "/proc/helix/net", "started yes\ndriver virtio-net\non no\ncable in\n")
    write(root, "/etc/helix/version", "07101b0\n")
    write(root, "/etc/passwd", "helix:x:1000:1000:Hélix:/wine:/bin/sh\nana:x:1001:1001:Ana:/home/ana:/bin/sh\n")
    os.makedirs(os.path.join(root, "home"), exist_ok=True)
    stat = "{pid} ({name}) {state} 1 {pid} {pid} 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 0 {vsize} {rss} 0\n"
    for pid, name, state, uid, rss in ((1, "helix-launch", "R", 1000, 300), (42, "python3.12", "R", 1001, 9000),
                                       (77, "linux-check", "T", 1001, 50)):
        write(root, f"/proc/{pid}/stat", stat.format(pid=pid, name=name, state=state, vsize=rss * 4096, rss=rss))
        write(root, f"/proc/{pid}/status", f"Name:\t{name}\nState:\t{state}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n")


def tzif(offset_s, abbr):
    """A TZif file (tzfile(5), version 2) of a zone that is always `offset_s` from UTC, with no
    transitions: its v1 block, its v2 block and its POSIX TZ footer."""
    chars = abbr.encode() + b"\0"
    counts = struct.pack(">6l", 0, 0, 0, 0, 1, len(chars))  # isut, isstd, leap, time, type, char
    body = struct.pack(">lbB", offset_s, 0, 0) + chars
    header = b"TZif2" + b"\0" * 15 + counts
    sign = "-" if offset_s >= 0 else "+"
    hours, minutes = divmod(abs(offset_s) // 60, 60)
    footer = f"\n<{abbr}>{sign}{hours}:{minutes:02d}\n".encode()
    return header + body + header + body + footer
