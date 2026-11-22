#!/bin/sh
# ampliacion.md, J1: the steps of the test, the same on Hélix (from its boot test, tests_j1.rs, one
# step at a time) and on Linux (the init of kernel/j1.sh's Linux, j1-init.sh), with BusyBox's sh,
# as the user 1000. Each line it prints that starts with "J1 " is compared between the two. After
# the steps that end with a screenshot the boot says "J1 shot N"; the host (j1.py inject) takes it,
# sends the next input, then F11 (key 87), and F12 (key 88) the last time; after the last
# screenshot, F12 again, and only then does the end come (as C1's: the end could take the browser
# away before the host's screenshot 10, a race seen in C1's final pass of 2026-11-21).
#   sh j1-steps.sh start      helix-display and serve.py; the test's authority in the person's
#                             anchors; helix-web opened by serve.py as Inicio does (POST /launch),
#                             with the network not approved: its blank page (shot 1)
#   sh j1-steps.sh offline    the host opened https://helix-prueba.lan/: «Sin conexión» (shot 2)
#   sh j1-steps.sh close      (the network is on now) helix-web closed, by its window's close
#   sh j1-steps.sh blank      helix-web opened again: 15 s with its blank page (shot 3)
#   sh j1-steps.sh page       the host opened https://helix-prueba.lan/ (shot 4: J1.1)
#   sh j1-steps.sh link       the host clicked "Siguiente" (shot 5)
#   sh j1-steps.sh back       the host clicked Atrás (shot 6)
#   sh j1-steps.sh forward    the host clicked Adelante (shot 7)
#   sh j1-steps.sh download   the host clicked the download: the file in ~/Descargas (shot 8)
#   sh j1-steps.sh wrongname  the host opened https://helix-prueba.lan:8443/ (shot 9: J1.3)
#   sh j1-steps.sh expired    the host opened https://helix-prueba.lan:9443/ (shot 10: J1.3)
#   sh j1-steps.sh end        everything ends; what the programs said, not compared
export PATH=/usr/bin:/bin HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0 TZ=UTC
# What Hélix's rules ask of WebKit (docs/nucleo.md, N13), the same on Linux; helix-web sets them
# itself too.
export JSC_useJIT=0 GALLIUM_DRIVER=softpipe DRAW_USE_LLVM=0 WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 \
  WEBKIT_SKIA_CPU_PAINTING_THREADS=0 WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 \
  GST_PLUGIN_SYSTEM_PATH_1_0=/nonexistent
# serve.py starts programs without their output: helix-web says what it does in this file too.
export HELIX_WEB_TEST=1 HELIX_WEB_LOG=/tmp/j1-web.log
DISPLAY_LOG=/tmp/j1-display.log
SERVE_LOG=/tmp/j1-serve.log
WEB_LOG=/tmp/j1-web.log
SHELL_URL=http://127.0.0.1:8090
# BusyBox's own, the same on both.
grep() { busybox grep "$@"; }
sed() { busybox sed "$@"; }
mkdir() { busybox mkdir "$@"; }
sleep() { busybox sleep "$@"; }
cat() { busybox cat "$@"; }
wget() { busybox wget "$@"; }

# Starts the program $3... in the background, what it says going to $2, and its number to
# /tmp/j1-$1.pid. When it ends, a last line in $2 says how ("J1-ENDED" and its status).
launch() {
  name=$1
  log=$2
  shift 2
  (
    "$@" > "$log" 2>&1 &
    echo $! > "/tmp/j1-$name.pid"
    wait $!
    echo "J1-ENDED $name: $?" >> "$log"
  ) &
  while [ ! -s "/tmp/j1-$name.pid" ]; do sleep 0.1; done
}

# Waits until $1 has at least $3 lines with $2, for at most $4 tenths of a second, and while
# helix-display and serve.py run. If they do not come, says what the programs said (not
# compared), and fails.
wait_for() {
  n=0
  while c=$(grep -c "$2" "$1" 2> /dev/null); [ "${c:-0}" -lt "$3" ]; do
    n=$((n + 5))
    if [ "$n" -gt "$4" ] || grep -q "J1-ENDED" "$DISPLAY_LOG" "$SERVE_LOG" 2> /dev/null; then
      echo "J1 timeout: fewer than $3 \"$2\" in $1"
      for log in "$DISPLAY_LOG" "$SERVE_LOG" "$WEB_LOG"; do
        busybox tail -n 60 "$log" 2> /dev/null | sed "s|^|J1-LOG $log: |"
      done
      return 1
    fi
    sleep 0.5
  done
}

