#!/bin/sh
# ampliacion.md, C1: the steps of the test, the same on Hélix (from its boot test, tests_c1.rs, one
# step at a time) and on Linux (the init of kernel/c1.sh's Linux, c1-init.sh), with BusyBox's sh,
# as the user 1000. Each line it prints that starts with "C1 " is compared between the two. After
# each step but the last the boot says "C1 shot N", and the host takes the screenshot; it says it
# sent the next input with F11 (key 87), and the last one with F12 (key 88); after the last
# screenshot, F12 again, and only then does the end come (it took the desktop away before Hélix's
# screenshot 4 was taken, in the final pass of 2026-11-21).
#   sh c1-steps.sh start   helix-display, serve.py and helix-kiosk as in N13, until the desktop is
#                          loaded; then wev and weston-simple-touch, opened by serve.py (POST
#                          /launch), until both are on the screen; settled (shot 1: C1.1, C1.3)
#   sh c1-steps.sh move    the host dragged the lower window by its title (shot 2: C1.2)
#   sh c1-steps.sh focus   the host clicked on the other window (shot 3: C1.2)
#   sh c1-steps.sh close   the host clicked on its close button, and it went (shot 4: C1.2, C1.3)
#   sh c1-steps.sh end     everything ends; what the programs said, not compared
export PATH=/usr/bin:/bin HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0 TZ=UTC
# What Hélix's rules ask of WebKit (docs/nucleo.md, N13), the same on Linux.
export JSC_useJIT=0 GALLIUM_DRIVER=softpipe DRAW_USE_LLVM=0 WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 \
  WEBKIT_SKIA_CPU_PAINTING_THREADS=0 WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 \
  GST_PLUGIN_SYSTEM_PATH_1_0=/nonexistent
export HELIX_DESKTOP_TEST=1 HELIX_DESKTOP_NOW=1793786400000
DISPLAY_LOG=/tmp/c1-display.log
KIOSK_LOG=/tmp/c1-kiosk.log
SERVE_LOG=/tmp/c1-serve.log
SHELL_URL=http://127.0.0.1:8090
# BusyBox's own, the same on both.
grep() { busybox grep "$@"; }
sed() { busybox sed "$@"; }
mkdir() { busybox mkdir "$@"; }
sleep() { busybox sleep "$@"; }
cat() { busybox cat "$@"; }
wget() { busybox wget "$@"; }

# Starts the program $3... in the background, what it says going to $2, and its number to
# /tmp/c1-$1.pid. When it ends, a last line in $2 says how ("C1-ENDED" and its status).
launch() {
  name=$1
  log=$2
  shift 2
  (
    "$@" > "$log" 2>&1 &
    echo $! > "/tmp/c1-$name.pid"
    wait $!
    echo "C1-ENDED $name: $?" >> "$log"
  ) &
  while [ ! -s "/tmp/c1-$name.pid" ]; do sleep 0.1; done
}

# Waits until $1 has at least $3 lines with $2, for at most $4 tenths of a second, and while the
# server, serve.py and the kiosk run. If they do not come, says what the programs said (not
# compared), and fails.
wait_for() {
  n=0
  while c=$(grep -c "$2" "$1" 2> /dev/null); [ "${c:-0}" -lt "$3" ]; do
    n=$((n + 5))
    if [ "$n" -gt "$4" ] || grep -q "C1-ENDED" "$DISPLAY_LOG" "$SERVE_LOG" "$KIOSK_LOG" 2> /dev/null; then
      echo "C1 timeout: fewer than $3 \"$2\" in $1"
      for log in "$DISPLAY_LOG" "$SERVE_LOG" "$KIOSK_LOG"; do
        busybox tail -n 60 "$log" 2> /dev/null | sed "s|^|C1-LOG $log: |"
      done
      return 1
    fi
    sleep 0.5
  done
}

settle() {
  kill -USR1 "$(cat /tmp/c1-kiosk.pid)"
  wait_for "$KIOSK_LOG" "settled" "$1" 600
}

# What the window manager did and was given since the step before (its lines from the $1-th on),
# the windows as helix-display lists them and as serve.py does (C1.3), and the kiosk's lines
# from the $2-th "$3" on (not what it reports every 15 s).
WM_LINES="ready on\|window \|wm: \|key \|button "
said() {
  grep "$WM_LINES" "$DISPLAY_LOG" | busybox awk -v from="$1" 'NR >= from' | sed "s/^/C1 /"
  helix-display ctl list | sed "s/^/C1 list: /"
  wget -q -O - "$SHELL_URL/windows" | sed "s/^/C1 windows: /"
  echo
  busybox awk -v want="$2" -v what="$3" 'index($0, what) { n++ } n >= want' "$KIOSK_LOG" \
    | grep "helix-desktop:" | grep -v "helix-desktop: shows:" | sed "s/^/C1 /"
}

