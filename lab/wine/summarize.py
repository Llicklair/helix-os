"""Summarizes an strace -f of Wine: calls by count, the processes and threads, the files it
opens (by directory), sockets, mmap flags, clone flags, signals, and the calls that failed."""
import collections
import re
import sys

trace = sys.argv[1]
calls = collections.Counter()
failed = collections.Counter()
opens = collections.Counter()
writes_paths = collections.Counter()
mmap_flags = collections.Counter()
clone_flags = collections.Counter()
sockets = collections.Counter()
signals = collections.Counter()
pids = set()
execs = []
line_re = re.compile(r"^(\d+)\s+(\w+)\((.*)\)\s+=\s+(-?\w+)(.*)$")
for line in open(trace, encoding="utf-8", errors="replace"):
    m = line_re.match(line)
    if not m:
        if "--- SIG" in line:
            signals[line.split("---")[1].split("{")[0].strip()] += 1
        continue
    pid, name, args, ret, rest = m.groups()
    pids.add(pid)
    calls[name] += 1
    if ret.startswith("-") and ret != "-1" or ret == "-1":
        err = rest.strip().split(" ")[0] if rest.strip() else ret
        failed[(name, err)] += 1
    if name in ("openat", "open"):
        p = re.search(r'"([^"]*)"', args)
        if p:
            path = p.group(1)
            d = "/".join(path.split("/")[:4])
            opens[d] += 1
            if re.search(r"O_WRONLY|O_RDWR|O_CREAT", args):
                writes_paths["/".join(path.split("/")[:5])] += 1
    if name == "mmap":
        f = args.split(",")
        if len(f) >= 4:
            mmap_flags[f[3].strip()] += 1
    if name in ("clone", "clone3"):
        fl = re.search(r"flags=([A-Z_|]+)", args)
        clone_flags[fl.group(1) if fl else args[:60]] += 1
    if name in ("socket", "socketpair"):
        sockets[f"{name}({args.split(',')[0]},{args.split(',')[1].strip() if ',' in args else ''})"] += 1
    if name in ("bind", "connect"):
        sockets[f"{name} {args[:90]}"] += 1
    if name == "execve":
        execs.append(args[:120])

print(f"processes and threads: {len(pids)}; calls: {sum(calls.values())}; distinct: {len(calls)}")
print("\nCALLS (all, by count):")
print(", ".join(f"{n} {c}" for n, c in calls.most_common()))
print("\nFAILED (call, error):")
print(", ".join(f"{n}:{e} {c}" for (n, e), c in failed.most_common(60)))
print("\nEXECVE:", *execs, sep="\n  ")
print("\nCLONE flags:", *(f"{c} x {f}" for f, c in clone_flags.most_common()), sep="\n  ")
print("\nSOCKETS:", *(f"{c} x {s}" for s, c in sockets.most_common(20)), sep="\n  ")
print("\nMMAP flags:", *(f"{c} x {s}" for s, c in mmap_flags.most_common(15)), sep="\n  ")
print("\nOPENED (by directory):", *(f"{c} x {s}" for s, c in opens.most_common(40)), sep="\n  ")
print("\nOPENED FOR WRITING:", *(f"{c} x {s}" for s, c in writes_paths.most_common(20)), sep="\n  ")
print("\nSIGNALS:", *(f"{c} x {s}" for s, c in signals.most_common()), sep="\n  ")
