"""N14.6 (docs/nucleo.md): what serve_immune.py makes of /proc/helix, with trees of files standing
for Hélix's own kernel, in each of its states: learning (waiting, counting, training), watching,
and off. Standard library only.

    python3 ui/test/serve_immune_test.py
"""

import os
import shutil
import sys
import tempfile
import unittest

UI = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
sys.path.insert(0, UI)
import serve_immune
import serve_system

NOW = 1_800_000_000_000
UPTIME_S = 500.0


def tree(root, immune, law="blocks 0\nrule no process can read /etc/shadow\n", tasks=""):
    os.makedirs(os.path.join(root, "proc/helix"), exist_ok=True)
    files = {"proc/helix/system": "version x\n", "proc/helix/immune": immune, "proc/helix/law": law,
             "proc/helix/tasks": tasks, "proc/uptime": f"{UPTIME_S} 0.00\n"}
    for path, text in files.items():
        with open(os.path.join(root, path), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)


class Immune(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="helix-immune-")
        serve_system.configure(proc_root=self.root)

    def tearDown(self):
        serve_system.configure(None)
        shutil.rmtree(self.root, ignore_errors=True)

    def test_off_a_helix_kernel_it_says_nothing(self):
        self.assertIsNone(serve_immune.state(NOW))

    def test_waiting_for_a_person(self):
        tree(self.root, "linux learning\nhelix learning\nlearn waiting 0\nkept linux 1200\nkept helix 300\n"
                        "# level id name level\n")
        live = serve_immune.state(NOW)
        self.assertTrue(live["connected"])
        self.assertIsNone(live["status"])
        self.assertEqual(live["learning"], {"secs": 120, "started_ms": NOW})
        self.assertEqual(live["kept"], {"linux": {"calls": 1200, "full": False}, "helix": {"calls": 300, "full": False}})

    def test_counting_says_how_far_it_is(self):
        tree(self.root, "linux learning\nhelix learning\nlearn counting 30\nkept linux 999999 full\n")
        live = serve_immune.state(NOW)
        # 90 of 120 s learned: as the page counts, it started 90 s ago.
        self.assertEqual(live["learning"], {"secs": 120, "started_ms": NOW - 90_000})
        self.assertTrue(live["kept"]["linux"]["full"])

    def test_training_is_learning_done(self):
        tree(self.root, "linux off\nhelix off\nlearn training 0\n")
        self.assertEqual(serve_immune.state(NOW)["learning"], {"secs": 120, "started_ms": NOW - 120_000, "done_ms": NOW})

    def test_watching_with_its_counters_and_its_words(self):
        immune = (
            "linux watching\nhelix watching\nlearn done 0\n"
            "# said seq ms id what program text\n"
            "said 1 400000 57 blocked cat `cat` tried to read /etc/shadow — BLOCKED in the kernel by "
            "\"no process can read /etc/shadow\"\n"
            "said 2 450000 61 isolate sh strays from self: 7.9 bits of surprise per syscall … Last thing it did: "
            "socket → connect → dup2 → execve\n"
            "# level id name level\nlevel 61 sh Isolate\nlevel 70 python3 Log\n"
        )
        tasks = "# id name personality kind state syscalls\n1 fs helix driver running 1000\n2 python3 linux process running 2345\n"
        tree(self.root, immune, law="blocks 1\nrule no process can read /etc/shadow\n", tasks=tasks)
        live = serve_immune.state(NOW)
        self.assertIsNone(live["learning"])
        st = live["status"]
        self.assertEqual(st["time_ms"], NOW)
        self.assertEqual(st["counters"], {"syscalls": 3345, "policy_blocks": 1,
                                          "escalations": {"log": 1, "watch": 0, "limit": 0, "isolate": 1}})
        self.assertEqual(st["escalated"], [[61, "sh", "isolate"], [70, "python3", "log"]])
        blocked, isolated = live["audit"]
        # The kernel's words, as they are, and its times on the wall clock (since boot: 500 s ago).
        self.assertEqual(blocked["kind"], "policy")
        self.assertEqual(blocked["text"], "`cat` tried to read /etc/shadow — BLOCKED in the kernel by "
                                          "\"no process can read /etc/shadow\"")
        self.assertEqual(blocked["time_ms"], NOW - 100_000)
        self.assertEqual((isolated["kind"], isolated["level"], isolated["pid"], isolated["program"]),
                         ("escalation", "isolate", 61, "sh"))
        self.assertTrue(isolated["text"].startswith("strays from self: 7.9 bits"))

    def test_off_is_connected_but_stopped(self):
        tree(self.root, "linux off\nhelix off\nlearn off 0\n")
        live = serve_immune.state(NOW)
        self.assertTrue(live["connected"])
        self.assertIsNone(live["status"])
        self.assertIsNone(live["learning"])


if __name__ == "__main__":
    unittest.main()