# How many lines of the window manager there are now: the next step says those after them.
mark() {
  grep -c "$WM_LINES" "$DISPLAY_LOG" > /tmp/c1-mark
}
since() {
  echo $(($(cat /tmp/c1-mark) + 1))
}

case "$1" in
  start)
    mkdir -p "$XDG_RUNTIME_DIR" "$HOME" /tmp/ui
    busybox chmod 700 "$XDG_RUNTIME_DIR"
    # The first boot's assistant, done (as in hito H's test): open, it covers the whole page, and
    # the page would stay over the windows.
    echo '{"done": true}' > /tmp/ui/setup.local.json
    launch display "$DISPLAY_LOG" helix-display
    wait_for "$DISPLAY_LOG" "ready on" 1 600 || exit 1
    launch serve "$SERVE_LOG" python3.12 -u /usr/share/helix/ui/serve.py --state-dir /tmp/ui
    wait_for "$SERVE_LOG" "Hélix shell:" 1 6000 || exit 1
    launch kiosk "$KIOSK_LOG" helix-kiosk
    wait_for "$KIOSK_LOG" "shell loaded: http://127.0.0.1:8090/" 1 36000 || exit 1
    wait_for "$DISPLAY_LOG" "window helix-desktop at 0,0" 1 600 || exit 1
    # The page asks serve.py what it has to ask, and tells helix-display its work area: the
    # programs open once it did, inside it (with a fixed 15 s, the first chain on Hélix opened
    # them before, at 32,32, under the page's top bar). At most an hour.
    wait_for "$DISPLAY_LOG" "the work area" 1 36000 || exit 1
    sleep 2
    # The two programs, as Inicio opens them. (Their numbers are not the same on both.)
    for app in helix-wev helix-simple-touch; do
      wget -q -O - --header "Content-Type: application/json" --post-data "{\"id\": \"$app\"}" "$SHELL_URL/launch" \
        | sed "s/\"pid\": [0-9]*/\"pid\": -/; s/^/C1 launch $app: /"
      echo
      case $app in
        helix-wev) wait_for "$DISPLAY_LOG" "window wev at" 1 1200 || exit 1 ;;
        *) wait_for "$DISPLAY_LOG" "window simple-touch at" 1 1200 || exit 1 ;;
      esac
    done
    # The taskbar hears of them (GET /windows?wait), and draws them.
    sleep 10
    settle 1 || exit 1
    said 1 1 "test mode" | sed "s/, [0-9]* input device(s)//"
    mark
    ;;
  move)
    wait_for "$DISPLAY_LOG" "key 87 up" 1 18000 || exit 1
    sleep 5
    settle 2 || exit 1
    said "$(since)" 2 "settled"
    mark
    ;;
  focus)
    wait_for "$DISPLAY_LOG" "key 87 up" 2 18000 || exit 1
    sleep 5
    settle 3 || exit 1
    said "$(since)" 3 "settled"
    mark
    ;;
  close)
    wait_for "$DISPLAY_LOG" "key 88 up" 1 18000 || exit 1
    wait_for "$DISPLAY_LOG" "simple-touch: " 1 600 || exit 1
    sleep 5
    settle 4 || exit 1
    said "$(since)" 4 "settled"
    ;;
  end)
    wait_for "$DISPLAY_LOG" "key 88 up" 2 18000 || exit 1
    for p in kiosk serve display; do kill -TERM "$(cat /tmp/c1-$p.pid)"; done
    n=0
    while ! grep -q "C1-ENDED display" "$DISPLAY_LOG" && [ "$n" -lt 120 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    # Why each client went is not compared (Linux may say ECONNRESET where Hélix says EPIPE).
    grep "client\|ended" "$DISPLAY_LOG" | sed "s/: [0-9]* frames in .*/: frames/; s/ ([^)]*)//; s/^/C1 /" | busybox sort
    # What the programs said besides: not compared.
    grep -v "helix-desktop:" "$KIOSK_LOG" | sed "s/^/C1-STDERR kiosk: /"
    sed "s/^/C1-STDERR serve: /" "$SERVE_LOG"
    ;;
esac
