#!/bin/sh
# Hito N13 (docs/nucleo.md): the steps of the test, the same on Hélix (from its boot test,
# tests_n13.rs, one step at a time) and on Linux (the init of kernel/n13.sh's Linux), with
# BusyBox's sh. Each line it prints that starts with "N13 " is compared between the two. After
# each step the boot says "N13 shot N", and the host takes the screenshot; it says it took it
# with F11 (key 87), or, after the second, with the input of E2, which ends with F12 (key 88).
#   sh n13-steps.sh start   helix-display, serve.py and helix-kiosk, until the desktop is loaded
#                           and settled (shot 1, E1)
#   sh n13-steps.sh kill    the web process killed (SIGKILL), until the kiosk has loaded the
#                           desktop again and it is settled (shot 2, E5)
#   sh n13-steps.sh input   until the host's input has come, and the desktop settled (shot 3, E2)
#   sh n13-steps.sh end     what the note keeps; everything ends; what is measured (E6, E8)
export PATH=/usr/bin:/bin HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0 TZ=UTC
# What Hélix's rules ask of WebKit (docs/nucleo.md, N13): no JIT, Mesa's softpipe, Skia on one
# thread of the CPU; and no media plugins. The same on Linux.
export JSC_useJIT=0 GALLIUM_DRIVER=softpipe DRAW_USE_LLVM=0 WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 \
  WEBKIT_SKIA_CPU_PAINTING_THREADS=0 WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 \
  GST_PLUGIN_SYSTEM_PATH_1_0=/nonexistent
export HELIX_DESKTOP_TEST=1 HELIX_DESKTOP_PROBE=1 HELIX_DESKTOP_NOW=1793786400000
DISPLAY_LOG=/tmp/n13-display.log
KIOSK_LOG=/tmp/n13-kiosk.log
SERVE_LOG=/tmp/n13-serve.log
# BusyBox's own, the same on both.
grep() { busybox grep "$@"; }
sed() { busybox sed "$@"; }
mkdir() { busybox mkdir "$@"; }
sleep() { busybox sleep "$@"; }
cat() { busybox cat "$@"; }

# Starts the program $3... in the background, what it says going to $2, and its number to
# /tmp/n13-$1.pid. When it ends, a last line in $2 says how ("N13-ENDED" and its status).
launch() {
  name=$1
  log=$2
  shift 2
  (
    "$@" > "$log" 2>&1 &
    echo $! > "/tmp/n13-$name.pid"
    wait $!
    echo "N13-ENDED $name: $?" >> "$log"
  ) &
  # Until the program's number is there.
  while [ ! -s "/tmp/n13-$name.pid" ]; do sleep 0.1; done
}

# Waits until $1 has at least $3 lines with $2, for at most $4 tenths of a second, and while no
# program has ended. If they do not come, says what the programs said (not compared), and fails.
wait_for() {
  n=0
  while c=$(grep -c "$2" "$1" 2> /dev/null); [ "${c:-0}" -lt "$3" ]; do
    n=$((n + 5))
    if [ "$n" -gt "$4" ] || grep -q "N13-ENDED" "$DISPLAY_LOG" "$SERVE_LOG" "$KIOSK_LOG" 2> /dev/null; then
      echo "N13 timeout: fewer than $3 \"$2\" in $1"
      for log in "$DISPLAY_LOG" "$SERVE_LOG" "$KIOSK_LOG"; do
        busybox tail -n 60 "$log" 2> /dev/null | sed "s|^|N13-LOG $log: |"
      done
      return 1
    fi
    sleep 0.5
  done
}

# The kiosk's lines from the $1-th "$2" on, as they are compared: not what it reports every
# 15 s, which comes as many times as the time it took allows.
kiosk_from() {
  busybox awk -v want="$1" -v what="$2" 'index($0, what) { n++ } n >= want' "$KIOSK_LOG" \
    | grep "helix-desktop:" | grep -v "helix-desktop: shows:" | sed "s/^/N13 /"
}

settle() {
  kill -USR1 "$(cat /tmp/n13-kiosk.pid)"
  wait_for "$KIOSK_LOG" "settled" "$1" 600
}

