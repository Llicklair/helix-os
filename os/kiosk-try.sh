#!/usr/bin/env bash
# Tries the desktop session (os/rootfs/usr/lib/helix/desktop/kiosk.py) without a VM: cage on
# a headless output in a plain Ubuntu 24.04 container, the shell server reading a stand-in
# watcher (the status of a lab run, refreshed every second), and screenshots with grim.
# With LEARN_SECS, the stand-in first plays a first boot that learns for that long
# (start.sh's learning.json), and there is a picture of each.
#   docker run --rm -v "$PWD:/src:ro" -v "$PWD/os/out:/out" [-e LEARN_SECS=40] ubuntu:24.04 bash /src/os/kiosk-try.sh [run]
set -euo pipefail
RUN=${1:-/src/lab/out/gate-1b-wide}
LEARN_SECS=${LEARN_SECS:-0}
export DEBIAN_FRONTEND=noninteractive
echo "[kiosk] packages"
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends cage python3 python3-gi gir1.2-webkit2-4.1 grim fonts-dejavu-core > /dev/null
mkdir -p /tmp/control /tmp/xdg /tmp/ui
chmod 700 /tmp/xdg

python3 - "$RUN/control/status.json" /tmp/control "$LEARN_SECS" /src/docs/evidence/hito-c/primera-pasada/learn.txt << 'EOF' &
# A stand-in for start.sh and helix watch: first the learning, then the run's last status as
# if it were happening now.
import json, os, shutil, sys, time
src, control, learn_secs, report = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4]
def put(name, value):
    with open(os.path.join(control, name + ".new"), "w") as f:
        json.dump(value, f)
    os.replace(os.path.join(control, name + ".new"), os.path.join(control, name))
if learn_secs:
    started = int(time.time() * 1000)
    put("learning.json", {"started_ms": started, "secs": learn_secs})
    time.sleep(learn_secs)
    shutil.copy(report, "/tmp/learn.txt")
    put("learning.json", {"started_ms": started, "secs": learn_secs, "done_ms": int(time.time() * 1000)})
    time.sleep(3)
status = json.load(open(src))
while True:
    status["time_ms"] = int(time.time() * 1000)
    status["counters"]["syscalls"] += 20000
    put("status.json", status)
    time.sleep(1)
EOF
python3 /src/ui/serve.py --control /tmp/control --audit "$RUN/audit.jsonl" --learned /tmp/learn.txt --state-dir /tmp/ui &

echo "[kiosk] cage on a headless output"
export XDG_RUNTIME_DIR=/tmp/xdg WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
export WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 HELIX_DESKTOP_PROBE=1
cage -d -- python3 /src/os/rootfs/usr/lib/helix/desktop/kiosk.py > /tmp/kiosk.log 2>&1 &
shot() { WAYLAND_DISPLAY=$(ls /tmp/xdg | grep -m1 '^wayland-[0-9]*$') grim "/out/$1" && echo "[kiosk] screenshot: os/out/$1"; }
for _ in $(seq 60); do grep -q "shell loaded" /tmp/kiosk.log && break; sleep 1; done
if [ "$LEARN_SECS" -gt 0 ]; then
  sleep $((LEARN_SECS / 2))
  shot kiosk-try-learning.png
  # The watcher starts 3 s after the learning ends; the shell tells it in a notification.
  for _ in $(seq $((LEARN_SECS + 30))); do grep -q "shows: Todo en calma\|shows: He tenido" /tmp/kiosk.log && break; sleep 1; done
  sleep 2
  shot kiosk-try-learned.png
fi
for _ in $(seq 60); do grep -q "probe: a request" /tmp/kiosk.log && break; sleep 2; done
sleep 20
shot kiosk-try.png
grep -a "helix-desktop\|rror\|arning" /tmp/kiosk.log | grep -v "libEGL\|MESA\|ZINK" | head -40
