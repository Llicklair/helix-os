"""ampliacion.md, R2 and S2: what serve_network.py and serve_system.py read and say, with trees of
files standing for a Hélix machine, and their sockets against servers made here (or the real
helix-sound and helix-volume, given by HELIX_SOUND_BIN, a folder with both). Standard library only.

    python ui/test/serve_system_test.py                 # on Windows the AF_UNIX parts are skipped
    MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W):/src:ro" helix-os-builder \\
        python3 /src/ui/test/serve_system_test.py      # everything, with Ubuntu's tzdata
"""

import datetime
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
sys.path.insert(0, UI)
sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import serve_network
import serve_system
from fixtures import network_tree, proc_tree, tzif, write

UNIX = hasattr(socket, "AF_UNIX")


def tzif_with(types, transitions, footer):
    """A TZif file (tzfile(5), version 2): `types` [(offset, isdst, abbr)], `transitions`
    [(when, type)], and its POSIX TZ footer."""
    chars = b""
    infos = b""
    for offset, dst, abbr in types:
        infos += struct.pack(">lbB", offset, dst, len(chars))
        chars += abbr.encode() + b"\0"
    counts = struct.pack(">6l", 0, 0, 0, len(transitions), len(types), len(chars))
    v1 = struct.pack(f">{len(transitions)}l", *[t for t, _ in transitions]) + bytes(i for _, i in transitions) + infos + chars
    v2 = struct.pack(f">{len(transitions)}q", *[t for t, _ in transitions]) + bytes(i for _, i in transitions) + infos + chars
    head = b"TZif2" + b"\0" * 15 + counts
    return head + v1 + head + v2 + f"\n{footer}\n".encode()


class Network(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="helix-net-")
        serve_network.configure(self.root)

    def tearDown(self):
        serve_network.configure(None)
        shutil.rmtree(self.root, ignore_errors=True)

    def test_five_states(self):
        for state in ("none", "off", "unplugged", "waiting", "connected"):
            network_tree(self.root, state)
            self.assertEqual(serve_network.status()["state"], state)

    def test_connected(self):
        network_tree(self.root, "connected")
        s = serve_network.status()
        self.assertEqual((s["name"], s["mac"], s["on"], s["cable"]), ("eth0", "52:54:00:12:34:56", True, True))
        self.assertEqual((s["address"], s["prefix"], s["router"], s["dns"]), ("10.0.2.15", 24, "10.0.2.2", ["10.0.2.3"]))

    def test_off_says_no_cable_it_cannot_know(self):
        network_tree(self.root, "off")
        s = serve_network.status()
        self.assertEqual((s["on"], s["cable"], s["address"], s["router"]), (False, None, None, None))

    def test_prefix(self):
        self.assertEqual([serve_network.prefix_of(m) for m in ("0.0.0.0", "255.0.0.0", "255.255.255.0", "255.255.255.255")],
                         [0, 8, 24, 32])

    def test_proposals(self):
        network_tree(self.root, "off")
        self.assertEqual(serve_network.post({"on": True})[0], 501)  # no channel of the person here
        write(self.root, "/dev/helix/proposals", "proposal 1 law approved\nby helix-mcp 7\nwhy x\nend\n")
        code, said = serve_network.post({"on": True})
        self.assertEqual((code, said["proposal"], said["again"]), (200, 2, False))
        self.assertEqual(serve_network.post({"on": True})[1]["again"], True)  # pending: not made again
        self.assertEqual(serve_network.status()["pending"], "on")
        self.assertEqual(serve_network.post({"on": "yes"})[0], 400)


