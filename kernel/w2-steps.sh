#!/bin/sh
# ampliacion.md, W2: the steps of the test, the same on Hélix (from its boot test, tests_w2.rs, one
# step at a time) and on Linux (the init of kernel/w2.sh's Linux, w2-init.sh), with BusyBox's sh,
# as the user 1000 (helix), at home in /wine as /etc/passwd says. Each line it prints that starts
# with "W2 " is compared between the two. After each step but the last the boot says "W2 shot N",
# and the host takes the screenshot and sends that step's input; it says it sent it with F11 (key
# 87), and the last one with F12 (key 88); after the last screenshot, F12 again, and only then does
# the end come (as C1's: the end could take the windows away before the host's screenshot 6, a race
# seen in C1's final pass of 2026-11-21). No desktop (the kiosk): the criteria are about the
# programs' windows, and what Inicio does is GET /apps and POST /launch, which the steps do.
#   sh w2-steps.sh start    helix-display and serve.py; Inicio's programs; the Notepad opened by
#                           serve.py (POST /launch) until its window is on the screen (shot 1;
#                           the host types "hola" and Ctrl+S)
#   sh w2-steps.sh dialog   its "Save as" is on the screen (shot 2; the host types hola.txt and
#                           Enter)
#   sh w2-steps.sh saved    ~/Documentos/hola.txt says "hola" (W2.1; shot 3; the host closes the
#                           Notepad with Alt+F4, and moves the pointer away)
#   sh w2-steps.sh program  the Notepad ended; the test program opened by serve.py, painted (W2.2:
#                           shot 4 is its window; the host clicks in it and types h)
#   sh w2-steps.sh input    what it said of the click and the key (W2.2; shot 5; the host clicks its
#                           title bar's close button)
#   sh w2-steps.sh close    WM_CLOSE, it ended with 0, and only wineserver was left, which went by
#                           itself (W2.3)
#   sh w2-steps.sh end      everything ends; what the programs said, not compared
export PATH=/usr/bin:/bin HOME=/wine XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0 TZ=UTC
DISPLAY_LOG=/tmp/w2-display.log
SERVE_LOG=/tmp/w2-serve.log
SHELL_URL=http://127.0.0.1:8090
NOTEPAD_LOG=$XDG_RUNTIME_DIR/helix-wine-notepad.log
PROGRAM_LOG=$XDG_RUNTIME_DIR/helix-wine-windows-check.log
# BusyBox's own, the same on both.
grep() { busybox grep "$@"; }
sed() { busybox sed "$@"; }
mkdir() { busybox mkdir "$@"; }
sleep() { busybox sleep "$@"; }
cat() { busybox cat "$@"; }
wget() { busybox wget "$@"; }

# Starts the program $3... in the background, what it says going to $2, and its number to
# /tmp/w2-$1.pid. When it ends, a last line in $2 says how ("W2-ENDED" and its status).
launch() {
  name=$1
  log=$2
  shift 2
  (
    "$@" > "$log" 2>&1 &
    echo $! > "/tmp/w2-$name.pid"
    wait $!
    echo "W2-ENDED $name: $?" >> "$log"
  ) &
  while [ ! -s "/tmp/w2-$name.pid" ]; do sleep 0.1; done
}

# Waits until $1 has at least $3 lines with $2, for at most $4 tenths of a second, and while the
# server and serve.py run. If they do not come, says what the programs said (not compared), and
# fails.
wait_for() {
  n=0
  while c=$(grep -c "$2" "$1" 2> /dev/null); [ "${c:-0}" -lt "$3" ]; do
    n=$((n + 5))
    if [ "$n" -gt "$4" ] || grep -q "W2-ENDED" "$DISPLAY_LOG" "$SERVE_LOG" 2> /dev/null; then
      echo "W2 timeout: fewer than $3 \"$2\" in $1"
      for log in "$DISPLAY_LOG" "$SERVE_LOG" "$NOTEPAD_LOG" "$PROGRAM_LOG"; do
        busybox tail -n 40 "$log" 2> /dev/null | sed "s|^|W2-LOG $log: |"
      done
      return 1
    fi
    sleep 0.5
  done
}

# What the window manager did since the step before (its lines from the $1-th on), and the
# windows as helix-display lists them and as serve.py does.
WM_LINES="ready on\|window \|wm: \|display socket"
said() {
  # (Linux has the machine's PS/2 keyboard and mouse besides: how many devices is not compared.)
  grep "$WM_LINES" "$DISPLAY_LOG" | busybox awk -v from="$1" 'NR >= from' | sed "s/, [0-9]* input device(s)//; s/^/W2 /"
  helix-display ctl list | sed "s/^/W2 list: /"
  wget -q -O - "$SHELL_URL/windows" | sed "s/^/W2 windows: /"
  echo
}
mark() {
  grep -c "$WM_LINES" "$DISPLAY_LOG" > /tmp/w2-mark
}
since() {
  echo $(($(cat /tmp/w2-mark) + 1))
}

