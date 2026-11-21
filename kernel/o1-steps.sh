#!/bin/sh
# ampliacion.md, O1: the steps of the test, the same on Hélix (from its boot test, tests_o1.rs, one
# step at a time) and on Linux (the init of kernel/o1.sh's Linux, o1-init.sh), with BusyBox's sh,
# as the user 1000. Each line it prints that starts with "O1 " is compared between the two. After
# a step the boot says "O1 ready N" (the host sends the input of N) or "O1 shot N" (the host takes
# the screenshot N, then sends the next input); the host says each input ended with Scroll Lock
# (key 70), and the last with Pause (key 119): keys none of the programs does anything with (C1's
# F11 is the editor's full screen).
#   sh o1-steps.sh start    helix-display, the session bus (helix-session --bus), serve.py and the
#                           kiosk as in C1, until the desktop is settled; the calculator, opened by
#                           serve.py (POST /launch)                                   (ready 1)
#   sh o1-steps.sh calc     the host typed 12*34 and Enter (shot 1: O1.1)
#   sh o1-steps.sh editor   the host pressed Ctrl+C: what the calculator copied; the editor,
#                           opened by serve.py                                        (ready 2)
#   sh o1-steps.sh dialog   the host typed hola and Ctrl+S: the save dialog is there    (ready 3)
#   sh o1-steps.sh saved    the host gave it the name, o1.txt, and Enter: ~/o1.txt (shot 2: O1.2)
#   sh o1-steps.sh pasted   the host copied in the calculator and pasted in the editor, and saved
#                           (shot 3: O1.3)
#   sh o1-steps.sh note     the host copied in the editor and pasted in the quick note (shot 4: O1.3)
#   sh o1-steps.sh bus      the bus's folder and socket, and who is on it (O1.4)
#   sh o1-steps.sh other    as another account (ana): connecting to the bus (O1.4)
#   sh o1-steps.sh end      everything ends; what the programs said, not compared
export PATH=/usr/bin:/bin HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run-1000 WAYLAND_DISPLAY=wayland-0 TZ=UTC
# What Hélix's rules ask of WebKit (docs/nucleo.md, N13), the same on Linux.
export JSC_useJIT=0 GALLIUM_DRIVER=softpipe DRAW_USE_LLVM=0 WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 \
  WEBKIT_SKIA_CPU_PAINTING_THREADS=0 WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 \
  GST_PLUGIN_SYSTEM_PATH_1_0=/nonexistent
export HELIX_DESKTOP_TEST=1 HELIX_DESKTOP_NOW=1793786400000
# What a session gives its programs (helix-session, O1): the bus, and what GTK and GLib are to do.
export DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/run-1000/bus GTK_A11Y=none NO_AT_BRIDGE=1 GSETTINGS_BACKEND=keyfile \
  GSK_RENDERER=cairo
DISPLAY_LOG=/tmp/o1-display.log
KIOSK_LOG=/tmp/o1-kiosk.log
SERVE_LOG=/tmp/o1-serve.log
BUS_LOG=/tmp/o1-bus.log
SHELL_URL=http://127.0.0.1:8090
BUS=/tmp/run-1000/bus
# BusyBox's own, the same on both.
grep() { busybox grep "$@"; }
sed() { busybox sed "$@"; }
mkdir() { busybox mkdir "$@"; }
sleep() { busybox sleep "$@"; }
cat() { busybox cat "$@"; }
wget() { busybox wget "$@"; }
stat() { busybox stat "$@"; }

# Starts the program $3... in the background, what it says going to $2, and its number to
# /tmp/o1-$1.pid. When it ends, a last line in $2 says how ("O1-ENDED" and its status).
launch() {
  name=$1
  log=$2
  shift 2
  (
    "$@" > "$log" 2>&1 &
    echo $! > "/tmp/o1-$name.pid"
    wait $!
    echo "O1-ENDED $name: $?" >> "$log"
  ) &
  while [ ! -s "/tmp/o1-$name.pid" ]; do sleep 0.1; done
}

# Waits until $1 has at least $3 lines with $2, for at most $4 tenths of a second, and while the
# server, the bus, serve.py and the kiosk run. If they do not come, says what the programs said
# (not compared), and fails.
wait_for() {
  n=0
  while c=$(grep -c "$2" "$1" 2> /dev/null); [ "${c:-0}" -lt "$3" ]; do
    n=$((n + 5))
    if [ "$n" -gt "$4" ] || grep -q "O1-ENDED" "$DISPLAY_LOG" "$BUS_LOG" "$SERVE_LOG" "$KIOSK_LOG" 2> /dev/null; then
      echo "O1 timeout: fewer than $3 \"$2\" in $1"
      for log in "$DISPLAY_LOG" "$BUS_LOG" "$SERVE_LOG" "$KIOSK_LOG"; do
        busybox tail -n 60 "$log" 2> /dev/null | sed "s|^|O1-LOG $log: |"
      done
      return 1
    fi
    sleep 0.5
  done
}

