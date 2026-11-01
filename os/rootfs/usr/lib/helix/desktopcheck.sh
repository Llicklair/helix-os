#!/bin/sh
# helix-desktopcheck.service (test image): after the boot self-test, checks that the desktop
# came up on tty1 showing this machine's immune system live, and that it does not leave the
# machine (docs/sistema.md, D1-D3). boot-test.sh takes the picture for D1.
say() { echo "HELIX-DESKTOP: $*" > /dev/console; echo "HELIX-DESKTOP: $*"; }
session() { journalctl -t helix-desktop -o cat --no-pager 2> /dev/null; }   # what kiosk.py says

for _ in $(seq 900); do [ -e /run/helix/selftest.done ] && break; sleep 1; done
# D2: two reports after the self-test that differ (it is live), and that tell the self-test's
# block on this machine.
first=""; live=no; shown=""
for _ in $(seq 180); do
  shown=$(session | sed -n 's/^helix-desktop: shows: //p' | tail -1)
  case "$shown" in
    *"He revisado"*bloqueado*)
      if [ -z "$first" ]; then first=$shown
      elif [ "$shown" != "$first" ]; then live=yes; break; fi ;;
  esac
  sleep 5
done
loaded=$(session | grep -c "^helix-desktop: shell loaded: http://127.0.0.1:8090/")
say "loaded the shell: ${loaded} time(s) (want 1 or more); it shows: ${shown:-nothing}"
say "what it shows changed after the self-test: $live (want yes)"

# D3: the page's request outside was refused by its CSP, the navigation by the session, and
# the session's open sockets only reach this machine.
csp=no; nav=no
session | grep -q "probe: a request .* refused by the page's CSP" && csp=yes
session | grep -q "refused to leave the machine: http://198.51.100.7/" && nav=yes
uid=$(id -u helix)
if command -v ss > /dev/null; then
  # The peer of every TCP and UDP socket that belongs to the session's user.
  ss -tunaHe | grep " uid:$uid " | awk '{print $6}' > /tmp/desktop-peers
  peers=$(sort /tmp/desktop-peers | uniq -c | tr -s ' ' | tr '\n' ',')
  outside=$(grep -cv '^127\.\|^0\.0\.0\.0:\|^\*:\|^\[::\]:\|^\[::1\]:' /tmp/desktop-peers)
else
  outside="unknown (no ss)"
fi
say "the page's request outside refused by its CSP: $csp; the navigation outside refused: $nav; sockets of the session: ${peers:-none} (outside: $outside)"
if [ "$loaded" -ge 1 ] && [ "$live" = yes ] && [ "$csp" = yes ] && [ "$nav" = yes ] && [ "$outside" = 0 ]; then
  say "PASS"
else
  say "FAIL"
  session | tail -30 > /dev/console
  journalctl -u helix-desktop -u helix-shell --no-pager -n 30 > /dev/console 2>&1
fi
