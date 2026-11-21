#!/usr/bin/env python3
"""Hito N15 (docs/nucleo.md): the host's side of kernel/n15.sh, with the standard library only.

  n15.py files <folder>
      What httpd serves on both systems (/usr/share/helix/www, kernel/n15-tree.sh): file1m,
      1 MiB of pseudo-random bytes (R4), and small, a few bytes (R8's small requests).
  n15.py serve <system> <serial log> <capture.pcap> <events.json>
      The machine outside, in the builder container, while one system boots (QEMU's user
      network: the guest is 10.0.2.15 and reaches the container's own addresses at 10.0.2.2):
      - HTTP on 0.0.0.0:8000: /file64, 64 MiB of pseudo-random bytes (R3), and /served, "no"
        until R4's clients are done, then "yes";
      - DNS on 0.0.0.0:53/udp: helix-prueba.lan is 10.0.2.2 (A); for that name any other type
        has no answer, and any other name is NXDOMAIN;
      - the serial log, watched: the host's time of the lines that matter, and how far the
        capture had got at each (R5's phases);
      - R4's clients: once the guest's httpd is up ("N15 server ready" on the serial port, or
        the guest's first ask for /served, whichever comes first) and answers, three clients at
        once get http://127.0.0.1:18080/file1m (QEMU's redirection to the guest's port 8080) and
        check its SHA-256; then R8's small requests, one after another; then /served says "yes";
      - R2's neighbour, 10.0.2.99 (MAC 52:54:00:00:00:99), on the guest's own wire: kernel/n15.sh
        puts the guest's card on a QEMU hub with the user network and a UDP tunnel of whole
        Ethernet frames (a dgram netdev: QEMU's end 127.0.0.1:18100, the neighbour's
        127.0.0.1:18101), which nothing else outside could reach. It answers the guest's ARP for
        itself, and a moment after "N15 ready" (in the quiet of the step "start") it asks for the
        guest's MAC by ARP and sends it three echo requests, and checks what comes back: the MAC,
        and each reply's id, sequence, payload and checksums.
      What it saw goes to events.json, at every change; it ends at SIGTERM.
  n15.py cpio <root folder> <init> <out.cpio>
      The initramfs of kernel/n15.sh's Linux: the folder's tree as it is (files, links,
      folders), /bin/sh a link to BusyBox, and the init.
  n15.py judge <hélix serial> <hélix events> <hélix pcap> <linux serial> <linux events> <linux pcap>
      R2, R3, R4, R5, R7 (its part on the wire) and R8: a line "N15 R<n> ...: PASS|FAIL (...)"
      each. Exits with 0 only if all of them pass.
"""
import hashlib
import http.client
import http.server
import json
import os
import re
import signal
import socket
import stat
import struct
import sys
import threading
import time

# The machine both systems are in (QEMU's user network, its defaults) and the guest's card.
GUEST = "10.0.2.15"
GATEWAY = "10.0.2.2"  # the container, as the guest sees it
QEMU_DNS = "10.0.2.3"
GUEST_MAC = bytes.fromhex("525400123456")  # kernel/n15.sh gives the card this address
NAME = "helix-prueba.lan"
HTTP_PORT = 8000
DNS_PORT = 53
GUEST_HTTP_PORT = 8080  # the guest's httpd
FORWARD = ("127.0.0.1", 18080)  # QEMU's redirection to it (hostfwd)
LAW_PORT = 25  # the port the law forbids (R6)
# R2's neighbour on the guest's wire (kernel/n15.sh's hub): its address and MAC, and the two ends
# of the UDP tunnel that QEMU's dgram netdev makes of the wire (QEMU's, the neighbour's).
NEIGHBOUR = "10.0.2.99"
NEIGHBOUR_MAC = bytes.fromhex("525400000099")
WIRE_QEMU = ("127.0.0.1", 18100)
WIRE_NEIGHBOUR = ("127.0.0.1", 18101)
BROADCAST = b"\xff" * 6
PING_ID = 0x4E15
PINGS = 3
NEIGHBOUR_AFTER = 0.3  # seconds after "N15 ready"

# What is served, from fixed seeds: the same bytes every time, anywhere.
FILE64_SIZE = 64 << 20
FILE1M_SIZE = 1 << 20
FILE64_SHA256 = "11244d579e6d34a63e0c106bc86d7d8de8547585ffccfba3cbe27d97e6079d52"
FILE1M_SHA256 = "74d6cff33d4a22c1ac896db3d62820e87a58476f0d57d632830a72bdcce1678b"
SMALL = b"Helix N15: a small file, for the small requests of R8.\n"

# R5: the step "start" leaves the network on with no program for 3 s; the host looks at how far
# the capture got this long after "N15 ready", in the middle of that quiet.
QUIET_AFTER = 1.5
# R8: the small requests, one after another: this many, or for this long at most.
SMALL_COUNT = 100
SMALL_SECONDS = 20.0


def file64():
    return hashlib.shake_256(b"helix n15 file64").digest(FILE64_SIZE)


def file1m():
    return hashlib.shake_256(b"helix n15 file1m").digest(FILE1M_SIZE)


def checked(data, want, what):
    got = hashlib.sha256(data).hexdigest()
    if got != want:
        raise SystemExit(f"[n15] {what}: SHA-256 {got}, and it was fixed as {want}")
    return data


# --- files -------------------------------------------------------------------------------


def files(folder):
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, "file1m"), "wb") as f:
        f.write(checked(file1m(), FILE1M_SHA256, "file1m"))
    with open(os.path.join(folder, "small"), "wb") as f:
        f.write(SMALL)
    print(f"[n15] {folder}: file1m ({FILE1M_SIZE} bytes, SHA-256 {FILE1M_SHA256}) and small ({len(SMALL)} bytes)")
    return 0


# --- the wire ----------------------------------------------------------------------------


def ip(b):
    return socket.inet_ntoa(bytes(b))


def mac_text(b):
    return bytes(b).hex(":")


def checksum(data):
    """The Internet checksum (RFC 1071): 0 over a header or message that carries its own."""
    if len(data) % 2:
        data += b"\0"
    s = sum(struct.unpack(f">{len(data) // 2}H", data))
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return ~s & 0xFFFF


