#!/bin/sh
# Hito N12 (docs/nucleo.md): the steps of the test, the same on Hélix (from its boot test,
# tests_n12.rs, one step at a time) and on Linux (the init of kernel/n12.sh's Linux), with
# BusyBox's sh. Each line it prints that starts with "N12 " is compared between the two.
#   sh n12-steps.sh start   helix-display and a wev, until wev's window is on the screen
#   sh n12-steps.sh input   until the host's input has come (its last key, F12, let go)
#   sh n12-steps.sh shm     weston-simple-shm for 3 s, killed (SIGKILL); then a second wev
#   sh n12-steps.sh end     the server ends (SIGTERM, every window closes): what each one said
export PATH=/usr/bin:/bin XDG_RUNTIME_DIR=/tmp/run WAYLAND_DISPLAY=wayland-0
LOG=/tmp/n12-display.log
# BusyBox's own, the same on both.
grep() { busybox grep "$@"; }
sed() { busybox sed "$@"; }
mkdir() { busybox mkdir "$@"; }
sleep() { busybox sleep "$@"; }
cat() { busybox cat "$@"; }

# Waits until the server's log has a line with $1, for at most $2 tenths of a second.
wait_for() {
  n=0
  while ! grep -q "$1" "$LOG" 2> /dev/null; do
    n=$((n + 1))
    if [ "$n" -gt "$2" ]; then
      echo "N12 timeout: no \"$1\" in the server's log"
      return 1
    fi
    sleep 0.1
  done
}

case "$1" in
  start)
    mkdir -p "$XDG_RUNTIME_DIR"
    helix-display > "$LOG" 2>&1 &
    echo $! > /tmp/n12-display.pid
    wait_for "ready on" 600 || exit 1
    wev > /tmp/n12-wev1.out 2> /tmp/n12-wev1.err &
    echo $! > /tmp/n12-wev1.pid
    wait_for "window wev at" 600 || exit 1
    # How many input devices there are is not compared: Linux has PS/2's too, which get nothing.
    grep "ready on\|window" "$LOG" | sed "s/, [0-9]* input device(s)//; s/^/N12 /"
    ;;
  input)
    wait_for "key 88 up" 1800 || exit 1
    grep "key \|button \|pointer at" "$LOG" | sed "s/^/N12 /"
    ;;
  shm)
    weston-simple-shm > /dev/null 2>&1 &
    shm=$!
    wait_for "simple-shm at" 600 || exit 1
    sleep 3
    kill -9 "$shm"
    wait_for "simple-shm: " 600 || exit 1
    wev > /tmp/n12-wev2.out 2> /tmp/n12-wev2.err &
    echo $! > /tmp/n12-wev2.pid
    wait_for "window wev at 128,128" 600 || exit 1
    grep "simple-shm\|window wev at 128" "$LOG" | sed "s/: [0-9]* frames in .*/: frames/; s/ ([^)]*)//; s/^/N12 /"
    # What is measured is said apart: it is not the same on both.
    grep "simple-shm: " "$LOG" | sed "s/^/N12-MEASURED /"
    ;;
  end)
    kill -TERM "$(cat /tmp/n12-display.pid)"
    wait_for "helix-display: ended" 600 || exit 1
    sed "s/time: [0-9]*/time: -/; s/^/N12 wev1: /" /tmp/n12-wev1.out
    sed "s/time: [0-9]*/time: -/; s/^/N12 wev2: /" /tmp/n12-wev2.out
    # Why each client went is not compared (Linux may say ECONNRESET where Hélix says EPIPE),
    # nor the order the two wev go in, when both close at once.
    grep "client\|ended" "$LOG" | sed "s/: [0-9]* frames in .*/: frames/; s/ ([^)]*)//; s/^/N12 /" | busybox sort
    # What the programs said on their standard error: not compared.
    sed "s/^/N12-STDERR wev1: /" /tmp/n12-wev1.err
    sed "s/^/N12-STDERR wev2: /" /tmp/n12-wev2.err
    ;;
esac
