#!/bin/sh
# Hélix's desktop on its own kernel, for a person (kernel/preview.sh with PREVIEW_MODE=desktop):
# not a test. The same programs and settings as hito N13's start (kernel/n13-steps.sh), without
# its test mode: helix-display, ui/serve.py and helix-kiosk, kept running. What they say goes to
# /tmp/desktop-*.log.
export PATH=/usr/bin:/bin HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0 TZ=Europe/Madrid
# What Hélix's rules ask of WebKit (docs/nucleo.md, N13): no JIT, Mesa's softpipe, Skia on one
# thread of the CPU (the same as kernel/n13-steps.sh and helix-session's, ampliacion.md Z1).
export JSC_useJIT=0 GALLIUM_DRIVER=softpipe DRAW_USE_LLVM=0 WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 \
  WEBKIT_SKIA_CPU_PAINTING_THREADS=0 WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 \
  GST_PLUGIN_SYSTEM_PATH_1_0=/nonexistent
busybox mkdir -p "$XDG_RUNTIME_DIR" "$HOME" /tmp/ui
busybox chmod 700 "$XDG_RUNTIME_DIR"
helix-display > /tmp/desktop-display.log 2>&1 &
until busybox grep -q "ready on" /tmp/desktop-display.log 2> /dev/null; do busybox sleep 0.5; done
echo "desktop: helix-display ready"
python3.12 -u /usr/share/helix/ui/serve.py --state-dir /tmp/ui > /tmp/desktop-serve.log 2>&1 &
until busybox grep -q "Hélix shell:" /tmp/desktop-serve.log 2> /dev/null; do busybox sleep 0.5; done
echo "desktop: serve.py ready"
helix-kiosk > /tmp/desktop-kiosk.log 2>&1 &
until busybox grep -q "shell loaded: http://127.0.0.1:8090/" /tmp/desktop-kiosk.log 2> /dev/null; do busybox sleep 1; done
echo "desktop: loaded"
wait