def arp_frame(op, sha, spa, tha, tpa):
    """An Ethernet frame with an ARP request (op 1, broadcast) or reply (op 2, to `tha`)."""
    body = struct.pack(">HHBBH6s4s6s4s", 1, 0x0800, 6, 4, op, sha, socket.inet_aton(spa), tha, socket.inet_aton(tpa))
    return ((BROADCAST if op == 1 else tha) + sha + b"\x08\x06" + body).ljust(60, b"\0")


def ping_payload(seq):
    return (hashlib.sha256(b"helix n15 neighbour %d" % seq).digest() * 2)[:56]


def echo_frame(dst_mac, seq, payload):
    """The neighbour's echo request `seq` to the guest, as a frame to `dst_mac`."""
    icmp = struct.pack(">BBHHH", 8, 0, 0, PING_ID, seq) + payload
    icmp = icmp[:2] + struct.pack(">H", checksum(icmp)) + icmp[4:]
    header = struct.pack(">BBHHHBBH4s4s", 0x45, 0, 20 + len(icmp), seq, 0x4000, 64, 1, 0,
                         socket.inet_aton(NEIGHBOUR), socket.inet_aton(GUEST))
    header = header[:10] + struct.pack(">H", checksum(header)) + header[12:]
    return dst_mac + NEIGHBOUR_MAC + b"\x08\x00" + header + icmp


def read_arp(frame):
    if len(frame) < 42 or frame[12:14] != b"\x08\x06" or frame[14:20] != b"\x00\x01\x08\x00\x06\x04":
        return None
    return {"op": struct.unpack(">H", frame[20:22])[0], "sha": frame[22:28], "sender": ip(frame[28:32]),
            "tha": frame[32:38], "target": ip(frame[38:42]), "eth_src": frame[6:12]}


def read_ipv4(frame):
    if len(frame) < 34 or frame[12:14] != b"\x08\x00" or frame[14] >> 4 != 4:
        return None
    ihl = (frame[14] & 0x0F) * 4
    total = struct.unpack(">H", frame[16:18])[0]
    if ihl < 20 or total < ihl or len(frame) < 14 + total:
        return None
    return {"eth_src": frame[6:12], "proto": frame[23], "src": ip(frame[26:30]), "dst": ip(frame[30:34]),
            "ip_ok": checksum(frame[14:14 + ihl]) == 0, "body": frame[14 + ihl:14 + total]}


def guest_arp_reply(frame):
    """The guest's ARP reply to the neighbour, or None."""
    a = read_arp(frame)
    return a if a and a["op"] == 2 and a["sender"] == GUEST and a["target"] == NEIGHBOUR else None


def echo_reply(frame, seq):
    """The guest's echo reply `seq` to the neighbour (from the guest's card), or None."""
    p = read_ipv4(frame)
    if not p or p["proto"] != 1 or p["src"] != GUEST or p["dst"] != NEIGHBOUR or p["eth_src"] != GUEST_MAC:
        return None
    b = p["body"]
    if len(b) < 8 or b[0] != 0 or b[1] != 0 or struct.unpack(">HH", b[4:8]) != (PING_ID, seq):
        return None
    return {"payload": b[8:], "icmp_ok": checksum(b) == 0, "ip_ok": p["ip_ok"]}


class Neighbour:
    """R2's machine on the guest's own wire (see serve): 10.0.2.99, which QEMU's hub sends every
    frame of the wire to."""

    def __init__(self, outside):
        self.outside = outside
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8 << 20)
        self.sock.bind(WIRE_NEIGHBOUR)
        self.sock.settimeout(0.2)
        self.cond = threading.Condition()
        self.inbox = None  # while it waits for answers: the frames to it, (host time, frame)
        self.seen = self.answered = 0

    def send(self, frame):
        self.sock.sendto(frame, WIRE_QEMU)

    def recv(self):
        return self.sock.recv(65536)

    def wire(self):
        """Every frame on the wire: the guest's ARP for the neighbour answered, and what is for
        the neighbour (its MAC, or broadcast) kept while it waits for answers."""
        while not self.outside.stop.is_set():
            try:
                frame = self.recv()
            except socket.timeout:
                continue
            except OSError:
                return
            self.seen += 1
            if frame[0:6] not in (NEIGHBOUR_MAC, BROADCAST):
                continue
            a = read_arp(frame)
            if a and a["op"] == 1 and a["target"] == NEIGHBOUR and a["sender"] == GUEST:
                self.send(arp_frame(2, NEIGHBOUR_MAC, NEIGHBOUR, a["sha"], GUEST))
                self.answered += 1
                continue
            with self.cond:
                if self.inbox is not None:
                    self.inbox.append((time.time(), frame))
                    self.cond.notify_all()

    def wait(self, match, seconds):
        """The first kept frame match() says something of: (host time, what it said), or None."""
        end = time.time() + seconds
        with self.cond:
            while True:
                for i, (t, frame) in enumerate(self.inbox):
                    m = match(frame)
                    if m is not None:
                        del self.inbox[i]
                        return t, m
                left = end - time.time()
                if left <= 0:
                    return None
                self.cond.wait(left)

    def probe(self):
        """The guest's MAC by ARP (up to 3 tries, 1 s each), then PINGS echo requests to its
        card's MAC, each answered within 2 s: the reply's id, sequence, payload and checksums."""
        time.sleep(NEIGHBOUR_AFTER)
        with self.cond:
            self.inbox = []
        arp = {"attempts": 0, "sent": None, "reply": None, "mac": None, "eth_src": None}
        result = {"started": time.time(), "arp": arp, "pings": [], "done": False}
        # In the events from the start, and saved after each answer: a boot that ends first
        # still says how far it got.
        with self.outside.lock:
            self.outside.state["neighbour"] = result
        for _ in range(3):
            arp["attempts"] += 1
            arp["sent"] = time.time()
            self.send(arp_frame(1, NEIGHBOUR_MAC, NEIGHBOUR, bytes(6), GUEST))
            got = self.wait(guest_arp_reply, 1.0)
            if got:
                arp["reply"], arp["mac"], arp["eth_src"] = got[0], mac_text(got[1]["sha"]), mac_text(got[1]["eth_src"])
                break
        self.outside.save()
        for seq in range(1, PINGS + 1):
            payload = ping_payload(seq)
            p = {"seq": seq, "sent": time.time(), "reply": None, "rtt_ms": None, "right": False, "why": "no echo reply in 2 s"}
            self.send(echo_frame(GUEST_MAC, seq, payload))
            got = self.wait(lambda frame: echo_reply(frame, seq), 2.0)
            if got:
                t, r = got
                problems = [what for what, ok in (("another payload", r["payload"] == payload),
                                                  ("a wrong ICMP checksum", r["icmp_ok"]),
                                                  ("a wrong IP checksum", r["ip_ok"])) if not ok]
                p.update(reply=t, rtt_ms=(t - p["sent"]) * 1000, right=not problems, why=", ".join(problems) or None)
            with self.outside.lock:
                result["pings"].append(p)
            self.outside.save()
            time.sleep(0.2)
        with self.cond:
            self.inbox = None
        with self.outside.lock:
            result["answered_guest_arp"] = self.answered
            result["done"] = True
        self.outside.save()
        right = sum(p["right"] for p in result["pings"])
        print(f"[n15] {self.outside.system}: the neighbour {NEIGHBOUR}: ARP answered with {arp['mac'] or 'nothing'} "
              f"({arp['attempts']} asks); {right} of {PINGS} echo replies right ("
              + "; ".join(f"seq {p['seq']}: " + ", ".join(x for x in (f"{p['rtt_ms']:.1f} ms" if p["reply"] else "", p["why"] or "") if x)
                          for p in result["pings"]) + ")", flush=True)


