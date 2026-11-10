#!/bin/sh
# helix-boot-good.service (docs/sistema.md, hito M): this boot came up well (helix-health, so
# boot-complete.target), so the running slot's entry gets its 3 tries back: helix-b+2-1.efi becomes
# helix-b+3.efi. Every boot counts, then, not only a new version's: a slot that came up well and
# stops booting (a byte changed, a UKI the firmware refuses) spends its 3 tries, and systemd-boot
# boots the other one. It takes the place of systemd-bless-boot, which would take the counter away.
# Datos keeps which version came up well in each slot (/var/lib/helix-data/boot-good/A or B), for
# helix-update-report to tell "it no longer comes up" from "it did not come up".
set -eu
. /usr/lib/helix/slot.sh
say() { echo "HELIX-BOOT-GOOD: $*" > /dev/console 2> /dev/null || true; echo "HELIX-BOOT-GOOD: $*"; }
UKIS=/efi/EFI/Linux
GOOD=/var/lib/helix-data/boot-good

part=$(slot_partition || true)
label=$(blkid -o value -s PARTLABEL "$part" 2> /dev/null || true)
case "$label" in
  helix-a) slot=A ;;
  helix-b) slot=B ;;
  *) say "FAIL: the root (${part:-not found}) is not a slot's: no entry to give its tries back"; exit 1 ;;
esac
version=$(cat /etc/helix/version 2> /dev/null || echo '?')
ls "$UKIS" > /dev/null 2>&1 || true # the ESP's automount comes up on first use
entry=""
for f in "$UKIS/$label"*.efi; do
  [ -e "$f" ] || continue
  [ -z "$entry" ] || { say "FAIL: slot $slot has more than one entry ($(basename "$entry"), $(basename "$f")): none touched"; exit 1; }
  entry=$f
done
[ -n "$entry" ] || { say "FAIL: slot $slot has no entry in $UKIS"; exit 1; }
want=$UKIS/$label+3.efi
if [ "$entry" != "$want" ]; then
  mv "$entry" "$want"
  sync
fi
mkdir -p "$GOOD"
echo "$version $(date +%s)" > "$GOOD/$slot.new"
mv "$GOOD/$slot.new" "$GOOD/$slot"
sync
say "PASS: version $version came up well from slot $slot: its entry has its 3 tries again ($(basename "$entry") -> $(basename "$want"))"
# What «Acerca de este equipo» says (helix-update-report ran early in the boot): now, that it came up well.
python3 /usr/lib/helix/update-report.py > /dev/null || say "helix-update-report did not run again: «Acerca de este equipo» may still say this boot is being checked"