class About(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="helix-proc-")
        self.home = tempfile.mkdtemp(prefix="helix-home-")
        proc_tree(self.root)
        serve_system.configure(proc_root=self.root, home=self.home)

    def tearDown(self):
        serve_system.configure()
        shutil.rmtree(self.root, ignore_errors=True)

    def test_system(self):
        s = serve_system.system_info()
        self.assertTrue(s["available"] and s["own"])
        self.assertEqual((s["system"], s["version"], s["kernel"]), ("Hélix", "07101b0", "Hélix 0.1.0"))
        self.assertEqual((s["cpu"], s["cpus"]), ("Intel(R) Xeon(R) CPU TEST @ 2.00GHz", 1))
        self.assertEqual((s["memory_total"], s["memory_available"], s["uptime_s"]), (1 << 30, 1 << 29, 3725.5))
        self.assertEqual([v["path"] for v in s["volumes"]], ["/", "/home"])

    def test_helix_volumes(self):
        self.assertEqual(serve_system.helix_volumes(), {"system": (524288 * 4096, 131072 * 4096), "data": (16384 * 4096, 16000 * 4096)})

    def test_processes(self):
        p = serve_system.processes()
        by = {x["pid"]: x for x in p["processes"]}
        self.assertEqual((by[42]["name"], by[42]["user"], by[42]["state"]), ("python3.12", "ana", "R"))
        self.assertEqual((by[77]["state"], by[1]["user"]), ("T", "helix"))
        self.assertEqual(by[42]["memory"], 9000 * (os.sysconf("SC_PAGE_SIZE") if hasattr(os, "sysconf") else 4096))

    def test_off_hélix(self):
        serve_system.configure(proc_root=tempfile.mkdtemp(prefix="helix-empty-"))
        self.assertEqual(serve_system.system_info(), {"available": False})


class Time(unittest.TestCase):
    def setUp(self):
        self.zones = tempfile.mkdtemp(prefix="helix-zoneinfo-")
        self.home = tempfile.mkdtemp(prefix="helix-home-")
        self.now = int(time.time())
        os.makedirs(os.path.join(self.zones, "Europe"))
        with open(os.path.join(self.zones, "Europe", "Madrid"), "wb") as f:
            f.write(tzif(19800, "TST"))
        # A zone that goes to summer time in 10 days and back in 20.
        os.makedirs(os.path.join(self.zones, "Test"))
        with open(os.path.join(self.zones, "Test", "Summer"), "wb") as f:
            f.write(tzif_with([(3600, 0, "CET"), (7200, 1, "CEST")],
                              [(self.now - 86400, 0), (self.now + 10 * 86400, 1), (self.now + 20 * 86400, 0)], "CET-1"))
        serve_system.configure(home=self.home, zoneinfo_dir=self.zones, zones={"Europe/Madrid": "España", "UTC": "UTC"})
        serve_system.ZONE_CACHE.clear()

    def tearDown(self):
        import zoneinfo
        zoneinfo.reset_tzpath()
        zoneinfo.ZoneInfo.clear_cache()
        serve_system.configure()

    def test_offset_and_next_change(self):
        self.assertEqual(serve_system.offset_of("Europe/Madrid", self.now), (19800, "TST"))
        self.assertEqual(serve_system.offset_of("Test/Summer", self.now), (3600, "CET"))
        self.assertEqual(serve_system.next_change("Test/Summer", self.now, 3600), self.now + 10 * 86400)
        self.assertIsNone(serve_system.next_change("Europe/Madrid", self.now, 19800))
        self.assertIsNone(serve_system.offset_of("Nowhere/Atall", self.now))

    def test_the_person_zone(self):
        code, t = serve_system.time_get(None)
        self.assertEqual((code, t["zone"]), (200, "UTC"))
        self.assertIn(t["offset_s"], (None, 0))  # no file for UTC here; Python may have its own
        self.assertEqual(serve_system.time_post({"zone": "Europe/Madrid"})[0], 200)
        with open(os.path.join(self.home, ".config/helix/timezone"), encoding="utf-8") as f:
            self.assertEqual(f.read(), "Europe/Madrid\n")
        code, t = serve_system.time_get(None)
        self.assertEqual((t["zone"], t["label"], t["offset_s"], t["abbr"]), ("Europe/Madrid", "España", 19800, "TST"))
        self.assertEqual(serve_system.time_post({"zone": "Mars/Base"})[0], 400)
        if hasattr(time, "tzset"):
            self.assertEqual(os.environ.get("TZ"), "Europe/Madrid")

    def test_sync_needs_the_channel(self):
        self.assertEqual(serve_system.time_post({"sync": True})[0], 501)


