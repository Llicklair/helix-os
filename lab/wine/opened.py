"""Hito N18's research (n18.sh): every file opened under the folders given, until SIGINT, one path
a line, from the kernel's inotify. On the Mac strace cannot follow a program of x86 under Rosetta;
the kernel of Docker's machine sees each open all the same. Only Python's standard library.
    python3 opened.py FOLDER... > opened.txt
"""

import ctypes
import os
import signal
import struct
import sys

IN_OPEN = 0x20
IN_NONBLOCK = 0o4000

libc = ctypes.CDLL(None, use_errno=True)
fd = libc.inotify_init1(IN_NONBLOCK)
if fd < 0:
    sys.exit(f"inotify_init1: errno {ctypes.get_errno()}")
folders = {}
for top in sys.argv[1:]:
    for here, subs, _ in os.walk(top):
        wd = libc.inotify_add_watch(fd, here.encode(), IN_OPEN)
        if wd >= 0:
            folders[wd] = here
print(f"watching {len(folders)} folders", file=sys.stderr, flush=True)
stop = False


def done(*_):
    global stop
    stop = True


signal.signal(signal.SIGINT, done)
seen = set()
import select  # noqa: E402

while not stop:
    try:
        ready, _, _ = select.select([fd], [], [], 0.5)
    except InterruptedError:
        continue
    if not ready:
        continue
    try:
        data = os.read(fd, 1 << 16)
    except BlockingIOError:
        continue
    at = 0
    while at + 16 <= len(data):
        wd, mask, cookie, length = struct.unpack_from("iIII", data, at)
        name = data[at + 16:at + 16 + length].rstrip(b"\0").decode("utf-8", "replace")
        at += 16 + length
        if name and wd in folders:
            path = os.path.join(folders[wd], name)
            if path not in seen:
                seen.add(path)
                print(path, flush=True)
