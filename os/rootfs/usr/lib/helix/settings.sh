#!/bin/sh
# helix-settings.service (docs/sistema.md, hito J): what the first boot's assistant chose lives in
# Datos (/var/lib/helix-data/settings, written by setup.py), the same for both slots; on every
# boot, before the desktop, the slot that boots takes it: the keyboard layout into
# /etc/helix/keyboard.conf (helix-desktop.service reads it), the time zone into /etc/localtime.
S=/var/lib/helix-data/settings
ZONEINFO=/usr/share/zoneinfo

if [ -s "$S/keyboard.conf" ] && ! cmp -s "$S/keyboard.conf" /etc/helix/keyboard.conf; then
  cp "$S/keyboard.conf" /etc/helix/keyboard.conf.new && mv /etc/helix/keyboard.conf.new /etc/helix/keyboard.conf
  echo "helix-settings: keyboard from Datos ($(sed -n 's/^XKB_DEFAULT_LAYOUT=//p' /etc/helix/keyboard.conf))"
fi
if [ -s "$S/timezone" ]; then
  zone=$(head -c 100 "$S/timezone" | tr -d '\n')
  case "$zone" in
    "" | /* | *..*) echo "helix-settings: a time zone that is not one in Datos ($zone): left as it is" ;;
    *)
      if [ -f "$ZONEINFO/$zone" ] && [ "$(readlink /etc/localtime)" != "$ZONEINFO/$zone" ]; then
        ln -sfn "$ZONEINFO/$zone" /etc/localtime.new && mv -T /etc/localtime.new /etc/localtime
        echo "$zone" > /etc/timezone
        echo "helix-settings: time zone from Datos ($zone)"
      fi ;;
  esac
fi
exit 0