# --- serve -------------------------------------------------------------------------------


class Outside:
    """What the machine outside saw, written to events.json at every change."""

    def __init__(self, system, serial, pcap, out):
        self.system, self.serial, self.pcap, self.out = system, serial, pcap, out
        self.lock = threading.Lock()
        self.stop = threading.Event()
        self.state = {
            "system": system,
            "started": time.time(),
            "events": {},
            "requests": [],
            "dns": [],
            "clients": [],
            "clients_trigger": None,
            "small": None,
            "served": False,
            "neighbour": None,
        }
        self.clients_started = False
        self.neighbour = None

    def save(self):
        with self.lock:
            text = json.dumps(self.state, indent=1)
        tmp = self.out + ".tmp"
        with open(tmp, "w") as f:
            f.write(text)
        os.replace(tmp, self.out)

    def pcap_size(self):
        try:
            return os.path.getsize(self.pcap)
        except OSError:
            return 0

    def event(self, name, line=None):
        """The first time `name` happens: the host's time, and how far the capture had got."""
        with self.lock:
            if name in self.state["events"]:
                return
            self.state["events"][name] = {"t": time.time(), "pcap": self.pcap_size(), "line": line}
        print(f"[n15] {self.system}: {name}" + (f": {line}" if line else ""), flush=True)
        self.save()

    def note(self, key, value):
        with self.lock:
            self.state[key].append(value)
        self.save()

    def start_clients(self, why):
        with self.lock:
            if self.clients_started:
                return
            self.clients_started = True
            self.state["clients_trigger"] = why
        threading.Thread(target=self.clients, daemon=True).start()

    def clients(self):
        """R4: three clients at once, each http://127.0.0.1:18080/file1m and its SHA-256; then
        R8's small requests; then /served says yes."""
        # First, until httpd answers (a connection the guest refuses, QEMU closes): so that the
        # three start together, when it is up.
        probe = get(FORWARD, "/small", retry=30)
        with self.lock:
            self.state["probe"] = probe
        barrier = threading.Barrier(3)
        results = [None] * 3

        def one(i):
            barrier.wait()
            results[i] = get(FORWARD, "/file1m", retry=10)

        threads = [threading.Thread(target=one, args=(i,)) for i in range(3)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        with self.lock:
            self.state["clients"] = results
        self.save()
        print(f"[n15] {self.system}: R4's clients: " + "; ".join(
            f"{r['status']} {r['bytes']} bytes {r['sha256'][:12]}... in {r['end'] - r['sent']:.3f} s"
            + (f" ({r['attempts']} attempts)" if r["attempts"] > 1 else "") + (f" {r['error']}" if r["error"] else "")
            for r in results), flush=True)
        # R8: small requests to httpd, one after another, each on a connection of its own.
        start = time.time()
        count = ok = 0
        while count < SMALL_COUNT and time.time() - start < SMALL_SECONDS:
            r = get(FORWARD, "/small", keep=True)
            count += 1
            ok += r["status"] == 200 and r["body"] == SMALL
        seconds = time.time() - start
        with self.lock:
            self.state["small"] = {"count": count, "ok": ok, "seconds": seconds}
            self.state["served"] = True
        self.save()
        print(f"[n15] {self.system}: R8's small requests: {ok} of {count} right, in {seconds:.3f} s", flush=True)

    def watch(self):
        """The serial log, every 20 ms: the lines that matter, with the host's time."""
        offset, partial = 0, b""
        ready_at = None
        while not self.stop.is_set():
            if os.path.exists(self.serial):
                self.event("qemu")
                with open(self.serial, "rb") as f:
                    f.seek(offset)
                    data = f.read()
                offset += len(data)
                *lines, partial = (partial + data).split(b"\n")
                for raw in lines:
                    line = raw.strip(b"\r").decode("utf-8", "replace")
                    if line.startswith("HELIX-KERNEL") or line.startswith("HELIX-N15-LINUX"):
                        self.event("kernel", line)
                    if "N15 network:" in line:
                        self.event("up", line)
                    if line.startswith("HELIX-KERNEL: PASS") or line.startswith("HELIX-KERNEL: FAIL"):
                        self.event("verdict", line)
                    for name, text in (("ready", "N15 ready"), ("start", "N15 start"), ("server ready", "N15 server ready"),
                                       ("served", "N15 server served"), ("end", "N15 end")):
                        if line == text:
                            self.event(name, line)
                    if line == "N15 ready" and ready_at is None:
                        ready_at = time.time()
                        if self.neighbour:
                            threading.Thread(target=self.neighbour.probe, daemon=True).start()
                    if line == "N15 server ready":
                        self.start_clients("serial")
            if ready_at is not None and time.time() >= ready_at + QUIET_AFTER:
                self.event("quiet")
            time.sleep(0.02)

    def dns(self, sock):
        sock.settimeout(0.5)
        while not self.stop.is_set():
            try:
                query, peer = sock.recvfrom(2048)
            except socket.timeout:
                continue
            except OSError:
                return
            reply, name, qtype, rcode = dns_answer(query)
            if reply is not None:
                sock.sendto(reply, peer)
            self.note("dns", {"t": time.time(), "from": f"{peer[0]}:{peer[1]}", "name": name, "type": qtype, "rcode": rcode})


def get(where, path, retry=1, keep=False):
    """One GET on a connection of its own: what came, when, and its SHA-256. A connection the
    guest refused (QEMU then closes it) is tried again, a second later, up to `retry` times in all."""
    r = {"path": path, "attempts": 0, "sent": None, "first": None, "end": None, "status": None,
         "bytes": 0, "sha256": "", "error": None}
    body = bytearray()
    for _ in range(int(retry)):
        r["attempts"] += 1
        r["first"] = r["status"] = None
        h = hashlib.sha256()
        body.clear()
        try:
            c = http.client.HTTPConnection(*where, timeout=60)
            r["sent"] = time.time()
            c.request("GET", path)
            resp = c.getresponse()
            r["status"] = resp.status
            n = 0
            while True:
                b = resp.read(65536)
                if not b:
                    break
                if r["first"] is None:
                    r["first"] = time.time()
                h.update(b)
                n += len(b)
                if keep:
                    body += b
            r["end"] = time.time()
            r["bytes"], r["sha256"], r["error"] = n, h.hexdigest(), None
            c.close()
            break
        except (OSError, http.client.HTTPException) as e:
            r["end"] = time.time()
            r["error"] = f"{type(e).__name__}: {e}"
            time.sleep(1)
    if keep:
        r["body"] = bytes(body)
    return r


def dns_answer(query):
    """The answer to one DNS query: (reply bytes or None, name, type, rcode)."""
    if len(query) < 12:
        return None, "", 0, None
    qid, flags, qdcount = struct.unpack(">HHH", query[:6])
    if flags & 0x8000 or qdcount != 1:
        return None, "", 0, None
    at, labels = 12, []
    try:
        while query[at]:
            n = query[at]
            if n & 0xC0:
                return None, "", 0, None
            labels.append(query[at + 1:at + 1 + n])
            at += 1 + n
        at += 1
        qtype, qclass = struct.unpack(">HH", query[at:at + 4])
    except (IndexError, struct.error):
        return None, "", 0, None
    at += 4
    name = b".".join(labels).decode("ascii", "replace").lower()
    opcode = (flags >> 11) & 0xF
    answers = b""
    count = 0
    if opcode != 0:
        rcode = 4  # not implemented
    elif name == NAME:
        rcode = 0
        if qtype in (1, 255) and qclass in (1, 255):
            answers = b"\xc0\x0c" + struct.pack(">HHIH", 1, 1, 60, 4) + socket.inet_aton(GATEWAY)
            count = 1
    else:
        rcode = 3  # NXDOMAIN
    out_flags = 0x8000 | (opcode << 11) | 0x0400 | (flags & 0x0100) | 0x0080 | rcode
    header = struct.pack(">HHHHHH", qid, out_flags, 1, count, 0, 0)
    return header + query[12:at] + answers, name, qtype, rcode


def serve(system, serial, pcap, out):
    outside = Outside(system, serial, pcap, out)
    data64 = checked(file64(), FILE64_SHA256, "file64")
    view = memoryview(data64)

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            t0 = time.time()
            sent, error = 0, None
            if self.path == "/file64":
                body = view
            elif self.path == "/served":
                # The guest asks once its httpd is up: R4's clients may start.
                outside.start_clients("served")
                body = b"yes\n" if outside.state["served"] else b"no\n"
            else:
                body = None
            try:
                if body is None:
                    self.send_error(404)
                else:
                    self.send_response(200)
                    self.send_header("Content-Type", "application/octet-stream" if self.path == "/file64" else "text/plain")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    for at in range(0, len(body), 1 << 18):
                        self.wfile.write(body[at:at + (1 << 18)])
                        sent += len(body[at:at + (1 << 18)])
            except OSError as e:
                error = f"{type(e).__name__}: {e}"
            outside.note("requests", {"path": self.path, "agent": self.headers.get("User-Agent", ""),
                                      "from": f"{self.client_address[0]}:{self.client_address[1]}",
                                      "t0": t0, "t1": time.time(), "bytes": sent, "error": error})

    httpd = http.server.ThreadingHTTPServer(("0.0.0.0", HTTP_PORT), Handler)
    httpd.daemon_threads = True
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(("0.0.0.0", DNS_PORT))
    outside.neighbour = Neighbour(outside)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    threading.Thread(target=outside.dns, args=(udp,), daemon=True).start()
    threading.Thread(target=outside.neighbour.wire, daemon=True).start()
    threading.Thread(target=outside.watch, daemon=True).start()
    signal.signal(signal.SIGTERM, lambda *_: outside.stop.set())
    signal.signal(signal.SIGINT, lambda *_: outside.stop.set())
    outside.save()
    print(f"[n15] {system}: listening: HTTP on 0.0.0.0:{HTTP_PORT}, DNS on 0.0.0.0:{DNS_PORT}/udp ({NAME} is {GATEWAY}), "
          f"the neighbour {NEIGHBOUR} on the wire at {WIRE_NEIGHBOUR[0]}:{WIRE_NEIGHBOUR[1]}; file64 SHA-256 {FILE64_SHA256}", flush=True)
    while not outside.stop.wait(0.5):
        pass
    with outside.lock:
        outside.state["wire"] = {"frames_seen": outside.neighbour.seen, "answered_guest_arp": outside.neighbour.answered}
    outside.event("exit")
    httpd.shutdown()
    udp.close()
    outside.save()
    return 0


# --- cpio --------------------------------------------------------------------------------


def cpio(root, init, out):
    data = bytearray()
    ino = 0

    def entry(name, mode, body=b"", rdev=(0, 0)):
        nonlocal ino, data
        ino += 1
        fields = [ino, mode, 0, 0, 2 if stat.S_ISDIR(mode) else 1, 0, len(body), 0, 0, rdev[0], rdev[1], len(name.encode()) + 1, 0]
        data += ("070701" + "".join(f"{x:08x}" for x in fields)).encode() + name.encode() + b"\0"
        data += b"\0" * (-len(data) % 4)
        data += body + b"\0" * (-len(body) % 4)

    for d in ("dev", "proc", "sys", "bin"):
        entry(d, 0o040755)
    entry("tmp", 0o041777)
    entry("dev/console", 0o020600, rdev=(5, 1))
    for top, folders, names in os.walk(root):
        folders.sort()
        for n in sorted(folders + names):
            full = os.path.join(top, n)
            rel = os.path.relpath(full, root).replace(os.sep, "/")
            if rel in ("dev", "proc", "sys", "bin", "tmp", "bin/sh", "init"):
                continue
            st = os.lstat(full)
            if stat.S_ISLNK(st.st_mode):
                entry(rel, 0o120777, os.readlink(full).encode())
            elif stat.S_ISDIR(st.st_mode):
                entry(rel, 0o040755)
            else:
                with open(full, "rb") as f:
                    entry(rel, 0o100755 if st.st_mode & 0o111 else 0o100644, f.read())
    entry("bin/sh", 0o120777, b"/usr/bin/busybox")
    with open(init, "rb") as f:
        entry("init", 0o100755, f.read())
    entry("TRAILER!!!", 0)
    with open(out, "wb") as f:
        f.write(data)
    print(f"[n15] {out}: {ino} entries, {len(data) >> 20} MiB")
    return 0


# --- judge -------------------------------------------------------------------------------


DHCP_TYPES = {1: "DISCOVER", 2: "OFFER", 3: "REQUEST", 4: "DECLINE", 5: "ACK", 6: "NAK", 7: "RELEASE", 8: "INFORM"}


def dhcp_options(bootp):
    """A DHCP message's options, {code: bytes}, after the magic cookie (or {})."""
    out = {}
    if len(bootp) < 240 or bootp[236:240] != b"\x63\x82\x53\x63":
        return out
    at = 240
    while at < len(bootp):
        code = bootp[at]
        if code == 255:
            break
        if code == 0:
            at += 1
            continue
        if at + 1 >= len(bootp):
            break
        n = bootp[at + 1]
        out[code] = bootp[at + 2:at + 2 + n]
        at += 2 + n
    return out


class Frame:
    def __init__(self, end, ts, data):
        self.end, self.ts, self.data = end, ts, data
        self.from_guest = data[6:12] == GUEST_MAC
        self.kind, self.detail, self.info = "other", "", {}
        try:
            self.classify()
        except (IndexError, struct.error):
            self.kind, self.detail = "other", "too short to read"

    def classify(self):
        d = self.data
        # R2's neighbour: its frames, the guest's answers to it, and whatever else is about it
        # (QEMU's own ARP for it, say), on the wire because it asked; never unasked traffic.
        neighbour = NEIGHBOUR_MAC in (d[0:6], d[6:12])
        etype = struct.unpack(">H", d[12:14])[0]
        if etype == 0x0806:
            op = struct.unpack(">H", d[20:22])[0]
            spa, tpa = ip(d[28:32]), ip(d[38:42])
            self.kind = "neighbour" if neighbour or NEIGHBOUR in (spa, tpa) else "arp"
            self.info = {"op": op, "sender": spa, "target": tpa}
            self.detail = f"ARP who-has {tpa} tell {spa}" if op == 1 else f"ARP {spa} is-at {d[22:28].hex(':')}"
            return
        if neighbour:
            self.kind, self.detail = "neighbour", f"EtherType {etype:#06x}"
        if etype == 0x86DD:
            self.detail = "IPv6"
            return
        if etype != 0x0800:
            self.detail = f"EtherType {etype:#06x}"
            return
        ihl = (d[14] & 0x0F) * 4
        proto = d[23]
        src, dst = ip(d[26:30]), ip(d[30:34])
        l4 = d[14 + ihl:]
        if neighbour or NEIGHBOUR in (src, dst):
            self.kind = "neighbour"
            self.info = {"proto": proto, "src": src, "dst": dst, "icmp": l4[0] if proto == 1 else None}
            self.detail = f"IP protocol {proto} {src} > {dst}" + (f", ICMP type {l4[0]}" if proto == 1 else "")
            return
        remote = dst if self.from_guest else src
        if proto == 17:
            sport, dport = struct.unpack(">HH", l4[0:4])
            self.detail = f"UDP {src}:{sport} > {dst}:{dport}"
            if {sport, dport} == {67, 68}:
                bootp = l4[8:]
                options = dhcp_options(bootp)
                t = options.get(53, b"\0")[0]
                self.kind = "dhcp"
                self.info = {"type": DHCP_TYPES.get(t, str(t)), "yiaddr": ip(bootp[16:20]) if len(bootp) >= 20 else "",
                             "router": ip(options[3][:4]) if len(options.get(3, b"")) >= 4 else "",
                             "dns": ip(options[6][:4]) if len(options.get(6, b"")) >= 4 else ""}
                self.detail = f"DHCP {self.info['type']}"
            elif remote == GATEWAY and (dport if self.from_guest else sport) == DNS_PORT:
                self.kind = "dns"
            return
        if proto == 6:
            sport, dport = struct.unpack(">HH", l4[0:4])
            gport, rport = (sport, dport) if self.from_guest else (dport, sport)
            self.detail = f"TCP {src}:{sport} > {dst}:{dport}"
            if remote == GATEWAY and rport == HTTP_PORT:
                self.kind = "tcp to 10.0.2.2:8000"
            elif remote == GATEWAY and rport == LAW_PORT:
                self.kind = "tcp to 10.0.2.2:25"
            elif remote == GATEWAY and gport == GUEST_HTTP_PORT:
                self.kind = "tcp to the guest's 8080"
            return
        if proto == 1:
            t = l4[0]
            self.detail = f"ICMP type {t} {src} > {dst}"
            if t in (0, 8) and remote == GATEWAY:
                self.kind = "ping"
            elif t == 3 and self.from_guest and remote == GATEWAY:
                # Unreachable, about a packet of one of the programs' flows.
                inner = l4[8:]
                iihl = (inner[0] & 0x0F) * 4
                if inner[9] == 17 and struct.unpack(">H", inner[iihl:iihl + 2])[0] == DNS_PORT:
                    self.kind = "dns"
            return
        self.detail = f"IP protocol {proto} {src} > {dst}"


PROGRAMS = {"dns", "tcp to 10.0.2.2:8000", "tcp to 10.0.2.2:25", "tcp to the guest's 8080", "ping"}


def read_pcap(path):
    """Every frame of a classic libpcap capture (Ethernet), with where it ends in the file."""
    frames = []
    try:
        with open(path, "rb") as f:
            raw = f.read()
    except OSError:
        return None
    if len(raw) < 24:
        return frames
    magic = raw[:4]
    if magic in (b"\xd4\xc3\xb2\xa1", b"\x4d\x3c\xb2\xa1"):
        e = "<"
    elif magic in (b"\xa1\xb2\xc3\xd4", b"\xa1\xb2\x3c\x4d"):
        e = ">"
    else:
        return frames
    nano = magic in (b"\x4d\x3c\xb2\xa1", b"\xa1\xb2\x3c\x4d")
    link = struct.unpack(e + "I", raw[20:24])[0]
    if link != 1:
        return frames
    at = 24
    while at + 16 <= len(raw):
        sec, frac, incl, _orig = struct.unpack(e + "IIII", raw[at:at + 16])
        if at + 16 + incl > len(raw):
            break
        frames.append(Frame(at + 16 + incl, sec + frac / (1e9 if nano else 1e6), raw[at + 16:at + 16 + incl]))
        at += 16 + incl
    return frames


def counts(frames):
    out = {}
    for f in frames:
        key = f"DHCP {f.info['type']}" if f.kind == "dhcp" else f"other ({f.detail.split(' ')[0]})" if f.kind == "other" else f.kind
        out[key] = out.get(key, 0) + 1
    return ", ".join(f"{k} {v}" for k, v in sorted(out.items())) or "none"


def others(frames, allowed):
    bad = [f for f in frames if f.kind not in allowed]
    seen = {}
    for f in bad:
        key = f"{'from the guest' if f.from_guest else 'to the guest'}: {f.detail}"
        seen[key] = seen.get(key, 0) + 1
    return bad, "; ".join(f"{k} (x{v})" for k, v in list(seen.items())[:6])


class System:
    def __init__(self, name, serial, events, pcap):
        self.name = name
        try:
            with open(serial, "rb") as f:
                self.lines = [raw.strip(b"\r").decode("utf-8", "replace") for raw in f.read().split(b"\n")]
        except OSError:
            self.lines = []
        try:
            with open(events) as f:
                self.state = json.load(f)
        except (OSError, ValueError):
            self.state = {}
        self.events = self.state.get("events", {})
        self.frames = read_pcap(pcap)

    def n15(self):
        return [l for l in self.lines if l.startswith("N15 ")]

    def value(self, prefix):
        for l in self.lines:
            if l.startswith(prefix):
                return l[len(prefix):].strip()
        return None

    def since_qemu(self, name):
        if name in self.events and "qemu" in self.events:
            return self.events[name]["t"] - self.events["qemu"]["t"]
        return None

    def phases(self):
        """R5's phases of the capture: the firmware's (before the kernel's first line), off (from
        there to the guest's first DHCP DISCOVER), on with no program (to the quiet sample, in
        the 3 s of the step "start"), and with the programs (the rest)."""
        kernel = self.events.get("kernel", {}).get("pcap", 24)
        quiet = self.events.get("quiet", {}).get("pcap")
        firmware = [f for f in self.frames if f.end <= kernel]
        after = [f for f in self.frames if f.end > kernel]
        first = next((i for i, f in enumerate(after) if f.from_guest and f.kind == "dhcp" and f.info["type"] == "DISCOVER"), len(after))
        off = after[:first]
        if quiet is None:
            return firmware, off, after[first:], []
        on = [f for f in after[first:] if f.end <= quiet]
        programs = [f for f in after[first:] if f.end > quiet]
        return firmware, off, on, programs


def mib_s(seconds):
    return f"{seconds:.3f} s, {FILE64_SIZE / (1 << 20) / seconds:.2f} MiB/s" if seconds else "-"


def verdict(n, title, good, detail):
    print(f"N15 R{n} {title}: {'PASS' if good else 'FAIL'} ({detail})")
    return good


def neighbour_said(s):
    """What R2's neighbour got from system s: (its ARP answered with the card's MAC, how many of
    its echo requests were answered right, what to say), and the capture's count of the guest's
    answers to it."""
    n = s.state.get("neighbour")
    if not n:
        return False, 0, "the neighbour never ran (no \"N15 ready\")"
    arp = n["arp"]
    arp_ok = arp["mac"] == mac_text(GUEST_MAC) and arp["eth_src"] == mac_text(GUEST_MAC)
    right = sum(p["right"] for p in n["pings"])
    wrong = "; ".join(f"seq {p['seq']}: {p['why']}" for p in n["pings"] if not p["right"])
    said = (f"the guest answered the neighbour's ARP ({arp['mac'] or 'no answer'}"
            + ("" if arp_ok or not arp["mac"] else f", from {arp['eth_src']}: NOT its card's {mac_text(GUEST_MAC)}")
            + f", {arp['attempts']} asks) and {right} of {PINGS} pings from outside ({NEIGHBOUR})" + (f" ({wrong})" if wrong else "")
            + ("" if n.get("done") else ", the neighbour NOT done when the boot ended"))
    if s.frames is not None:
        mine = [f for f in s.frames if f.from_guest and f.kind == "neighbour"]
        arps = sum(f.info.get("op") == 2 and f.info.get("target") == NEIGHBOUR for f in mine)
        echoes = sum(f.info.get("icmp") == 0 and f.info.get("dst") == NEIGHBOUR for f in mine)
        said += f"; in the capture, the guest's ARP replies to it {arps} and echo replies {echoes}"
    return arp_ok, right, said


def r2(h, l):
    line = h.value("HELIX-KERNEL: N15 network:")
    quad = r"(\d+\.\d+\.\d+\.\d+)"
    m = re.search(rf"address {quad}.*?gateway {quad}.*?dns {quad}", line or "")
    said = m.groups() if m else None
    line_ok = said == (GUEST, GATEWAY, QEMU_DNS)
    if h.frames is None:
        return verdict(2, "the stack, its own", False, f"the kernel said {line!r}; no capture")
    _, _, on, programs = h.phases()
    seen = on + programs
    dhcp = [f for f in seen if f.kind == "dhcp"]
    asked = [f.info["type"] for f in dhcp if f.from_guest]
    acks = [f for f in dhcp if not f.from_guest and f.info["type"] == "ACK"]
    ack_ok = any(f.info["yiaddr"] == GUEST and f.info["router"] == GATEWAY and f.info["dns"] == QEMU_DNS for f in acks)
    arp = [f for f in seen if f.kind == "arp"]
    asked_gw = any(f.from_guest and f.info["op"] == 1 and f.info["target"] == GATEWAY for f in arp) and \
        any(not f.from_guest and f.info["op"] == 2 and f.info["sender"] == GATEWAY for f in arp)
    qemu_asked = any(not f.from_guest and f.info["op"] == 1 and f.info["target"] == GUEST for f in arp)
    answered = any(f.from_guest and f.info["op"] == 2 and f.info["sender"] == GUEST for f in arp)
    exchange = asked_gw or (qemu_asked and answered)
    arp_ok, pings, neighbour = neighbour_said(h)
    good = line_ok and "DISCOVER" in asked and "REQUEST" in asked and ack_ok and exchange and arp_ok and pings == PINGS
    arp_said = (f"the guest asked for {GATEWAY} and got its answer: {'yes' if asked_gw else 'no'}; QEMU asked for {GUEST}: "
                + (f"yes, and the guest answered: {'yes' if answered else 'NO'}" if qemu_asked else "no (it never needed to)"))
    good = verdict(2, "the stack, its own", good,
                   f"the kernel: {line!r} ({'ok' if line_ok else 'NO: want ' + GUEST + ', ' + GATEWAY + ', ' + QEMU_DNS}); "
                   f"DHCP from the guest: {', '.join(asked) or 'none'}; QEMU's ACK gave {GUEST}, {GATEWAY}, {QEMU_DNS}: "
                   f"{'yes' if ack_ok else 'NO'}; ARP: {arp_said}; {neighbour}")
    print(f"N15 R2 (Linux, the same neighbour, not judged): {neighbour_said(l)[2]}")
    return good


def r3(h, l):
    a, b = h.n15(), l.n15()
    wget, urllib = h.value("N15 wget sha256"), h.value("N15 urllib sha256")
    ns = h.value("N15 nslookup") or ""
    ping = [x for x in a if "packets transmitted" in x]
    ping_ok = len(ping) == 1 and re.search(r"\b3 packets received\b", ping[0]) is not None
    same = a == b and len(a) > 0
    first = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), None if len(a) == len(b) else min(len(a), len(b)))
    diff = "" if same else f"; first difference, line {first + 1 if first is not None else '?'}: Hélix " \
        f"{a[first] if first is not None and first < len(a) else '(none)'!r}, Linux {b[first] if first is not None and first < len(b) else '(none)'!r}"
    names = [q for q in h.state.get("dns", []) if q.get("name") == NAME]
    good = wget == FILE64_SHA256 and urllib == FILE64_SHA256 and ns.endswith(GATEWAY) and ping_ok and same
    return verdict(3, "programs of Linux, untouched, through it", good,
                   f"wget's SHA-256 {'right' if wget == FILE64_SHA256 else 'WRONG: ' + str(wget)}; urllib's "
                   f"{'right' if urllib == FILE64_SHA256 else 'WRONG: ' + str(urllib)}; nslookup: {ns!r}; ping: "
                   f"{ping[0][9:] if ping else 'no summary'!r}; the DNS server outside got {len(names)} questions for {NAME}; "
                   f"the {len(a)} lines \"N15 ...\" of Hélix and the {len(b)} of Linux the same: {'yes' if same else 'NO'}{diff}")


