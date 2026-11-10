#!/usr/bin/env python3
"""ampliacion.md, E1: what QEMU says of the machine, for kernel/e1.sh; standard library only.

  e1.py watch <qmp socket> <out file>
      Connects to QEMU's QMP and writes each event it sends, a JSON line each, to the file,
      until QEMU goes (it closes the socket).
"""
import json
import socket
import sys
import time


def watch(path, out):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    for _ in range(600):
        try:
            s.connect(path)
            break
        except OSError:
            time.sleep(0.1)
    f = s.makefile("rw")
    f.readline()  # the greeting
    f.write(json.dumps({"execute": "qmp_capabilities"}) + "\n")
    f.flush()
    with open(out, "w") as o:
        for line in f:
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if "event" in message:
                o.write(json.dumps(message) + "\n")
                o.flush()
    return 0


if __name__ == "__main__":
    if len(sys.argv) >= 4 and sys.argv[1] == "watch":
        sys.exit(watch(sys.argv[2], sys.argv[3]))
    print(__doc__)
    sys.exit(2)
