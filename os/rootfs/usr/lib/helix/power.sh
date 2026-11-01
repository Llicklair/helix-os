#!/bin/sh
# helix-power.service: carries out what the desktop asked for. helix-shell leaves its
# request in /run/helix-ui/power, and the only requests there are are powering off and
# restarting (docs/sistema.md, hito G1).
REQUEST=/run/helix-ui/power
if [ -L "$REQUEST" ]; then
  rm -f "$REQUEST" # never follow a link the shell's user could have put there
  echo "helix-power: refused a request that is a link"
  exit 1
fi
action=$(head -c 16 "$REQUEST" 2> /dev/null | tr -d '\n')
rm -f "$REQUEST"
case "$action" in
  poweroff | reboot)
    echo "HELIX-POWER: the desktop asked to $action" > /dev/console
    exec systemctl "$action"
    ;;
  *)
    echo "helix-power: ignored a request that is neither poweroff nor reboot"
    exit 1
    ;;
esac