def r4(h):
    clients = [c for c in h.state.get("clients", []) if c]
    right = [c for c in clients if c["status"] == 200 and c["bytes"] == FILE1M_SIZE and c["sha256"] == FILE1M_SHA256]
    at_once = len(clients) == 3 and all(c["sent"] and c["end"] for c in clients) and \
        max(c["sent"] for c in clients) < min(c["end"] for c in clients)
    served = "N15 server served" in h.lines
    good = len(right) == 3 and at_once and served
    detail = "; ".join(f"{c['status']}, {c['bytes']} bytes, SHA-256 {'right' if c in right else 'WRONG'}"
                       + (f", {c['attempts']} attempts" if c["attempts"] > 1 else "") + (f", {c['error']}" if c["error"] else "")
                       for c in clients) or "no clients ran"
    return verdict(4, "a server on Hélix", good,
                   f"BusyBox's httpd to three clients outside through QEMU's redirection, started by "
                   f"{h.state.get('clients_trigger') or 'nothing'}: {detail}; all three asked before any was done: "
                   f"{'yes' if at_once else 'NO'}; the guest saw it was served: {'yes' if served else 'NO'}")


def r5(h, l):
    if h.frames is None:
        return verdict(5, "nothing goes out unasked", False, "no capture of Hélix")
    if "quiet" not in h.events:
        return verdict(5, "nothing goes out unasked", False, "Hélix never said \"N15 ready\": no phases")
    firmware, off, on, programs = h.phases()
    # R2's neighbour asks from outside, in the quiet of the step "start": what is about it is
    # asked for, in either phase.
    bad_on, said_on = others(on, {"dhcp", "arp", "neighbour"})
    bad_programs, said_programs = others(programs, PROGRAMS | {"arp", "neighbour"})
    discovered = any(f.from_guest and f.kind == "dhcp" and f.info["type"] == "DISCOVER" for f in on)
    good = not off and discovered and not bad_on and not bad_programs
    detail = (f"the firmware's, before Hélix's kernel ran: {len(firmware)} ({counts(firmware)}), not Hélix's; "
              f"off, from the kernel's start to its first DHCP: {len(off)}" + (f" ({counts(off)})" if off else "")
              + f"; on with no program (to {QUIET_AFTER} s after \"N15 ready\"): {counts(on)}"
              + (f", NOT DHCP, ARP or the neighbour's: {said_on}" if bad_on else "")
              + f"; with the programs: {len(programs)} frames, {counts(programs)}"
              + (f", NOT the programs': {said_programs}" if bad_programs else ", all of the programs' flows, ARP or the neighbour's")
              + f"; the law's port 25: {sum(f.kind == 'tcp to 10.0.2.2:25' for f in programs)} frames (R6 wants 0)")
    good = verdict(5, "nothing goes out unasked", good, detail)
    if l.frames is not None and "quiet" in l.events:
        lf, loff, lon, lprog = l.phases()
        _, lsaid_on = others(lon, {"dhcp", "arp", "neighbour"})
        _, lsaid = others(lprog, PROGRAMS | {"arp", "neighbour"})
        print(f"N15 R5 (Linux, the same capture, not judged): the firmware's {len(lf)} ({counts(lf)}); before its first DHCP "
              f"{len(loff)}; on with no program: {counts(lon)}{'; not DHCP or ARP: ' + lsaid_on if lsaid_on else ''}; "
              f"with the programs: {len(lprog)} frames{'; not the programs: ' + lsaid if lsaid else ''}")
    return good