# Until the file $1 says $2 (with its last newline), for at most $3 tenths of a second.
wait_file() {
  n=0
  while [ "$(cat "$1" 2> /dev/null)" != "$2" ]; do
    n=$((n + 5))
    if [ "$n" -gt "$3" ]; then
      echo "O1 timeout: $1 says \"$(cat "$1" 2> /dev/null | busybox head -c 200)\", not \"$2\""
      return 1
    fi
    sleep 0.5
  done
}

# The kiosk paints the page whole again and says so (with the taskbar's windows): its $1-th time.
settle() {
  kill -USR1 "$(cat /tmp/o1-kiosk.pid)"
  wait_for "$KIOSK_LOG" "settled" "$1" 600 || return 1
  grep "helix-desktop:.*settled" "$KIOSK_LOG" | sed -n "${1}p" | sed "s/^/O1 /"
}

# The host's input of a step came: its Scroll Lock (the $1-th), or its Pause. Then the programs
# are given time to show it (GTK 4 and WebKit paint on the CPU, under emulation).
input_came() {
  if [ "$1" = end ]; then
    wait_for "$DISPLAY_LOG" "key 119 up" 1 36000 || return 1
  else
    wait_for "$DISPLAY_LOG" "key 70 up" "$1" 36000 || return 1
  fi
  sleep 15
}

# What the window manager did and was given since the step before (its lines from the $1-th on),
# without where the pointer went or the keys (the host's input, not compared), and the windows.
WM_LINES="ready on\|window \|wm: \|selection\|the work area"
said() {
  grep "$WM_LINES" "$DISPLAY_LOG" | busybox awk -v from="$1" 'NR >= from' | sed "s/, [0-9]* input device(s)//; s/^/O1 /"
  helix-display ctl list | sed "s/^/O1 list: /"
}
mark() {
  grep -c "$WM_LINES" "$DISPLAY_LOG" > /tmp/o1-mark
}
since() {
  echo $(($(cat /tmp/o1-mark) + 1))
}

# serve.py opens the application $1 (its .desktop file, as Inicio does), and its window comes.
open_app() {
  wget -q -O - --header "Content-Type: application/json" --post-data "{\"id\": \"$1\"}" "$SHELL_URL/launch" \
    | sed "s/\"pid\": [0-9]*/\"pid\": -/; s/^/O1 launch $1: /"
  echo
  wait_for "$DISPLAY_LOG" "window $1 at" 1 6000 || return 1
}

# A file of the person's: what it says, whose it is, and its permissions.
about() {
  echo "O1 $2: $(stat -c '%U %a' "$1" 2> /dev/null), it says \"$(cat "$1" 2> /dev/null)\""
}