case "$1" in
  start)
    mkdir -p "$XDG_RUNTIME_DIR" "$HOME" /tmp/ui
    busybox chmod 700 "$XDG_RUNTIME_DIR"
    # The first boot's assistant (hito I, ui/setup.js) came after E2's input was fixed: it covers
    # the desktop until it is done, and the input is for the desktop. Done here, on both systems.
    echo '{"done": true}' > /tmp/ui/setup.local.json
    # And Archivos asks the person for leave to read and write the documents the first time it
    # opens (ui/shell.js, askGrant): E2's double click is for its window, so the leave is given
    # here, in the composition the shell server starts from, on both systems. The words are
    # Archivos' caps in ui/apps.js, which granted() compares.
    python3.12 -c 'import json, sys
c = json.load(open(sys.argv[1], encoding="utf-8"))
c["grants"] = {"files": ["leer y escribir tus documentos"]}
json.dump(c, open(sys.argv[2], "w", encoding="utf-8"), ensure_ascii=False)' \
      /usr/share/helix/ui/composition.json /tmp/ui/composition.local.json
    launch display "$DISPLAY_LOG" helix-display
    wait_for "$DISPLAY_LOG" "ready on" 1 600 || exit 1
    launch serve "$SERVE_LOG" python3.12 -u /usr/share/helix/ui/serve.py --state-dir /tmp/ui
    wait_for "$SERVE_LOG" "Hélix shell:" 1 6000 || exit 1
    echo "N13-MEASURED kiosk starts: $(linux-check now)"
    launch kiosk "$KIOSK_LOG" helix-kiosk
    wait_for "$KIOSK_LOG" "shell loaded: http://127.0.0.1:8090/" 1 36000 || exit 1
    echo "N13-MEASURED desktop loaded: $(linux-check now)"
    # The probe goes 5 s after the load; then the page is left to finish what it asks.
    wait_for "$KIOSK_LOG" "refused to leave the machine" 1 6000 || exit 1
    sleep 10
    settle 1 || exit 1
    grep "window\|ready on" "$DISPLAY_LOG" | sed "s/, [0-9]* input device(s)//; s/^/N13 /"
    kiosk_from 1 "test mode"
    ;;
  kill)
    wait_for "$DISPLAY_LOG" "key 87 up" 1 18000 || exit 1
    linux-check kill-named WebKitWebProcess | sed "s/^/N13 /"
    wait_for "$KIOSK_LOG" "shell loaded: http://127.0.0.1:8090/" 2 36000 || exit 1
    # The page goes on starting after its load (it waits for the shell server, then opens the
    # windows of the address): on Linux, 10 s after the reload, the Seguridad window was not
    # open yet (2026-11-14). Settling stops the page's timers, so it gets 30 s first.
    sleep 30
    settle 2 || exit 1
    kiosk_from 1 "the web process ended"
    ;;
  input)
    wait_for "$DISPLAY_LOG" "key 88 up" 1 18000 || exit 1
    # The page saves the note a moment after the last key.
    sleep 10
    settle 3 || exit 1
    grep "key \|button " "$DISPLAY_LOG" | sed "s/^/N13 /"
    kiosk_from 3 "settled"
    ;;
  end)
    wait_for "$DISPLAY_LOG" "key 87 up" 2 18000 || exit 1
    echo "N13 note: $(python3.12 -c 'import json, sys; print(json.load(open(sys.argv[1]))["tree"]["Documentos"].get("Nota rápida.txt"))' /tmp/ui/vfs.local.json)"
    echo "N13-MEASURED end: $(linux-check now)"
    for p in kiosk serve display; do kill -TERM "$(cat /tmp/n13-$p.pid)"; done
    n=0
    while ! grep -q "N13-ENDED display" "$DISPLAY_LOG" && [ "$n" -lt 120 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    # What the programs said besides: not compared.
    grep -v "helix-desktop:" "$KIOSK_LOG" | sed "s/^/N13-STDERR kiosk: /"
    sed "s/^/N13-STDERR serve: /" "$SERVE_LOG"
    grep -v "key \|button \|pointer at" "$DISPLAY_LOG" | sed "s/^/N13-STDERR display: /"
    ;;
esac