def loopback_frames(frames):
    """How many frames carry an address of 127.0.0.0/8 (IPv4 or ARP): none should be on a wire."""
    out = 0
    for f in frames:
        d = f.data
        try:
            etype = struct.unpack(">H", d[12:14])[0]
            if etype == 0x0800:
                out += 127 in (d[26], d[30])
            elif etype == 0x0806:
                out += 127 in (d[28], d[38])
        except (IndexError, struct.error):
            pass
    return out


def r7(h, l):
    """R7's part the host sees: on Hélix, the step `local`'s wget got file1m from its httpd on
    127.0.0.1, and no frame of 127.0.0.0/8 is on the wire (the kernel counts its in-kernel
    connections, N15.7). The rest of R7 is the 3 normal boots of kernel/run.sh."""
    if h.frames is None:
        return verdict(7, "127.0.0.1 inside the kernel", False, "no capture of Hélix")
    said = h.value("N15 local sha256")
    right = said == FILE1M_SHA256
    leaked = loopback_frames(h.frames)
    return verdict(7, "127.0.0.1 inside the kernel", right and leaked == 0,
                   f"`local`'s wget to BusyBox's httpd on 127.0.0.1:8081: {said or 'nothing said'} "
                   f"({'right' if right else 'NOT file1m'}); frames of 127.0.0.0/8 in Hélix's capture: {leaked}; "
                   f"Linux's wget: {l.value('N15 local sha256') or 'nothing said'}; the rest of R7 is the 3 normal "
                   "boots of kernel/run.sh")