@unittest.skipUnless(os.path.isdir("/usr/share/zoneinfo/Europe"), "no tzdata here")
class RealZones(unittest.TestCase):
    """S2.2's host part with Ubuntu's tzdata: the offset is what `date` says."""

    def test_as_date_says(self):
        import zoneinfo
        zoneinfo.reset_tzpath()
        zoneinfo.ZoneInfo.clear_cache()
        now = int(time.time())
        for zone in ("Europe/Madrid", "America/Bogota", "Atlantic/Canary", "UTC"):
            got = serve_system.offset_of(zone, now)
            date = subprocess.run(["date", "+%z %Z"], env={"TZ": zone}, capture_output=True, text=True, check=True).stdout.split()
            sign = -1 if date[0][0] == "-" else 1
            self.assertEqual(got, (sign * (int(date[0][1:3]) * 3600 + int(date[0][3:5]) * 60), date[1]), zone)
        # Madrid's next change is the last Sunday of March or October, at 01:00 UTC.
        change = serve_system.next_change("Europe/Madrid", now, serve_system.offset_of("Europe/Madrid", now)[0])
        when = datetime.datetime.fromtimestamp(change, datetime.timezone.utc)
        self.assertEqual((when.month in (3, 10), when.weekday(), when.hour, when.minute), (True, 6, 1, 0))


