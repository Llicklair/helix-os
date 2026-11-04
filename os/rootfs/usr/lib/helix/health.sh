#!/bin/sh
# helix-health.service (docs/sistema.md, hito J): whether this boot came up well. Hélix watches
# (helix watch renews its status), the shell server answers on 127.0.0.1, and the desktop loaded
# the shell. Then boot-complete.target is reached, and systemd marks this boot's entry good (a
# version with tries left keeps them otherwise). If helix has failed (or keeps restarting), or it
# is not all up in 15 minutes, it fails, and the unit restarts the machine: the entry has one try
# fewer, and with none left systemd-boot boots the version before.
say() { echo "HELIX-HEALTH: $*" > /dev/console; echo "HELIX-HEALTH: $*"; }
version=$(cat /etc/helix/version 2> /dev/null || echo '?')

fresh() { # file seconds: it exists and was written in the last N seconds
  [ -s "$1" ] && [ $(( $(date +%s) - $(stat -c %Y "$1") )) -lt "$2" ]
}
shell() {
  python3 -c 'import urllib.request; urllib.request.urlopen("http://127.0.0.1:8090/lock", timeout=5)' 2> /dev/null
}
for _ in $(seq 900); do
  restarts=$(systemctl show -p NRestarts --value helix.service 2> /dev/null || echo 0)
  if systemctl is-failed -q helix.service || [ "${restarts:-0}" -ge 3 ]; then
    say "FAIL: version $version: helix does not run (it failed, $restarts restarts): this boot did not come up well"
    exit 1
  fi
  if fresh /run/helix/status.json 15 && shell && journalctl -b -o cat -t helix-desktop 2> /dev/null | grep -q "shell loaded"; then
    say "PASS: version $version came up well: Hélix watches, the shell answers, the desktop loaded"
    exit 0
  fi
  sleep 1
done
say "FAIL: version $version: not all up in 15 minutes: this boot did not come up well"
exit 1