def r8(h, l):
    rows = []
    have = True

    def both(what, fn, needed=True):
        nonlocal have
        a, b = fn(h), fn(l)
        have &= not needed or (a is not None and b is not None)
        rows.append(f"  {what}: Hélix {a if a is not None else '-'} | Linux {b if b is not None else '-'}")

    def from_outside(s):
        n = s.state.get("neighbour")
        rtts = [p["rtt_ms"] for p in (n or {}).get("pings", []) if p["right"]]
        return f"{min(rtts):.1f}/{sum(rtts) / len(rtts):.1f}/{max(rtts):.1f} ms" if rtts else None

    def urllib_own(s):
        v = s.value("N15-MEASURED urllib seconds")
        return mib_s(float(v)) if v else None

    def served(agent):
        def fn(s):
            for r in s.state.get("requests", []):
                if r["path"] == "/file64" and r["agent"].startswith(agent) and r["bytes"] == FILE64_SIZE:
                    return mib_s(r["t1"] - r["t0"])
            return None
        return fn

    def ping(s):
        v = s.value("N15-MEASURED ping round-trip")
        return v.split("=", 1)[-1].strip() if v else None

    def small(s):
        m = s.state.get("small")
        if not m or not m["ok"]:
            return None
        return f"{m['ok'] / m['seconds']:.1f} per second ({m['ok']} of {m['count']} right in {m['seconds']:.3f} s)"

    def three(s):
        c = [x for x in s.state.get("clients", []) if x and x["end"] and x["sent"]]
        return f"{max(x['end'] for x in c) - min(x['sent'] for x in c):.3f} s" if len(c) == 3 else None

    def boot(name):
        def fn(s):
            v = s.since_qemu(name)
            return f"{v:.1f} s" if v is not None else None
        return fn

    both("urllib, 64 MiB, the guest's own clock (time.monotonic)", urllib_own)
    both("urllib, 64 MiB, the server's clock (request to last byte written)", served("Python-urllib"))
    both("wget, 64 MiB, the server's clock", served("Wget"))
    both("ping 10.0.2.2, round-trip min/avg/max", ping)
    both("(not judged) the neighbour's pings to the guest, min/avg/max, its Python's clock", from_outside, needed=False)
    both("httpd, small requests one after another, each its own connection", small)
    both("httpd, 1 MiB to three clients at once, all of them", three)
    rows.append("  (not judged) from QEMU's start to the network up: Hélix {} | Linux {}; to \"N15 ready\": Hélix {} | Linux {}".format(
        boot("up")(h) or "-", boot("up")(l) or "-", boot("ready")(h) or "-", boot("ready")(l) or "-"))
    good = verdict(8, "measured", have, "Hélix and Linux in the same emulated machine, side by side below")
    for r in rows:
        print(f"N15 R8 {r.strip()}")
    return good


def judge(hs, he, hp, ls, le, lp):
    h, l = System("Hélix", hs, he, hp), System("Linux", ls, le, lp)
    results = [r2(h, l), r3(h, l), r4(h), r5(h, l), r7(h, l), r8(h, l)]
    print(f"[n15] {sum(results)} of {len(results)} criteria the host judges passed (R2, R3, R4, R5, R7, R8)")
    return 0 if all(results) else 1


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "files":
        return files(sys.argv[2])
    if len(sys.argv) == 6 and sys.argv[1] == "serve":
        return serve(*sys.argv[2:])
    if len(sys.argv) == 5 and sys.argv[1] == "cpio":
        return cpio(*sys.argv[2:])
    if len(sys.argv) == 8 and sys.argv[1] == "judge":
        return judge(*sys.argv[2:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