@unittest.skipUnless(UNIX, "no AF_UNIX here")
class Sockets(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="helix-sock-")
        self.state = tempfile.mkdtemp(prefix="helix-state-")

    def serve_once(self, path, answer, got):
        """A server at `path` that reads what comes, keeps it in `got` and answers `answer(bytes)`."""
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(path)
        srv.listen(4)

        def run():
            while True:
                try:
                    c, _ = srv.accept()
                except OSError:
                    return
                with c:
                    data = c.recv(4096)
                    got.append(data)
                    c.sendall(answer(data))
        threading.Thread(target=run, daemon=True).start()
        return srv

    def test_power_goes_to_helix_launch(self):
        path = os.path.join(self.dir, "launch.sock")
        got = []
        srv = self.serve_once(path, lambda d: b"ok: every service stops, then the machine powers off\n", got)
        serve_system.configure(launch_socket=path)
        self.assertEqual(serve_system.power({"action": "poweroff"})[0], 200)
        self.assertEqual(got, [b"poweroff\n"])
        self.assertEqual(serve_system.power({"action": "halt"})[0], 400)
        srv.close()

    def test_time_is_asked_of_helix_time(self):
        path = os.path.join(self.dir, "time.sock")
        got = []
        srv = self.serve_once(path, lambda d: b"ok moved 12 ms, server 10.0.2.2, delay 3 ms\n", got)
        serve_system.configure(time_socket=path)
        serve_system.ask_time(force=True)
        self.assertEqual((got, serve_system.LAST_SYNC["said"]["line"]), ([b"sync\n"], "ok moved 12 ms, server 10.0.2.2, delay 3 ms"))
        srv.close()

    @unittest.skipUnless(hasattr(socket, "send_fds"), "no SCM_RIGHTS here")
    def test_the_sound_through_the_session(self):
        """L1's note on the sound: in a person's session the connection to helix-sound comes from
        the session (`sound` on its link, a descriptor back), not from the socket itself."""
        import serve_session
        path = os.path.join(self.dir, "sound.sock")
        got = []
        srv = self.serve_once(path, lambda d: struct.pack("<iHH", 0, 70, 0), got)
        ours, theirs = socket.socketpair()
        asked = []

        def session():
            # The session's side of the link: each `sound` gets a new connection to the server.
            f = theirs.makefile("rb")
            for line in f:
                asked.append(line)
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as c:
                    c.connect(path)
                    socket.send_fds(theirs, [b"ok\n"], [c.fileno()])
        threading.Thread(target=session, daemon=True).start()
        serve_system.configure(sound_socket=path, state_dir=self.state)
        before = (serve_session.SESSION_SOCKET, serve_system.SOUND_FD)
        serve_session.SESSION_SOCKET, serve_system.SOUND_FD = ours, serve_session.sound_fd
        try:
            self.assertEqual(serve_system.sound_get(None), (200, {"available": True, "volume": 70, "muted": False}))
            self.assertEqual(serve_system.sound_post({"muted": True})[0], 200)
        finally:
            serve_session.SESSION_SOCKET, serve_system.SOUND_FD = before
        # Three connections (ask; then ask and set), each asked of the session.
        self.assertEqual(asked, [b"sound\n"] * 3)
        self.assertEqual([d[:4] for d in got], [b"HVOL"] * 3)
        self.assertEqual(struct.unpack("<IHHI", got[2][4:16]), (1, 70, 1, 0))
        srv.close()
        ours.close()
        theirs.close()

    @unittest.skipUnless(os.environ.get("HELIX_SOUND_BIN"), "HELIX_SOUND_BIN: a folder with helix-sound and helix-volume")
    def test_the_real_sound_server(self):
        """helix-sound itself, with no sound device: the volume is asked, changed, kept, and the
        same for helix-volume and for the shell server."""
        bins = os.environ["HELIX_SOUND_BIN"]
        os.makedirs("/tmp/helix", exist_ok=True)
        for f in ("/tmp/helix/sound.sock", "/tmp/helix/sound.state"):
            if os.path.exists(f):
                os.remove(f)
        server = subprocess.Popen([os.path.join(bins, "helix-sound")], stderr=subprocess.DEVNULL)
        try:
            for _ in range(50):
                if os.path.exists("/tmp/helix/sound.sock"):
                    break
                time.sleep(0.1)
            serve_system.configure(state_dir=self.state)

            def volume(*args):
                return subprocess.run([os.path.join(bins, "helix-volume"), *args], capture_output=True, text=True, check=False).stdout.strip()
            self.assertEqual(volume(), "volume 100 muted no")
            self.assertEqual(serve_system.sound_get(None), (200, {"available": True, "volume": 100, "muted": False}))
            self.assertEqual(serve_system.sound_post({"volume": 50})[1]["volume"], 50)
            self.assertEqual(volume(), "volume 50 muted no")
            self.assertEqual(volume("mute"), "volume 50 muted yes")
            self.assertEqual(serve_system.sound_get(None)[1], {"available": True, "volume": 50, "muted": True})
            self.assertEqual(volume("unmute"), "volume 50 muted no")
            self.assertEqual(volume("30"), "volume 30 muted no")
            self.assertEqual(serve_system.sound_post({"volume": 101})[0], 400)
            with open(os.path.join(self.state, "sound.local.json"), encoding="utf-8") as f:
                self.assertEqual(json.load(f), {"volume": 50, "muted": False})
            with open("/tmp/helix/sound.state", encoding="utf-8") as f:
                self.assertEqual(f.read(), "volume 30\nmuted 0\n")
            # A request that is not one: EINVAL, and nothing changes.
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
                s.connect("/tmp/helix/sound.sock")
                s.sendall(b"HVOL" + struct.pack("<IHHI", 1, 150, 0, 0))
                self.assertEqual(struct.unpack("<iHH", serve_system.recv_exactly(s, 8)), (-22, 30, 0))
            # Started again, it remembers.
            server.terminate()
            server.wait(5)
            os.remove("/tmp/helix/sound.sock")
            server = subprocess.Popen([os.path.join(bins, "helix-sound")], stderr=subprocess.DEVNULL)
            for _ in range(50):
                if os.path.exists("/tmp/helix/sound.sock"):
                    break
                time.sleep(0.1)
            self.assertEqual(volume(), "volume 30 muted no")
        finally:
            server.terminate()
            server.wait(5)


if __name__ == "__main__":
    unittest.main(verbosity=2)
