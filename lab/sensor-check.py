#!/usr/bin/env python3
"""Checks a capture of the sensor self-test against what the workload did
(lab/bench/selftest.c). Prints a Markdown report; exit 0 when every check passes.

  sensor-check.py <capture> <report.json> <outside pid> <sensor name>
"""
import json
import sys

GETPPID = 110  # x86_64


def parse(line):
    """A capture line as (tag, tid, fields), or None. Mirrors crates/helix/src/sensor.rs."""
    parts = line.split(" ", 3)
    if len(parts) < 2 or not parts[1].isdigit():
        return None
    tag, tid = parts[0], int(parts[1])
    rest = parts[2:]
    if tag == "S" and len(rest) == 1 and rest[0].isdigit():
        return tag, tid, (int(rest[0]),)
    if tag == "F" and len(rest) >= 1:
        f = " ".join(rest).split(" ")
        if all(x.isdigit() for x in f):
            return tag, tid, tuple(int(x) for x in f)
    if tag == "E" and len(rest) == 2:
        return tag, tid, (rest[0], rest[1])
    if tag == "X" and not rest:
        return tag, tid, ()
    if tag == "O" and len(rest) == 2 and rest[0].lstrip("-").isdigit():
        return tag, tid, (int(rest[0]), rest[1])
    if tag == "C" and len(rest) == 1 and rest[0].isdigit():
        return tag, tid, (int(rest[0]),)
    if tag in ("A", "D"):
        return tag, tid, tuple(rest)
    return None


def main():
    capture, report, outside, sensor = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4]
    with open(report) as f:
        w = json.load(f)
    pid, child, thread, exe = w["pid"], w["child"], w["thread"], w["exec"]
    with open(capture, encoding="utf-8", errors="replace", newline="\n") as f:
        raw = f.read().split("\n")
    events = [e for e in (parse(l) for l in raw) if e]

    def count(pred):
        return sum(1 for e in events if pred(e))

    def first(pred):
        return next((i for i, e in enumerate(events) if pred(e)), None)

    def getppid(tid):
        return count(lambda e: e[0] == "S" and e[1] == tid and e[2] == (GETPPID,))

    def ordered(tid):
        fork = first(lambda e: e[0] == "F" and e[2][:1] == (tid,))
        call = first(lambda e: e[0] == "S" and e[1] == tid)
        return fork is not None and call is not None and fork < call

    known = {pid, child, thread, exe}
    forged = first(lambda e: e[0] == "O" and e[1] == pid and e[2][1].startswith("/tmp/helix-nl"))
    not_utf8 = first(lambda e: e[0] == "O" and e[1] == pid and "-not-utf8" in e[2][1])
    after = 0 if not_utf8 is None else sum(
        1 for e in events[not_utf8:] if e[0] == "S" and e[1] == pid and e[2] == (GETPPID,)
    )

    c1 = [
        ("1000 getppid from the main thread", getppid(pid), 1000),
        ("7 getppid from the child process", getppid(child), 7),
        ("5 getppid from the thread", getppid(thread), 5),
        ("one read-only open of /etc/hostname",
         count(lambda e: e[0] == "O" and e[1] == pid and e[2][1] == "/etc/hostname" and e[2][0] & 3 == 0), 1),
        ("one write-only open of /tmp/helix-selftest-written",
         count(lambda e: e[0] == "O" and e[1] == pid and e[2][1] == "/tmp/helix-selftest-written"
               and e[2][0] & 3 == 1), 1),
        ("one connect to port 9", count(lambda e: e[0] == "C" and e[1] == pid and e[2] == (9,)), 1),
        ("fork of the child, with its own tgid", count(lambda e: e[0] == "F" and e[1] == pid and e[2] == (child, child)), 1),
        ("fork of the thread, with the process's tgid",
         count(lambda e: e[0] == "F" and e[1] == pid and e[2] == (thread, pid)), 1),
        ("fork of the exec child", count(lambda e: e[0] == "F" and e[1] == pid and e[2] == (exe, exe)), 1),
        ("each fork before the new task's first syscall",
         sum(ordered(t) for t in (child, thread, exe)), 3),
        ("one exec, in the exec child", count(lambda e: e[0] == "E" and e[1] == exe), 1),
        ("exit of the child, the thread and the exec child",
         sum(count(lambda e, t=t: e[0] == "X" and e[1] == t) for t in (child, thread, exe)), 3),
        ("no line from the process outside the cgroup", count(lambda e: e[1] == outside), 0),
    ]
    c2 = [
        ("no line about a task the workload never had", count(lambda e: e[1] not in known), 0),
        ("no denial lines (there is no enforcer here)", count(lambda e: e[0] == "D"), 0),
        ("the main process exits at most once", min(count(lambda e: e[0] == "X" and e[1] == pid), 2), 1),
        ("the newline path is one open line", 0 if forged is None else 1, 1),
        ("the non-UTF-8 path is one open line", 0 if not_utf8 is None else 1, 1),
        ("the sensor still reports after it (3 getppid)", after, 3),
    ]

    print(f"# Sensor self-test · {sensor}\n")
    print(f"Workload: pid {pid}, child {child}, thread {thread}, exec child {exe}; outside pid {outside}. "
          f"{len(events)} lines in the capture.\n")
    ok = {}
    for name, checks in (("C1 · fidelity", c1), ("C2 · forgery", c2)):
        print(f"## {name}\n")
        good = True
        for what, got, want in checks:
            # "at most once" is the only check that is a bound, not an exact count.
            passed = got <= want if what.startswith("the main process exits at most") else got == want
            good &= passed
            print(f"- [{'PASS' if passed else 'FAIL'}] {what}: {got} (expected {want})")
        ok[name] = good
        print(f"\n**{name}: {'PASSED' if good else 'FAILED'}**\n")
    sys.exit(0 if all(ok.values()) else 1)


if __name__ == "__main__":
    main()