# Opens helix-web as Inicio does: serve.py runs its .desktop's Exec, and says its number (which is
# not the same on both: kept in /tmp/j1-web.pid, not compared).
open_web() {
  wget -q -O /tmp/j1-launch.json --header "Content-Type: application/json" --post-data '{"id": "helix-web"}' "$SHELL_URL/launch"
  sed "s/\"pid\": [0-9]*/\"pid\": -/; s/^/J1 launch: /" /tmp/j1-launch.json
  echo
  sed -n "s/.*\"pid\": \([0-9]*\).*/\1/p" /tmp/j1-launch.json > /tmp/j1-web.pid
}

# helix-web's number, for SIGUSR1.
web_pid() {
  cat /tmp/j1-web.pid
}

# The page in front has painted ("settled"), the $1-th time.
settle() {
  kill -USR1 "$(web_pid)"
  wait_for "$WEB_LOG" "helix-web: settled" "$1" 1200
}

# What the window manager and helix-web did since the step before (the lines after the counts in
# /tmp/j1-mark), the windows as helix-display lists them and as serve.py does. Not the keys (on
# Hélix the person's Ctrl+Alt+H reaches helix-display half), nor the pointer, nor the versions
# of the list.
WM_LINES="ready on\|window \|wm: \|button "
said() {
  marks=$(cat /tmp/j1-mark 2> /dev/null || echo "0 0")
  grep "$WM_LINES" "$DISPLAY_LOG" | busybox awk -v from="${marks% *}" 'NR > from' \
    | sed "s/, [0-9]* input device(s)//; s/^/J1 /"
  grep "helix-web: " "$WEB_LOG" | busybox awk -v from="${marks#* }" 'NR > from' | sed "s/^/J1 /"
  helix-display ctl list | sed "s/^end [0-9]*/end -/; s/^/J1 list: /"
  wget -q -O - "$SHELL_URL/windows" | sed "s/\"version\": [0-9]*/\"version\": -/; s/^/J1 windows: /"
  echo
  echo "$(grep -c "$WM_LINES" "$DISPLAY_LOG") $(grep -c "helix-web: " "$WEB_LOG")" > /tmp/j1-mark
}

# The F11 that says the host sent this step's input: the $1-th one.
input() {
  wait_for "$DISPLAY_LOG" "key 87 up" "$1" 18000
}

