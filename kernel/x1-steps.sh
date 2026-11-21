#!/bin/sh
# ampliacion.md, X1: the steps of the test, the same on Hélix (from its boot test, tests_x1.rs, one
# step at a time) and on Linux (the init of kernel/x1.sh's Linux, x1-init.sh), with BusyBox's sh,
# as the user 1000. Each line it prints that starts with "X1 " is compared between the two. After
# each step but the last two the boot says "X1 shot N", and the host takes the screenshot; it says
# it sent the next input with F11 (key 87), and the last one with F12 (key 88).
#   sh x1-steps.sh start   helix-display, serve.py and helix-kiosk as in C1, until the desktop is
#                          loaded; then xterm and xeyes, opened by serve.py (POST /launch), each
#                          with its own Xwayland, until both are on the screen; each server's
#                          windows (xwininfo) and how many Xwayland run; settled (shot 1: X1.1,
#                          X1.4)
#   sh x1-steps.sh type    the host clicked on xterm and typed `echo hola > ~/x1.txt` (shot 2: X1.2)
#   sh x1-steps.sh move    the host dragged xterm by its title (shot 3: X1.3)
#   sh x1-steps.sh focus   the host clicked on xeyes (shot 4: X1.3)
#   sh x1-steps.sh close   the host clicked on xeyes' close button: it went, and its Xwayland
#                          (shot 5: X1.3)
#   sh x1-steps.sh xev     xev, through `helix-display x11` as a person would run it, until it is
#                          on the screen (shot 6)
#   sh x1-steps.sh events  the host moved the pointer into xev, clicked and typed: what xev wrote,
#                          without its times (X1.2)
#   sh x1-steps.sh end     everything ends; what the programs said, not compared
export PATH=/usr/bin:/bin HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0 TZ=UTC SHELL=/bin/sh
# What Hélix's rules ask of WebKit (docs/nucleo.md, N13), the same on Linux.
export JSC_useJIT=0 GALLIUM_DRIVER=softpipe DRAW_USE_LLVM=0 WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 \
  WEBKIT_SKIA_CPU_PAINTING_THREADS=0 WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 \
  GST_PLUGIN_SYSTEM_PATH_1_0=/nonexistent
export HELIX_DESKTOP_TEST=1 HELIX_DESKTOP_NOW=1793786400000
DISPLAY_LOG=/tmp/x1-display.log
KIOSK_LOG=/tmp/x1-kiosk.log
SERVE_LOG=/tmp/x1-serve.log
SHELL_URL=http://127.0.0.1:8090
# BusyBox's own, the same on both.
grep() { busybox grep "$@"; }
sed() { busybox sed "$@"; }
mkdir() { busybox mkdir "$@"; }
sleep() { busybox sleep "$@"; }
cat() { busybox cat "$@"; }
wget() { busybox wget "$@"; }

# Starts the program $3... in the background, what it says going to $2, and its number to
# /tmp/x1-$1.pid. When it ends, a last line in $2 says how ("X1-ENDED" and its status).
launch() {
  name=$1
  log=$2
  shift 2
  (
    "$@" > "$log" 2>&1 &
    echo $! > "/tmp/x1-$name.pid"
    wait $!
    echo "X1-ENDED $name: $?" >> "$log"
  ) &
  while [ ! -s "/tmp/x1-$name.pid" ]; do sleep 0.1; done
}

# Waits until $1 has at least $3 lines with $2, for at most $4 tenths of a second, and while the
# server, serve.py and the kiosk run. If they do not come, says what the programs said (not
# compared), and fails.
wait_for() {
  n=0
  while c=$(grep -c "$2" "$1" 2> /dev/null); [ "${c:-0}" -lt "$3" ]; do
    n=$((n + 5))
    if [ "$n" -gt "$4" ] || grep -q "X1-ENDED" "$DISPLAY_LOG" "$SERVE_LOG" "$KIOSK_LOG" 2> /dev/null; then
      echo "X1 timeout: fewer than $3 \"$2\" in $1"
      for log in "$DISPLAY_LOG" "$SERVE_LOG" "$KIOSK_LOG" /tmp/x1-xev.err; do
        busybox tail -n 60 "$log" 2> /dev/null | sed "s|^|X1-LOG $log: |"
      done
      return 1
    fi
    sleep 0.5
  done
}

# The kiosk settles the page (SIGUSR1) once more: the times are counted in /tmp/x1-settles.
settle() {
  s=$(($(cat /tmp/x1-settles 2> /dev/null || echo 0) + 1))
  echo "$s" > /tmp/x1-settles
  kill -USR1 "$(cat /tmp/x1-kiosk.pid)"
  wait_for "$KIOSK_LOG" "settled" "$s" 600
}

