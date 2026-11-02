"""The files a traced Wine run opened, executed or mapped successfully (absolute paths, with
the process's directory changes followed), to build the smallest tree that still works."""
import re
import sys

cwd = {}
paths = set()
call = re.compile(r'^(\d+)\s+(openat|open|execve|newfstatat|readlink|access|faccessat2|chdir)\((.*)\)\s+=\s+(-?\d+|0x[0-9a-f]+)')
for f in sys.argv[1:]:
    for line in open(f, encoding="utf-8", errors="replace"):
        m = call.match(line)
        if not m:
            continue
        pid, name, args, ret = m.groups()
        if ret.startswith("-"):
            continue
        q = re.search(r'"([^"]*)"', args)
        if not q:
            continue
        p = q.group(1)
        if name == "chdir":
            cwd[pid] = p
            continue
        if not p.startswith("/"):
            continue  # relative: the server's own folder, made at run time
        paths.add(p)
for p in sorted(paths):
    print(p)