case "$1" in
  start)
    mkdir -p "$XDG_RUNTIME_DIR" "$HOME/.config/helix-web" /tmp/ui
    busybox chmod 700 "$XDG_RUNTIME_DIR"
    # The person trusts the test's authority, in her own anchors: the system does not.
    busybox cp /usr/share/helix/j1/ca.pem "$HOME/.config/helix-web/anchors.pem"
    echo "J1 anchors: $(busybox sha256sum "$HOME/.config/helix-web/anchors.pem" | busybox cut -c1-64)"
    : > "$WEB_LOG"
    launch display "$DISPLAY_LOG" helix-display
    wait_for "$DISPLAY_LOG" "ready on" 1 600 || exit 1
    launch serve "$SERVE_LOG" python3.12 -u /usr/share/helix/ui/serve.py --state-dir /tmp/ui
    wait_for "$SERVE_LOG" "Hélix shell:" 1 6000 || exit 1
    # Inicio's entry (only this one: the disk's other programs are not all in Linux's tree). Its line
    # comes a moment before it answers (on Linux, the first ask was refused once).
    n=0
    while ! wget -q -O /tmp/j1-apps.json "$SHELL_URL/apps" && [ "$n" -lt 20 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    echo "J1 apps: $(grep -o '"id": "helix-web", "name": "[^"]*", "icon": [a-z]*' /tmp/j1-apps.json)"
    open_web
    wait_for "$DISPLAY_LOG" "window helix-web at" 1 3000 || exit 1
    wait_for "$WEB_LOG" "helix-web: ready" 1 6000 || exit 1
    sleep 3
    settle 1 || exit 1
    said
    ;;
  offline)
    input 1 || exit 1
    wait_for "$WEB_LOG" "helix-web: loaded: https://helix-prueba.lan/ | Sin conexión" 1 6000 || exit 1
    sleep 2
    settle 2 || exit 1
    said
    ;;
  close)
    id=$(helix-display ctl list | grep " helix-web " | busybox awk '{ print $2 }' | busybox head -1)
    helix-display ctl close "$id" | sed "s/^/J1 close: /"
    wait_for "$WEB_LOG" "helix-web: window closed" 1 1200 || exit 1
    # Gone (serve.py collects it).
    n=0
    while kill -0 "$(web_pid)" 2> /dev/null && [ "$n" -lt 150 ]; do
      sleep 0.2
      n=$((n + 1))
    done
    echo "J1 closed: $(kill -0 "$(web_pid)" 2> /dev/null && echo still there || echo gone)"
    said
    ;;
  blank)
    open_web
    wait_for "$DISPLAY_LOG" "window helix-web at" 2 3000 || exit 1
    wait_for "$WEB_LOG" "helix-web: ready" 2 6000 || exit 1
    # The quiet: the browser open, with the network on and its blank page.
    sleep 15
    settle 3 || exit 1
    said
    ;;
  page)
    input 2 || exit 1
    wait_for "$WEB_LOG" "helix-web: loaded: https://helix-prueba.lan/ | Hélix: página de prueba" 1 6000 || exit 1
    sleep 2
    settle 4 || exit 1
    said
    ;;
  link)
    input 3 || exit 1
    wait_for "$WEB_LOG" "helix-web: loaded: https://helix-prueba.lan/segunda | Hélix: segunda página" 1 6000 || exit 1
    sleep 2
    settle 5 || exit 1
    said
    ;;
  back)
    input 4 || exit 1
    wait_for "$WEB_LOG" "helix-web: loaded: https://helix-prueba.lan/ | Hélix: página de prueba" 2 6000 || exit 1
    sleep 2
    settle 6 || exit 1
    said
    ;;
  forward)
    input 5 || exit 1
    wait_for "$WEB_LOG" "helix-web: loaded: https://helix-prueba.lan/segunda | Hélix: segunda página" 2 6000 || exit 1
    sleep 2
    settle 7 || exit 1
    said
    ;;
  download)
    input 6 || exit 1
    wait_for "$WEB_LOG" "helix-web: download finished:" 1 6000 || exit 1
    for f in "$HOME"/Descargas/*; do
      echo "J1 download: $(busybox sha256sum "$f" | sed "s|$HOME|~|") ($(busybox stat -c %s "$f") bytes, $(busybox stat -c %a "$HOME/Descargas") folder)"
    done
    sleep 2
    settle 8 || exit 1
    said
    ;;
  wrongname)
    input 7 || exit 1
    wait_for "$WEB_LOG" "helix-web: loaded: https://helix-prueba.lan:8443/ | Conexión no segura" 1 6000 || exit 1
    # The warning page is taller than the window: WebKit shows its scrollbar a moment when it
    # loads, and Linux's screenshot caught it fading at 2 s (2026-11-21). 5 s, on both.
    sleep 5
    settle 9 || exit 1
    said
    ;;
  expired)
    wait_for "$DISPLAY_LOG" "key 88 up" 1 18000 || exit 1
    wait_for "$WEB_LOG" "helix-web: loaded: https://helix-prueba.lan:9443/ | Conexión no segura" 1 6000 || exit 1
    sleep 5
    settle 10 || exit 1
    said
    ;;
  end)
    wait_for "$DISPLAY_LOG" "key 88 up" 2 18000 || exit 1
    kill -TERM "$(web_pid)" 2> /dev/null
    for p in serve display; do kill -TERM "$(cat /tmp/j1-$p.pid)"; done
    n=0
    while ! grep -q "J1-ENDED display" "$DISPLAY_LOG" && [ "$n" -lt 120 ]; do
      sleep 0.5
      n=$((n + 1))
    done
    # What the programs said besides: not compared.
    sed "s/^/J1-STDERR web: /" "$WEB_LOG"
    sed "s/^/J1-STDERR serve: /" "$SERVE_LOG"
    grep -v "pointer at" "$DISPLAY_LOG" | sed "s/^/J1-STDERR display: /"
    ;;
esac