# Settles until the page's taskbar shows $1 (the page hears of the windows when it can: under
# emulation, WebKit takes seconds for each request), at most 8 times; and then once more, 10 s
# later: what came meanwhile (a button's icon) painted only a part of the page, and the corners
# next to it come out ±1 (docs/nucleo.md, N13), on one system and not on the other.
settle_until() {
  k=0
  while settle || return 1; k=$((k + 1)); [ "$k" -lt 8 ]; do
    if grep "helix-desktop: settled" "$KIOSK_LOG" | busybox tail -n 1 | grep -q "$1"; then
      sleep 10
      settle
      return
    fi
    sleep 10
  done
  # Not seen: the comparison says what it showed.
  return 0
}

# What the window manager did and was given since the step before (its lines from the $1-th on),
# the windows as helix-display lists them and as serve.py does, and the kiosk's lines from the
# $2-th "$3" on (not what it reports every 15 s).
WM_LINES="ready on\|window \|wm: \|x11: \|key \|button "
said() {
  grep "$WM_LINES" "$DISPLAY_LOG" | busybox awk -v from="$1" 'NR >= from' | sed "s/^/X1 /"
  helix-display ctl list | sed "s/^/X1 list: /"
  wget -q -O - "$SHELL_URL/windows" | sed "s/^/X1 windows: /"
  echo
  kiosk "$2" "$3"
}

# The kiosk's lines from the $1-th "$2" on; of its "settled" lines, only the last: how many times
# the page had to settle to show the windows is not the same on both.
kiosk() {
  busybox awk -v want="$1" -v what="$2" 'index($0, what) { n++ } n >= want' "$KIOSK_LOG" \
    | grep "helix-desktop:" | grep -v "helix-desktop: shows:\|helix-desktop: settled" | sed "s/^/X1 /"
  grep "helix-desktop: settled" "$KIOSK_LOG" | busybox tail -n 1 | sed "s/^/X1 /"
}

mark() {
  grep -c "$WM_LINES" "$DISPLAY_LOG" > /tmp/x1-mark
  cat /tmp/x1-settles > /tmp/x1-mark-settles
}
since() {
  echo $(($(cat /tmp/x1-mark) + 1))
}
# The first settle of this step.
settled_since() {
  echo $(($(cat /tmp/x1-mark-settles) + 1))
}

# X1.4: the windows each X server has (its root's tree, as xwininfo writes it), and how many
# Xwayland run.
servers() {
  for d in $1; do
    DISPLAY=$d xwininfo -root -tree 2>&1 | grep . | sed "s/^/X1 xwininfo $d: /"
  done
  echo "X1 Xwayland running: $(busybox pidof Xwayland | busybox wc -w)"
}

# Where X11 has xterm's window now (the root's coordinates are the screen's).
xterm_at() {
  w=$(DISPLAY=:1 xwininfo -root -tree | grep '"XTerm"' | busybox awk '{ print $1 }')
  DISPLAY=:1 xwininfo -id "$w" | grep "Absolute upper-left\|Width:\|Height:" | sed "s/^ */X1 xterm on :1: /"
}