case "$1" in
  start)
    mkdir -p "$XDG_RUNTIME_DIR" "$HOME/.config/glib-2.0/settings" /tmp/ui
    busybox chmod 700 "$XDG_RUNTIME_DIR"
    # The first boot's assistant, done (as in C1); and, the test's own, GTK without animations and
    # with a text cursor that does not blink, as the desktop's test mode, so that the screenshots
    # can be the same (the editor's saving bar went away in its fade on Hélix and not on Linux).
    echo '{"done": true}' > /tmp/ui/setup.local.json
    printf '[org/gnome/desktop/interface]\ncursor-blink=false\nenable-animations=false\n' > "$HOME/.config/glib-2.0/settings/keyfile"
    launch display "$DISPLAY_LOG" helix-display
    wait_for "$DISPLAY_LOG" "ready on" 1 600 || exit 1
    launch bus "$BUS_LOG" helix-session --bus
    wait_for "$BUS_LOG" "the session bus at" 1 1200 || exit 1
    # (What dbus-daemon says besides is not compared: on Hélix, that it has no inotify.)
    grep -o "helix-session: the session bus at .*" "$BUS_LOG" | sed "s/^/O1 /"
    launch serve "$SERVE_LOG" python3.12 -u /usr/share/helix/ui/serve.py --state-dir /tmp/ui
    wait_for "$SERVE_LOG" "Hélix shell:" 1 6000 || exit 1
    launch kiosk "$KIOSK_LOG" helix-kiosk
    wait_for "$KIOSK_LOG" "shell loaded: http://127.0.0.1:8090/" 1 36000 || exit 1
    wait_for "$DISPLAY_LOG" "window helix-desktop at 0,0" 1 600 || exit 1
    wait_for "$DISPLAY_LOG" "the work area" 1 36000 || exit 1
    sleep 2
    open_app org.gnome.Calculator || exit 1
    # GTK 4 paints its first frames on the CPU.
    sleep 20
    said 1
    mark
    ;;
  calc)
    input_came 1 || exit 1
    settle 1 || exit 1
    said "$(since)"
    mark
    ;;
  editor)
    input_came 2 || exit 1
    helix-display ctl selection | sed "s/^/O1 the calculator copied: /"
    open_app org.gnome.TextEditor || exit 1
    sleep 20
    said "$(since)"
    mark
    ;;
  dialog)
    input_came 3 || exit 1
    # The save dialog: the editor's second window.
    wait_for "$DISPLAY_LOG" "window gnome-text-editor at" 1 6000 || exit 1
    sleep 10
    said "$(since)"
    mark
    ;;
  saved)
    input_came 4 || exit 1
    wait_file "$HOME/o1.txt" hola 1200 || exit 1
    # The editor shows a bar under its header while it saves, and takes it away after: under
    # emulation, a while after the file is there (on Linux it was still there 15 s after).
    sleep 30
    # The editor shows a bar under its header while it saves, and takes it away after: under
    # emulation, a while after the file is there (on Linux it was still there 15 s after).
    sleep 30
    about "$HOME/o1.txt" "~/o1.txt"
    settle 2 || exit 1
    said "$(since)"
    mark
    ;;
  pasted)
    input_came 5 || exit 1
    wait_file "$HOME/o1.txt" 408 1200 || exit 1
    sleep 30
    about "$HOME/o1.txt" "~/o1.txt"
    helix-display ctl selection | sed "s/^/O1 the selection: /"
    settle 3 || exit 1
    said "$(since)"
    mark
    ;;
  note)
    input_came 6 || exit 1
    # The page saves the note a moment after it changes, in serve.py's state folder.
    n=0
    while ! grep -q 408 /tmp/ui/vfs.local.json 2> /dev/null && [ "$n" -lt 120 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    echo "O1 note: $(python3.12 -c 'import json, sys; print(json.load(open(sys.argv[1]))["tree"]["Documentos"].get("Nota rápida.txt"))' /tmp/ui/vfs.local.json)"
    helix-display ctl selection | sed "s/^/O1 the selection: /"
    settle 4 || exit 1
    said "$(since)"
    mark
    ;;
  bus)
    input_came end || exit 1
    echo "O1 bus folder: $(stat -c '%U %a %F' "$XDG_RUNTIME_DIR")"
    echo "O1 bus socket: $(stat -c '%U %a %F' "$BUS")"
    # Who is on it: each connection's process and user, as the bus knows them (its peers'
    # SO_PEERCRED), for the two programs. The calculator takes no name of its own (GApplication's
    # NON_UNIQUE); the editor does.
    # (A connection may go between the list and the question: dbus-send's own, before.)
    ask() {
      dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus "org.freedesktop.DBus.$1" $2 2> /dev/null \
        | busybox awk 'NR > 1 && $1 != "array" && $1 != "]" { gsub(/"/, "", $2); print $2 }'
    }
    names=$(ask ListNames)
    for n in $names; do
      pid=$(ask GetConnectionUnixProcessID "string:$n")
      [ -n "$pid" ] && [ -e "/proc/$pid/cmdline" ] || continue
      uid=$(ask GetConnectionUnixUser "string:$n")
      prog=$(busybox basename "$(busybox tr '\0' '\n' < /proc/$pid/cmdline 2> /dev/null | busybox head -1)")
      case "$prog" in
        gnome-calculator | gnome-text-editor)
          case "$n" in :*) n="(a connection)" ;; esac
          echo "O1 on the bus: $prog, user $uid, $n"
          ;;
      esac
    done | busybox sort
    ;;
  other)
    # As another account: its connect to the bus's socket.
    python3.12 -c '
import socket
s = socket.socket(socket.AF_UNIX)
try:
    s.connect("/tmp/run-1000/bus")
    print("O1 another account connects to the bus: yes")
except OSError as e:
    print("O1 another account connects to the bus: no,", "EACCES" if e.errno == 13 else e)
'
    ;;
  end)
    for p in kiosk serve bus display; do kill -TERM "$(cat /tmp/o1-$p.pid)"; done
    n=0
    while ! grep -q "O1-ENDED display" "$DISPLAY_LOG" && [ "$n" -lt 120 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    # What the programs said besides: not compared.
    grep "client\|ended" "$DISPLAY_LOG" | sed "s/^/O1-STDERR display: /"
    sed "s/^/O1-STDERR bus: /" "$BUS_LOG"
    grep -v "helix-desktop:" "$KIOSK_LOG" | sed "s/^/O1-STDERR kiosk: /"
    sed "s/^/O1-STDERR serve: /" "$SERVE_LOG"
    ;;
esac
