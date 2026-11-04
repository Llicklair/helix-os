#!/usr/bin/env bash
# Diagnostic only (never committed): what Hélix Live's desktop asks of Linux, before hito N13's
# criteria. Linux here is a development tool. The session of os/ (kiosk.py: GTK 3 and WebKitGTK
# 4.1 in one fullscreen window) under cage on a headless output, the shell server (ui/serve.py),
# each under strace, and the Wayland client's requests (WAYLAND_DEBUG).
#   docker run --rm --cap-add SYS_PTRACE --security-opt seccomp=unconfined \
#     -v "$PWD:/src:ro" -v "$PWD/kernel/out/n13probe:/out" ubuntu:24.04 bash /src/kernel/out/n13probe/probe.sh
set -uo pipefail
export DEBIAN_FRONTEND=noninteractive
echo "[probe] packages"
apt-get update -q > /dev/null
apt-get install -y -q --no-install-recommends cage python3 python3-gi gir1.2-webkit2-4.1 grim fonts-dejavu-core strace > /dev/null
if [ "${KIOSK:-py}" = c ]; then
  apt-get install -y -q --no-install-recommends gcc libc6-dev pkg-config libwebkit2gtk-4.1-dev > /dev/null
  gcc -O2 -Wall -Wextra -o /tmp/helix-kiosk /src/kernel/helix-kiosk/kiosk.c $(pkg-config --cflags --libs webkit2gtk-4.1 gtk+-3.0) && echo "[probe] kiosk built"
  KCMD=/tmp/helix-kiosk
else
  KCMD="python3 /src/os/rootfs/usr/lib/helix/desktop/kiosk.py"
fi
dpkg-query -W -f '${Package} ${Version} ${Installed-Size}\n' | sort > /out/packages.txt
O=/out/${TAG:-base}
rm -rf $O && mkdir -p $O/trace /tmp/xdg /tmp/ui && chmod 700 /tmp/xdg

strace -f -ff -tt -s 200 -o $O/trace/serve python3 /src/ui/serve.py --state-dir /tmp/ui > $O/serve.log 2>&1 &

export XDG_RUNTIME_DIR=/tmp/xdg WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
export WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1
EXTRA=${EXTRA:-}
cage -d -- env WAYLAND_DEBUG=client $EXTRA strace -f -ff -tt -s 200 -o $O/trace/kiosk \
  $KCMD > $O/kiosk.log 2>&1 &
for _ in $(seq 120); do grep -q "shell loaded" $O/kiosk.log && break; sleep 1; done
echo "[probe] $(grep -a -m1 'shell loaded' $O/kiosk.log || echo 'the shell did not load')"
sleep 25
WAYLAND_DISPLAY=$(ls /tmp/xdg | grep -m1 '^wayland-[0-9]*$') grim $O/probe.png && echo "[probe] screenshot"
ps -eo pid,ppid,rss,nlwp,args > $O/ps.txt
pkill -f kiosk.py; pkill -f helix-kiosk; pkill cage; pkill -f serve.py
sleep 2
echo "[probe] $(ls $O/trace | wc -l) traced processes"