case "$1" in
  start)
    mkdir -p "$XDG_RUNTIME_DIR" "$HOME" /tmp/ui
    busybox chmod 700 "$XDG_RUNTIME_DIR"
    # The first boot's assistant, done (as in hito H's test and C1's).
    echo '{"done": true}' > /tmp/ui/setup.local.json
    launch display "$DISPLAY_LOG" helix-display
    wait_for "$DISPLAY_LOG" "ready on" 1 600 || exit 1
    launch serve "$SERVE_LOG" python3.12 -u /usr/share/helix/ui/serve.py --state-dir /tmp/ui
    wait_for "$SERVE_LOG" "Hélix shell:" 1 6000 || exit 1
    launch kiosk "$KIOSK_LOG" helix-kiosk
    wait_for "$KIOSK_LOG" "shell loaded: http://127.0.0.1:8090/" 1 36000 || exit 1
    wait_for "$DISPLAY_LOG" "window helix-desktop at 0,0" 1 600 || exit 1
    wait_for "$DISPLAY_LOG" "the work area" 1 36000 || exit 1
    sleep 2
    # The two programs of X11, as Inicio opens them. (Their numbers are not the same on both.)
    for app in debian-xterm helix-xeyes; do
      wget -q -O - --header "Content-Type: application/json" --post-data "{\"id\": \"$app\"}" "$SHELL_URL/launch" \
        | sed "s/\"pid\": [0-9]*/\"pid\": -/; s/^/X1 launch $app: /"
      echo
      case $app in
        debian-xterm) wait_for "$DISPLAY_LOG" "window XTerm at" 1 3000 || exit 1 ;;
        *) wait_for "$DISPLAY_LOG" "window XEyes at" 1 3000 || exit 1 ;;
      esac
    done
    # The taskbar hears of them (GET /windows?wait), and draws them.
    sleep 10
    servers ":1 :2"
    settle_until "taskbar: xeyes, xterm$" || exit 1
    said 1 1 "test mode" | sed "s/, [0-9]* input device(s)//"
    mark
    ;;
  type)
    wait_for "$DISPLAY_LOG" "key 87 up" 1 18000 || exit 1
    n=0
    while [ "$(cat "$HOME/x1.txt" 2> /dev/null)" != hola ] && [ "$n" -lt 300 ]; do
      sleep 0.2
      n=$((n + 1))
    done
    echo "X1 x1.txt: $(cat "$HOME/x1.txt" 2>&1)"
    sleep 5
    settle_until "taskbar: xterm, xeyes$" || exit 1
    said "$(since)" "$(settled_since)" "settled"
    mark
    ;;
  move)
    wait_for "$DISPLAY_LOG" "key 87 up" 2 18000 || exit 1
    sleep 5
    xterm_at
    settle_until "taskbar: xterm, xeyes$" || exit 1
    said "$(since)" "$(settled_since)" "settled"
    mark
    ;;
  focus)
    wait_for "$DISPLAY_LOG" "key 87 up" 3 18000 || exit 1
    sleep 5
    settle_until "taskbar: xeyes, xterm$" || exit 1
    said "$(since)" "$(settled_since)" "settled"
    mark
    ;;
  close)
    wait_for "$DISPLAY_LOG" "key 87 up" 4 18000 || exit 1
    wait_for "$DISPLAY_LOG" "x11: :2 gone" 1 1200 || exit 1
    sleep 5
    servers ":1"
    echo "X1 /tmp/.X11-unix: $(busybox ls /tmp/.X11-unix | busybox tr '\n' ' ')"
    settle_until "taskbar: xterm$" || exit 1
    said "$(since)" "$(settled_since)" "settled"
    mark
    ;;
  xev)
    # As a person would from a terminal: its events go to a file.
    (helix-display x11 xev > /tmp/x1-xev.out 2> /tmp/x1-xev.err &)
    wait_for "$DISPLAY_LOG" "window xev at" 1 3000 || exit 1
    sleep 5
    settle_until "taskbar: Event Tester, xterm$" || exit 1
    said "$(since)" "$(settled_since)" "settled"
    mark
    ;;
  events)
    wait_for "$DISPLAY_LOG" "key 88 up" 1 18000 || exit 1
    sleep 3
    said "$(since)" "$(settled_since)" "settled" | grep -v "^X1 helix-desktop:"
    # What xev wrote (X1.2), without its times, its serials (how many of xev's requests the server
    # had done when the event came: while xev starts, that races with the window manager's
    # requests) and the first number of a KeymapNotify, which is no key: Xlib leaves that byte as it
    # was in its queue (docs/ampliacion.md, X1, the note of 2026-11-21).
    sed "s/time [0-9]*/time -/; s/serial [0-9]*/serial -/; s/keys:  [0-9]* */keys:  -   /" /tmp/x1-xev.out | grep . \
      | sed "s/^/X1 xev: /"
    ;;
  end)
    kill -TERM "$(busybox pidof xev)" 2> /dev/null
    sleep 2
    for p in kiosk serve display; do kill -TERM "$(cat /tmp/x1-$p.pid)"; done
    n=0
    while ! grep -q "X1-ENDED display" "$DISPLAY_LOG" && [ "$n" -lt 120 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    # Why each client went is not compared (Linux may say ECONNRESET where Hélix says EPIPE).
    grep "client\|ended" "$DISPLAY_LOG" | sed "s/: [0-9]* frames in .*/: frames/; s/ ([^)]*)//; s/^/X1 /" | busybox sort
    # What the programs said besides: not compared.
    grep -v "helix-desktop:" "$KIOSK_LOG" | sed "s/^/X1-STDERR kiosk: /"
    sed "s/^/X1-STDERR serve: /" "$SERVE_LOG"
    sed "s/^/X1-STDERR xev: /" /tmp/x1-xev.err
    ;;
esac
