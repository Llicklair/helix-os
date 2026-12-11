"""Hito N18 (docs/nucleo.md): what kernel/n18.sh judges on the host, from the serial port of the
boot and the capture of each card (QEMU's filter-dump, headers only).

    n18.py file OUT              the file the machine outside serves on both networks (64 MiB, the
                                 same bytes every time); prints its SHA-256
    n18.py judge SERIAL SHA256 RTL8139.pcap VIRTIO.pcap
                                 N18.2 on the host: every download said the SHA-256 of the file
                                 served; each card's capture has only its own network (the
                                 RTL8139's 10.0.2.0/24, the virtio-net's 10.0.3.0/24), with its own
                                 program's downloads in it; and the two at once overlapped in time.
                                 0 if all of it holds
    n18.py compare HELIX.log LINUX.log
                                 N18.7: each download's time on Hélix and on Linux, one after the
                                 other and at once
"""

import hashlib
import re
import struct
import sys

SIZE = 64 << 20


def make(path):
    """64 MiB that are the same every time: SHA-256 in counter mode."""
    h = hashlib.sha256()
    with open(path, "wb") as f:
        for i in range(SIZE // 32):
            block = hashlib.sha256(b"helix-n18-%d" % i).digest()
            f.write(block)
            h.update(block)
    print(h.hexdigest())


def frames(path):
    """The IPv4 packets of a classic pcap: (source, destination, protocol, source port, payload
    bytes of TCP), from their headers (the capture keeps no more)."""
    data = open(path, "rb").read()
    if len(data) < 24:
        return
    endian = "<" if data[:4] in (b"\xd4\xc3\xb2\xa1", b"\x4d\x3c\xb2\xa1") else ">"
    at = 24
    while at + 16 <= len(data):
        _, _, incl, _ = struct.unpack(endian + "IIII", data[at:at + 16])
        f = data[at + 16:at + 16 + incl]
        at += 16 + incl
        if len(f) < 34 or f[12:14] != b"\x08\x00":
            continue
        ip = f[14:]
        ihl = (ip[0] & 15) * 4
        total = struct.unpack(">H", ip[2:4])[0]
        src, dst, proto = ip[12:16], ip[16:20], ip[9]
        sport, payload = 0, 0
        if proto == 6 and len(ip) >= ihl + 13:
            sport = struct.unpack(">H", ip[ihl:ihl + 2])[0]
            payload = total - ihl - (ip[ihl + 12] >> 4) * 4
        yield src, dst, proto, sport, payload


def card(path, net, other):
    """What one card's capture says: packets of the other network on it, and the bytes the
    machine outside (port 8000) sent to the guest."""
    strays = served = packets = 0
    for src, dst, _, sport, payload in frames(path):
        packets += 1
        for ip in (src, dst):
            if ip[:3] == other:
                strays += 1
        if src == net + b"\x02" and sport == 8000:
            served += payload
    return packets, strays, served


def judge(serial, sha, rtl, virtio):
    bad = []
    text = open(serial, "rb").read().decode("utf-8", "replace").replace("\r", "")
    sums = re.findall(r"^N18 (\w+) (wget|curl\.exe) sha256 (\S*)", text, re.M)
    wrong = [f"{label} {who}" for label, who, got in sums if got != sha]
    print(f"[n18] {len(sums)} downloads said their SHA-256; not the file's: {wrong or 'none'}")
    if not sums or wrong:
        bad.append("a download is not the file served")
    two, three = b"\x0a\x00\x02", b"\x0a\x00\x03"
    for name, path, net, other, who in (("the RTL8139", rtl, two, three, "wget"),
                                       ("the virtio-net", virtio, three, two, "curl.exe")):
        packets, strays, served = card(path, net, other)
        rounds = sum(1 for _, w, _ in sums if w == who)
        print(f"[n18] {name}: {packets} packets; {strays} of the other network; "
              f"{served / (1 << 20):.1f} MiB from port 8000 to the guest ({rounds} downloads of {who} said)")
        if strays:
            bad.append(f"{name}'s cable carried the other network")
        if rounds and served < rounds * SIZE:
            bad.append(f"{name}'s cable did not carry {who}'s downloads")
    times = {}
    for label, who, start, end in re.findall(r"^N18-MEASURED (\w+) (wget|curl\.exe) ([\d.]+) ([\d.]+)", text, re.M):
        times[(label, who)] = (float(start), float(end))
        print(f"[n18] N18.7 (development): {label} {who}: {float(end) - float(start):.2f} s")
    a, b = times.get(("both", "wget")), times.get(("both", "curl.exe"))
    overlap = a is not None and b is not None and max(a[0], b[0]) < min(a[1], b[1])
    print(f"[n18] the two downloads at once overlapped in time: {'yes' if overlap else 'NO'}")
    if not overlap:
        bad.append("the two downloads did not overlap")
    print(f"[n18] on the host: {'BAD: ' + '; '.join(bad) if bad else 'every download whole, each by its own card'}")
    return 1 if bad else 0


def measured(path):
    text = open(path, "rb").read().decode("utf-8", "replace").replace("\r", "")
    return {(label, who): float(end) - float(start)
            for label, who, start, end in re.findall(r"^N18-MEASURED (\w+) (wget|curl\.exe) ([\d.]+) ([\d.]+)", text, re.M)}


def compare(helix, linux):
    h, l = measured(helix), measured(linux)
    print("[n18] N18.7, the same machine, seconds for 64 MiB (Hélix | Linux 6.8.0-155):")
    for key in (("each", "wget"), ("each", "curl.exe"), ("both", "wget"), ("both", "curl.exe")):
        a, b = h.get(key), l.get(key)
        cell = lambda t: f"{t:.2f} s ({64 / t:.1f} MiB/s)" if t else "-"  # noqa: E731
        print(f"[n18]   {key[0]:5} {key[1]:9} {cell(a):22} | {cell(b)}")
    return 0


if __name__ == "__main__":
    if sys.argv[1] == "file":
        make(sys.argv[2])
    elif sys.argv[1] == "judge":
        sys.exit(judge(*sys.argv[2:6]))
    elif sys.argv[1] == "compare":
        sys.exit(compare(sys.argv[2], sys.argv[3]))
