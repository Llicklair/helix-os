#!/bin/sh
# ampliacion.md, X1: what the programs of X1 open, in a plain Ubuntu 24.04 container with their
# packages (Linux as a tool of the development machine): helix-display, and through
# `helix-display x11` xterm (its shell too), xeyes and xev, each with its Xwayland, and xwininfo
# on one of them, all under strace. The files they opened (and found), one a line, to
# docs/evidence/x1/abiertos.txt; kernel/x1-debs.sh makes kernel/apps/x1.txt from it.
#   MSYS_NO_PATHCONV=1 docker run --rm --cap-add SYS_PTRACE -v "$PWD:/src" -v "$PWD/kernel/out/x1-host:/d:ro" ubuntu:24.04 sh /src/kernel/x1-probe.sh
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends xwayland xterm x11-apps x11-utils strace python3 > /dev/null 2>&1
export XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0 HOME=/tmp/home SHELL=/bin/sh
mkdir -p /tmp/run /tmp/home && chmod 700 /tmp/run
mkfifo /tmp/in
HELIX_DISPLAY_FB_FILE=/tmp/fb:1280x800 HELIX_DISPLAY_INPUT=/tmp/in /d/helix-display > /tmp/display.log 2>&1 &
sleep 1
helpers=""
for p in xterm xeyes xev; do
  strace -f -qq -o "/tmp/trace-$p" -e trace=open,openat,execve /d/helix-display x11 "$p" > /dev/null 2>&1 &
  helpers="$helpers $!"
  sleep 4
done
# A line typed into xterm (its shell runs it), by the display's FIFO.
python3 - << 'EOF'
import struct, time
keys = [18, 46, 35, 24, 57, 35, 24, 38, 30, 28]  # e c h o space h o l a Enter
with open("/tmp/in", "wb", buffering=0) as f:
    ev = lambda k, c, v: f.write(struct.pack("<qqHHi", 0, 0, k, c, v))
    for x, y in ((300, 200),):
        ev(3, 0, x * 32768 // 1280); ev(3, 1, y * 32768 // 800); ev(0, 0, 0); time.sleep(0.1)
        ev(1, 0x110, 1); ev(0, 0, 0); ev(1, 0x110, 0); ev(0, 0, 0); time.sleep(0.5)
    for k in keys:
        ev(1, k, 1); ev(0, 0, 0); ev(1, k, 0); ev(0, 0, 0); time.sleep(0.05)
EOF
sleep 2
DISPLAY=:1 strace -f -qq -o /tmp/trace-xwininfo -e trace=open,openat,execve xwininfo -root -tree > /dev/null
# The programs end, and their servers with them.
for h in $helpers; do kill -TERM "$(cat /proc/$h/task/$h/children | cut -d' ' -f1)" 2> /dev/null || true; done
sleep 3
# Opened and found: the path of each successful open, and each program run.
cat /tmp/trace-* | sed -n 's/.*\(open\|openat\)(\(AT_FDCWD, \)\?"\([^"]*\)".* = [0-9].*/\3/p; s/.*execve("\([^"]*\)".* = 0$/\1/p' \
  | grep -v '^/proc\|^/dev\|^/tmp\|^/sys' | sort -u > /tmp/opened
mkdir -p /src/docs/evidence/x1
cp /tmp/opened /src/docs/evidence/x1/abiertos.txt
echo "[x1-probe] $(wc -l < /tmp/opened) files; helix-display said:"
grep -v "pointer at\|key \|button " /tmp/display.log | sed 's/^/  /'