# The Wine processes of this user (their program in /usr/lib/wine), by name: wineserver, or
# the name of the program of Windows.
wine_left() {
  me=$(busybox id -u)
  for d in /proc/[0-9]*; do
    busybox grep -q "^Uid:[[:space:]]*$me[[:space:]]" "$d/status" 2> /dev/null || continue
    case "$(busybox readlink "$d/exe" 2> /dev/null)" in
      /usr/lib/wine/*) ;;
      *) continue ;;
    esac
    comm=$(cat "$d/comm" 2> /dev/null)
    case "$comm" in
      wineserver*) echo wineserver ;;
      *) echo "$comm" ;;
    esac
  done | busybox sort | busybox tr '\n' ' '
}

launch_app() {
  wget -q -O - --header "Content-Type: application/json" --post-data "{\"id\": \"$1\"}" "$SHELL_URL/launch" \
    | sed "s/\"pid\": [0-9]*/\"pid\": -/; s/^/W2 launch $1: /"
  echo
}

case "$1" in
  start)
    mkdir -p "$XDG_RUNTIME_DIR" /tmp/w2ui
    busybox chmod 700 "$XDG_RUNTIME_DIR"
    echo '{"done": true}' > /tmp/w2ui/setup.local.json
    launch display "$DISPLAY_LOG" helix-display
    wait_for "$DISPLAY_LOG" "ready on" 1 600 || exit 1
    launch serve "$SERVE_LOG" python3.12 -u /usr/share/helix/ui/serve.py --state-dir /tmp/w2ui
    wait_for "$SERVE_LOG" "Hélix shell:" 1 6000 || exit 1
    # Inicio's list: the two programs of Windows are there.
    wget -q -O - "$SHELL_URL/apps" | sed "s/^/W2 apps: /"
    echo
    # The Notepad, as Inicio opens it. The first time, helix-wine makes the person's prefix, and
    # Wine starts its server and its services: at most two hours.
    launch_app helix-notepad
    wait_for "$DISPLAY_LOG" "window helix-notepad at" 1 72000 || exit 1
    # Until it has painted, and the caret is in its text.
    sleep 20
    said 1
    mark
    ;;
  dialog)
    wait_for "$DISPLAY_LOG" "key 87 up" 1 36000 || exit 1
    wait_for "$DISPLAY_LOG" "window helix-notepad at" 2 36000 || exit 1
    sleep 20
    said "$(since)"
    mark
    ;;
  saved)
    wait_for "$DISPLAY_LOG" "key 87 up" 2 36000 || exit 1
    n=0
    while [ ! -s "$HOME/Documentos/hola.txt" ] && [ "$n" -lt 1200 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    sleep 5
    echo "W2 hola.txt: $(busybox wc -c < "$HOME/Documentos/hola.txt" 2> /dev/null) bytes: $(cat "$HOME/Documentos/hola.txt" 2> /dev/null)"
    said "$(since)"
    mark
    ;;
  program)
    wait_for "$DISPLAY_LOG" "key 87 up" 3 36000 || exit 1
    wait_for "$NOTEPAD_LOG" "helix-wine: notepad ended with" 1 36000 || exit 1
    grep "helix-wine:" "$NOTEPAD_LOG" | sed "s/^/W2 /"
    launch_app helix-windows-check
    wait_for "$DISPLAY_LOG" "window helix-windows-check at" 1 36000 || exit 1
    wait_for "$PROGRAM_LOG" "^close: " 1 36000 || exit 1
    # Until it has painted and helix-display has shown it.
    sleep 20
    grep -v "^WM_" "$PROGRAM_LOG" | sed "s/^/W2 program: /"
    said "$(since)"
    mark
    ;;
  input)
    wait_for "$DISPLAY_LOG" "key 87 up" 4 36000 || exit 1
    # The F11 that said the input was sent comes to the program too (it has the keyboard).
    wait_for "$PROGRAM_LOG" "^WM_KEYDOWN 0x7A" 1 6000 || exit 1
    sleep 2
    grep "^WM_" "$PROGRAM_LOG" | sed "s/^/W2 program: /"
    ;;
  close)
    wait_for "$DISPLAY_LOG" "key 88 up" 1 36000 || exit 1
    wait_for "$PROGRAM_LOG" "helix-wine: windows-check ended with" 1 36000 || exit 1
    grep "^WM_CLOSE\|^helix-wine:" "$PROGRAM_LOG" | sed "s/^/W2 program: /"
    # W2.3: of the person's Wine, only wineserver is left, and then it goes by itself.
    n=0
    while left=$(wine_left); [ -n "$left" ] && [ "$left" != "wineserver " ] && [ "$n" -lt 2400 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    if [ -n "$left" ] && [ "$left" != "wineserver " ]; then
      echo "W2 W2.3: still running, 20 minutes after it ended: $left"
    else
      n=0
      while [ -n "$(wine_left)" ] && [ "$n" -lt 2400 ]; do
        sleep 0.5
        n=$((n + 1))
      done
      left=$(wine_left)
      if [ -z "$left" ]; then
        echo "W2 W2.3: only wineserver was left, and it went by itself"
      else
        echo "W2 W2.3: wineserver did not go: $left"
      fi
    fi
    busybox ls "$XDG_RUNTIME_DIR" | grep "^helix-app-" | sed "s/^/W2 display socket left: /"
    said "$(since)"
    ;;
  end)
    wait_for "$DISPLAY_LOG" "key 88 up" 2 36000 || exit 1
    for p in serve display; do kill -TERM "$(cat /tmp/w2-$p.pid)"; done
    n=0
    while ! grep -q "W2-ENDED display" "$DISPLAY_LOG" && [ "$n" -lt 120 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    # What the programs said besides: not compared.
    for log in "$NOTEPAD_LOG" "$PROGRAM_LOG" "$SERVE_LOG"; do
      sed "s|^|W2-STDERR $(busybox basename "$log"): |" "$log"
    done
    ;;
esac
