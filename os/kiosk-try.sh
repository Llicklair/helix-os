#!/usr/bin/env bash
# Tries the desktop session (os/rootfs/usr/lib/helix/desktop/kiosk.py) without a VM: cage on
# a headless output in a plain Ubuntu 24.04 container, the shell server reading a stand-in
# watcher (the status of a lab run, refreshed every second), and a screenshot with grim.
#   docker run --rm -v "$PWD:/src:ro" -v "$PWD/os/out:/out" ubuntu:24.04 bash /src/os/kiosk-try.sh [run]
set -euo pipefail
RUN=${1:-/src/lab/out/gate-1b-wide}
export DEBIAN_FRONTEND=noninteractive
echo "[kiosk] packages"
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends cage python3 python3-gi gir1.2-webkit2-4.1 grim fonts-dejavu-core > /dev/null
mkdir -p /tmp/control /tmp/xdg /tmp/ui
chmod 700 /tmp/xdg

python3 - "$RUN/control/status.json" /tmp/control/status.json << 'EOF' &
# A stand-in for helix watch: the run's last status, as if it were happening now.
import json, os, sys, time
status = json.load(open(sys.argv[1]))
while True:
    status["time_ms"] = int(time.time() * 1000)
    status["counters"]["syscalls"] += 20000
    with open(sys.argv[2] + ".new", "w") as f:
        json.dump(status, f)
    os.replace(sys.argv[2] + ".new", sys.argv[2])
    time.sleep(1)
EOF
python3 /src/ui/serve.py --control /tmp/control --audit "$RUN/audit.jsonl" --state-dir /tmp/ui &

echo "[kiosk] cage on a headless output"
export XDG_RUNTIME_DIR=/tmp/xdg WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
export WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 HELIX_DESKTOP_PROBE=1
cage -d -- python3 /src/os/rootfs/usr/lib/helix/desktop/kiosk.py > /tmp/kiosk.log 2>&1 &
for _ in $(seq 60); do grep -q "probe: a request" /tmp/kiosk.log && break; sleep 2; done
sleep 20
WAYLAND_DISPLAY=$(ls /tmp/xdg | grep -m1 '^wayland-[0-9]*$') grim /out/kiosk-try.png && echo "[kiosk] screenshot: os/out/kiosk-try.png"
grep -a "helix-desktop\|rror\|arning" /tmp/kiosk.log | head -40
