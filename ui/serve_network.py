"""ampliacion.md, R2: the network, as the desktop sees it. Imported by serve.py, which hands it
GET and POST /network. Standard library only, and no program is run: it reads what R1 gives any
program (/sys/class/net, two ioctls, /proc/net/route, /etc/resolv.conf) and writes a proposal to
/dev/helix/proposals for the person to approve (P1).

  GET /network         {state, name, mac, on, cable, address, prefix, router, dns, pending,
                        can_propose}; state is none, off, unplugged, waiting or connected
  POST /network {on}   proposes `network on` (or off): 200 with its number, 501 where nothing
                       can be proposed

For the host (`serve.py --net-root DIR`) the same files are read under DIR, and since a tree of
files answers no ioctl, what SIOCGIFADDR and SIOCGIFNETMASK would say is in DIR/ioctl/<name>
("addr 10.0.2.15", "mask 255.255.255.0"). There DIR/dev/helix/proposals is a plain file, and a
proposal is appended to it as the kernel would tell it.
"""

import errno
import os
import socket
import struct

ROOT = None  # --net-root: a tree of files standing for the machine's (tests); None, the machine
ARPHRD_LOOPBACK = 772
IFF_UP = 0x1
SIOCGIFADDR = 0x8915
SIOCGIFNETMASK = 0x891B
WHY = "from the desktop"


def configure(net_root=None):
    global ROOT
    ROOT = net_root


def where(path):
    """`path` (absolute) on the machine, or under the test tree."""
    return os.path.join(ROOT, path.lstrip("/")) if ROOT else path


def read(path):
    """A file's text, or None if it cannot be read (an interface that is off says EINVAL of its
    carrier, as Linux)."""
    try:
        with open(where(path), encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return None


def card():
    """The first interface that is not the loopback, by name; None without one."""
    try:
        names = sorted(os.listdir(where("/sys/class/net")))
    except OSError:
        return None
    for name in names:
        kind = (read(f"/sys/class/net/{name}/type") or "").strip()
        if kind and kind != str(ARPHRD_LOOPBACK):
            return name
    return None


def ioctl_addresses(name):
    """The interface's IPv4 address and netmask, by SIOCGIFADDR and SIOCGIFNETMASK on an AF_INET
    socket; (None, None) without an address (EADDRNOTAVAIL)."""
    if ROOT:
        said = {}
        for line in (read(f"/ioctl/{name}") or "").splitlines():
            key, _, value = line.partition(" ")
            said[key] = value.strip()
        return said.get("addr"), said.get("mask")
    try:
        import fcntl
    except ImportError:  # not a Unix: no interfaces to ask
        return None, None
    request = struct.pack("16s24s", name.encode()[:15], b"")
    out = []
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        for code in (SIOCGIFADDR, SIOCGIFNETMASK):
            try:
                answer = fcntl.ioctl(s.fileno(), code, request)
            except OSError as e:
                if e.errno in (errno.EADDRNOTAVAIL, errno.ENODEV, errno.EINVAL):
                    return None, None
                raise
            out.append(socket.inet_ntoa(answer[20:24]))
    return out[0], out[1]


def prefix_of(mask):
    """How many ones the netmask has from the left (255.255.255.0: 24)."""
    bits = struct.unpack("!I", socket.inet_aton(mask))[0]
    n = 0
    while n < 32 and bits & (1 << (31 - n)):
        n += 1
    return n


def router(name):
    """The default route's gateway of interface `name`, from /proc/net/route (its Gateway is hex
    in the kernel's byte order, little-endian on x86)."""
    for line in (read("/proc/net/route") or "").splitlines()[1:]:
        f = line.split()
        if len(f) >= 3 and f[0] == name and f[1] == "00000000":
            try:
                gw = int(f[2], 16)
            except ValueError:
                continue
            if gw:
                return socket.inet_ntoa(struct.pack("<I", gw))
    return None


def dns():
    out = []
    for line in (read("/etc/resolv.conf") or "").splitlines():
        words = line.split()
        if len(words) >= 2 and words[0] == "nameserver":
            out.append(words[1])
    return out


def proposals():
    """Every proposal of /dev/helix/proposals: (number, its title's words, its state), oldest
    first; [] if there is no such file."""
    out = []
    for line in (read("/dev/helix/proposals") or "").splitlines():
        words = line.split()
        if len(words) >= 4 and words[0] == "proposal" and words[1].isdigit():
            out.append((int(words[1]), words[2:-1], words[-1]))
    return out


def pending(title):
    """The number of a pending proposal whose title is `title` (a list of words), or None."""
    for number, words, state in proposals():
        if words == title and state == "pending":
            return number
    return None


def can_propose():
    return os.path.exists(where("/dev/helix/proposals"))


def propose(text, title):
    """Writes the proposal `text` (its first line `title`, a list of words) to
    /dev/helix/proposals in one write, and reads from the same descriptor what the kernel kept of
    it: its number. A pending one with the same title is not made again. None where there is no
    such file (not a Hélix kernel)."""
    path = where("/dev/helix/proposals")
    if not os.path.exists(path):
        return None
    already = pending(title)
    if already is not None:
        return {"id": already, "again": True}
    if ROOT:
        number = len(proposals()) + 1
        with open(path, "a", encoding="utf-8", newline="\n") as f:
            f.write(f"proposal {number} {' '.join(title)} pending\nby python3 {os.getpid()}\n"
                    f"why {text.splitlines()[1] if len(text.splitlines()) > 1 else ''}\nend\n")
        return {"id": number, "again": False}
    fd = os.open(path, os.O_RDWR)
    try:
        os.write(fd, text.encode("utf-8"))
        kept = os.read(fd, 8192).decode("utf-8", "replace")
    finally:
        os.close(fd)
    first = kept.split()
    number = int(first[1]) if len(first) > 1 and first[0] == "proposal" and first[1].isdigit() else None
    return {"id": number, "again": False}


def status():
    """What the network is now, for the tray and the panel."""
    out = {"state": "none", "name": None, "mac": None, "on": False, "cable": None, "address": None,
           "prefix": None, "router": None, "dns": [], "can_propose": can_propose()}
    wanted = {"on": pending(["network", "on"]), "off": pending(["network", "off"])}
    out["pending"] = "on" if wanted["on"] is not None else "off" if wanted["off"] is not None else None
    name = card()
    if name is None:
        return out
    base = f"/sys/class/net/{name}"
    try:
        flags = int((read(f"{base}/flags") or "0").strip(), 16)
    except ValueError:
        flags = 0
    carrier = (read(f"{base}/carrier") or "").strip()
    out.update(name=name, mac=(read(f"{base}/address") or "").strip() or None, on=bool(flags & IFF_UP),
               cable=True if carrier == "1" else False if carrier == "0" else None)
    if not out["on"]:
        out["state"] = "off"
        return out
    address, mask = ioctl_addresses(name)
    if address and mask:
        out.update(address=address, prefix=prefix_of(mask))
    out.update(router=router(name), dns=dns())
    if out["cable"] is False:
        out["state"] = "unplugged"
    elif not out["address"]:
        out["state"] = "waiting"
    else:
        out["state"] = "connected"
    return out


def get(_query):
    return 200, status()


def post(data):
    on = data.get("on")
    if not isinstance(on, bool):
        return 400, {"error": "on: true or false"}
    how = "on" if on else "off"
    made = propose(f"network {how}\n{WHY}\n", ["network", how])
    if made is None:
        return 501, {"error": "no person's channel here (/dev/helix/proposals): not Hélix's own kernel"}
    return 200, {"ok": True, "proposal": made["id"], "again": made["again"], "network": how}
