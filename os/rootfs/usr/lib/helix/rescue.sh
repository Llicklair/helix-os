#!/bin/sh
# Hito M (docs/sistema.md): Hélix's rescue. The rescue entry (helix-rescue.efi: a UKI signed with
# db, with the disk's kernel and initrd and helix.rescue on its command line) boots by itself when
# no slot has tries left, and can be chosen in systemd-boot's menu; scripts/local-top/helix-root
# runs this instead of finding a root.
#
# It runs from memory: it mounts no slot and not Datos, only the EFI system partition. Of each
# slot it says, on the screen (tty1, in Spanish, like the desktop) and on the serial console (in
# English): its version, its tries, whether db signed its UKI, and whether its blocks match the
# root hash that UKI carries (dm-verity over the whole slot, without restart_on_corruption: a block
# that does not match is reported, not used). Then it looks for update disks (file system label
# helix-update) and checks each as helix-update does: SHA256SUMS signed with the update key, a
# version not older than the newest on this disk, the UKI signed with db, and, before writing,
# every piece against its SHA-256. With a key it writes one into a slot whose blocks do not match
# (if both match, into the one with the older version), with 3 tries, notes it on the EFI system
# partition (/EFI/helix/rescue.json), and restarts. It waits for the person and never restarts by
# itself.
# Tools: the shell and klibc's, and what hooks/helix-root brings (/usr/lib/helix/bin: grep, dd,
# sha256sum, openssl, sbverify, wc, date, head, printf; blkid, dmsetup, tail, tr).
PATH=/usr/lib/helix/bin:/sbin:/usr/sbin:/bin:/usr/bin
export PATH
LOADER=4a67b082-0a4c-41cf-b6c7-440b29bb8c4f
VARS=/sys/firmware/efi/efivars
DB=/etc/helix/secureboot-db.crt
UPDATE_KEY=/etc/helix/update-key.pem
R=/run/helix-rescue
ESP_DIR=$R/esp
TTY=/dev/tty1

log() { echo "HELIX-RESCUE: $*" > /dev/console 2> /dev/null; }
# A line of the screen, and the same line on the serial console, for the test to read.
show() {
  printf '%s\n' "$*" > "$TTY" 2> /dev/null
  echo "HELIX-RESCUE-SCREEN: $*" > /dev/console 2> /dev/null
}
# Restart and power off: klibc's reboot and poweroff (reboot(2)), and if they come back, the
# kernel's sysrq. In the first pass of hito M the restart after writing a slot came back without
# restarting, with the kernel's messages off: now they are on again first, and whatever happens is
# said.
leave() { # reboot b | poweroff o
  sync
  umount "$ESP_DIR" 2> /dev/null
  echo "7 4 1 7" > /proc/sys/kernel/printk 2> /dev/null
  log "$1 now"
  said=$($1 2>&1)
  log "$1 came back (exit $?, '$said'): the kernel's sysrq $2"
  sync
  echo "$2" > /proc/sysrq-trigger
  sleep 10
  log "the machine is still here after $1 and sysrq $2"
  echo "1 4 1 7" > /proc/sys/kernel/printk 2> /dev/null
}
restart() { leave reboot b; }
power_off() { leave poweroff o; }
# The kernel's own messages (dm-verity's, while the slots are read) stay off the screen; the
# rescue says what they mean.
echo "1 4 1 7" > /proc/sys/kernel/printk 2> /dev/null
mkdir -p "$R" "$ESP_DIR"

# --- the disk this booted from ---------------------------------------------------------------
mounted=no
if [ ! -e "$VARS/LoaderDevicePartUUID-$LOADER" ]; then
  mount -t efivarfs efivarfs "$VARS" 2> /dev/null && mounted=yes
fi
efivar() { [ -r "$VARS/$1-$LOADER" ] && tail -c +5 "$VARS/$1-$LOADER" | tr -d '\000'; }
ESP_UUID=$(efivar LoaderDevicePartUUID | tr 'A-Z' 'a-z')
SELECTED=$(efivar LoaderEntrySelected)
[ "$mounted" = yes ] && umount "$VARS"
ESP=""
tries=0
while [ -z "$ESP" ] && [ $tries -lt 30 ]; do
  set -- $(blkid -t PARTUUID="$ESP_UUID" -o device 2> /dev/null)
  ESP=${1:-}
  [ -n "$ESP" ] || sleep 1
  tries=$((tries + 1))
done
DISK=""
if [ -n "$ESP" ]; then
  for d in /sys/block/*; do
    [ -e "$d/${ESP##*/}" ] && DISK=${d##*/}
  done
fi
modprobe nls_iso8859-1 2> /dev/null
modprobe dm-verity 2> /dev/null
ESP_OK=no
if [ -n "$ESP" ] && mount -t vfat "$ESP" "$ESP_DIR"; then
  ESP_OK=yes
fi
log "the rescue runs from memory (entry ${SELECTED:-?}); the EFI system partition ${ESP:-not found} on ${DISK:-no disk}; no slot and not Datos mounted"

# --- each slot ---------------------------------------------------------------------------------
# What a slot has goes into $R/<slot>.<what>: part entry left used version signed blocks bad.
put() { echo "$3" > "$R/$1.$2"; }
get() { cat "$R/$1.$2" 2> /dev/null; }
check_slot() { # a|b
  s=$1
  L=$(echo "$s" | tr ab AB)
  label=helix-$s
  for what in part entry left used version signed blocks bad; do put "$s" "$what" ""; done
  part=""
  for p in /sys/block/"$DISK"/"$DISK"*; do
    [ -e "$p" ] || continue
    dev=/dev/${p##*/}
    [ "$(blkid -s PARTLABEL -o value "$dev" 2> /dev/null)" = "$label" ] && part=$dev
  done
  put "$s" part "$part"
  uki=""
  for f in "$ESP_DIR/EFI/Linux/$label"*.efi; do
    [ -e "$f" ] && uki=$f
  done
  if [ -z "$uki" ]; then
    put "$s" blocks none
    log "slot $L (${part:-no partition}): no entry on the EFI system partition"
    return
  fi
  name=${uki##*/}
  put "$s" entry "$name"
  # helix-a+L-D.efi: L tries left, D done (systemd-boot's boot counting); helix-a+3.efi: none done.
  rest=${name#"$label"}
  rest=${rest%.efi}
  left=""
  used=""
  case "$rest" in
    +*)
      c=${rest#+}
      left=${c%%-*}
      case "$c" in *-*) used=${c#*-} ;; *) used=0 ;; esac
      ;;
  esac
  put "$s" left "$left"
  put "$s" used "$used"
  version=$(grep -ao 'IMAGE_VERSION=[0-9]*' "$uki" | head -n 1)
  version=${version#IMAGE_VERSION=}
  put "$s" version "$version"
  if sbverify --cert "$DB" "$uki" > /dev/null 2>&1; then put "$s" signed yes; else put "$s" signed no; fi
  verity=$(grep -ao 'helix\.verity=[0-9]*,[0-9a-f]*,[0-9a-f]*' "$uki" | head -n 1)
  verity=${verity#helix.verity=}
  if [ -z "$verity" ] || [ -z "$part" ]; then
    put "$s" blocks none
  else
    blocks=${verity%%,*}
    r=${verity#*,}
    hash=${r%%,*}
    salt=${r#*,}
    show "  Comprobando los bloques de la ranura $L ($((blocks / 256)) MiB)..."
    dmsetup remove helix-check > /dev/null 2>&1
    dmesg -c > /dev/null 2>&1
    if dmsetup create helix-check --readonly \
      --table "0 $((blocks * 8)) verity 1 $part $part 4096 4096 $blocks $blocks sha256 $hash $salt"; then
      udevadm settle 2> /dev/null
      if dd if=/dev/mapper/helix-check of=/dev/null bs=1M 2> /dev/null; then
        put "$s" blocks yes
      else
        put "$s" blocks no
        put "$s" bad "$(dmesg | grep -Eo '(data|metadata) block [0-9]+ is corrupted' | head -n 1)"
        dmesg | grep -a 'device-mapper: verity' | head -n 3 | while read -r line; do log "  (the kernel: $line)"; done
      fi
      dmsetup remove helix-check > /dev/null 2>&1
    else
      put "$s" blocks none
    fi
  fi
}

slot_lines() { # a|b: the slot's line on the serial console (English) and on the screen (Spanish)
  s=$1
  L=$(echo "$s" | tr ab AB)
  entry=$(get "$s" entry)
  if [ -z "$entry" ]; then
    SLOT_EN="slot $L ($(get "$s" part)): no entry on the EFI system partition (empty, or written half way)"
    SLOT_ES="Ranura $L: sin entrada en la partición EFI (vacía, o a medio escribir)."
    return
  fi
  left=$(get "$s" left)
  used=$(get "$s" used)
  if [ -n "$left" ]; then
    tries_en="$left of $((left + used)) tries left"
    tries_es="le quedan $left de $((left + used)) intentos"
  else
    tries_en="no boot counting"
    tries_es="sin recuento de intentos"
  fi
  if [ "$(get "$s" signed)" = yes ]; then
    signed_en="its UKI is signed with db"
    signed_es="su UKI la firmó tu clave"
  else
    signed_en="its UKI is NOT signed with db: the firmware refuses it"
    signed_es="su UKI NO la firmó tu clave: el firmware la rechaza"
  fi
  bad=$(get "$s" bad)
  n=${bad#* block }
  n=${n%% *}
  case "$(get "$s" blocks)" in
    yes) blocks_en="every block matches its root hash"; blocks_es="todos sus bloques cuadran con su firma" ;;
    no)
      case "$bad" in
        metadata*) blocks_en="hash tree block $n does not match its root hash"; blocks_es="el bloque $n de su árbol de hashes no cuadra con su firma" ;;
        data*) blocks_en="data block $n does not match its root hash"; blocks_es="el bloque $n no cuadra con su firma" ;;
        *) blocks_en="a block does not match its root hash"; blocks_es="un bloque no cuadra con su firma" ;;
      esac
      ;;
    *) blocks_en="its blocks could not be checked (no root hash in its UKI)"; blocks_es="sus bloques no se han podido comprobar (su UKI no lleva raíz de hashes)" ;;
  esac
  SLOT_EN="slot $L ($(get "$s" part)): version $(get "$s" version), entry $entry, $tries_en; $signed_en; $blocks_en"
  SLOT_ES="Ranura $L: versión $(get "$s" version); $tries_es; $signed_es; $blocks_es."
}

# --- update disks --------------------------------------------------------------------------------
# Each in $R/u<n>: mounted read-only; $R/u<n>.dev .version .ok (yes|no) .en .es (why not).
NEWEST=0
UPDATES=0
refuse() { echo "$1" > "$R/u$UPDATES.en"; echo "$2" > "$R/u$UPDATES.es"; echo no > "$R/u$UPDATES.ok"; }
find_updates() {
  i=1
  while [ $i -le "$UPDATES" ]; do
    umount "$R/u$i" 2> /dev/null
    rm -f "$R/u$i".*
    i=$((i + 1))
  done
  UPDATES=0
  for dev in $(blkid -t LABEL=helix-update -o device 2> /dev/null); do
    case "$dev" in /dev/"$DISK"*) continue ;; esac
    UPDATES=$((UPDATES + 1))
    u=$R/u$UPDATES
    mkdir -p "$u"
    echo "$dev" > "$u.dev"
    echo "" > "$u.version"
    echo yes > "$u.ok"
    if ! mount -r -t ext4 "$dev" "$u" 2> /dev/null; then
      refuse "it cannot be mounted" "no se puede montar"
      continue
    fi
    # The signature first: nothing on the disk is believed before it.
    if [ ! -s "$u/SHA256SUMS.sig" ]; then
      refuse "SHA256SUMS has no signature" "SHA256SUMS no está firmado"
      continue
    fi
    if ! openssl dgst -sha256 -verify "$UPDATE_KEY" -signature "$u/SHA256SUMS.sig" "$u/SHA256SUMS" > /dev/null 2>&1; then
      refuse "SHA256SUMS is not signed with this machine's update key" "SHA256SUMS no lo firmó tu clave de actualizaciones"
      continue
    fi
    v=$(head -c 16 "$u/version" 2> /dev/null | tr -dc '0-9')
    echo "$v" > "$u.version"
    if [ -z "$v" ]; then
      refuse "it has no version" "no dice qué versión es"
      continue
    fi
    if [ "$v" -lt "$NEWEST" ]; then
      refuse "version $v is older than $NEWEST, the newest on this disk" "la versión $v es más vieja que la $NEWEST, la más nueva de este disco"
      continue
    fi
    if ! sbverify --cert "$DB" "$u/helix.efi" > /dev/null 2>&1; then
      refuse "helix.efi is not signed with this machine's Secure Boot key (db)" "su UKI no la firmó tu clave de arranque"
      continue
    fi
  done
}

# The slot to write: one whose blocks do not match (or that has no entry); among them, or if both
# match, the one with the older version.
target_slot() {
  best=""
  best_version=0
  for want in no-match any; do
    for s in a b; do
      [ "$want" = no-match ] && [ "$(get "$s" blocks)" = yes ] && continue
      v=$(get "$s" version)
      v=${v:-0}
      if [ -z "$best" ] || [ "$v" -lt "$best_version" ]; then
        best=$s
        best_version=$v
      fi
    done
    [ -n "$best" ] && break
  done
  echo "$best"
}
log_updates() {
  i=1
  while [ $i -le "$UPDATES" ]; do
    if [ "$(cat "$R/u$i.ok")" = yes ]; then
      log "update $(cat "$R/u$i.dev"): version $(cat "$R/u$i.version"), signed with the update key, its UKI with db"
    else
      log "update $(cat "$R/u$i.dev"): refused: $(cat "$R/u$i.en")"
    fi
    i=$((i + 1))
  done
}

write_update() { # n slot
  u=$R/u$1
  s=$2
  L=$(echo "$s" | tr ab AB)
  label=helix-$s
  dev=$(cat "$u.dev")
  v=$(cat "$u.version")
  part=$(get "$s" part)
  log "writing version $v from $dev into slot $L ($part): every piece against its SHA-256 first"
  show ""
  show "  Comprobando cada pieza de la versión $v ($dev). Tarda unos minutos..."
  for piece in version helix.efi root.img; do
    want=""
    while read -r h f; do
      [ "$f" = "$piece" ] && want=$h
    done < "$u/SHA256SUMS"
    set -- $(sha256sum "$u/$piece" 2> /dev/null)
    have=${1:-}
    if [ -z "$want" ] || [ "$want" != "$have" ]; then
      log "refused: $piece does not match its SHA-256: nothing written"
      show "  No vale: $piece no cuadra con su SHA-256. No se ha escrito nada."
      sleep 10
      return 1
    fi
  done
  size=$(wc -c < "$u/root.img")
  room=$(( $(cat "/sys/class/block/${part##*/}/size") * 512 ))
  if [ "$size" -gt "$room" ]; then
    log "refused: the image of version $v does not fit in slot $L: nothing written"
    show "  No vale: la imagen no cabe en la ranura $L. No se ha escrito nada."
    sleep 10
    return 1
  fi
  log "version $v checked (signed, its UKI too, every piece); writing it into slot $L"
  show "  Escribiendo la versión $v en la ranura $L. No apagues el equipo..."
  # The slot's old entry goes first: no entry may point at a slot half written.
  rm -f "$ESP_DIR/EFI/Linux/$label"*.efi
  sync
  if ! dd if="$u/root.img" of="$part" bs=4M conv=fsync status=progress 2> "$TTY"; then
    log "failed while writing slot $L: it has no entry, so nothing boots it"
    show "  Falló al escribir la ranura $L. No tiene entrada: no arrancará a medias."
    sleep 10
    return 1
  fi
  entry=$ESP_DIR/EFI/Linux/$label+3.efi
  if ! cat "$u/helix.efi" > "$entry"; then
    rm -f "$entry"
    log "failed while writing the entry of slot $L: it has no entry, so nothing boots it"
    show "  Falló al escribir la entrada de la ranura $L. No tiene entrada: no arrancará a medias."
    sleep 10
    return 1
  fi
  mkdir -p "$ESP_DIR/EFI/helix"
  echo "{\"version\": $v, \"slot\": \"$L\", \"disk\": \"$dev\", \"time\": $(date +%s)}" > "$ESP_DIR/EFI/helix/rescue.json"
  sync
  log "version $v written into slot $L, its entry with 3 tries ($label+3.efi): restarting"
  show "  Hecho: la versión $v está en la ranura $L, con 3 intentos. Reiniciando..."
  sleep 3
  i=1
  while [ $i -le "$UPDATES" ]; do umount "$R/u$i" 2> /dev/null; i=$((i + 1)); done
  restart
}

# --- what the person sees --------------------------------------------------------------------------
CHOSEN=automatic
draw() {
  printf '\033[2J\033[H' > "$TTY" 2> /dev/null
  show ""
  show "  Hélix · rescate"
  show ""
  if [ "$CHOSEN" = automatic ]; then
    show "  Ninguna ranura del sistema tiene intentos: no han arrancado bien, y el equipo ha arrancado el rescate."
  else
    show "  Has arrancado el rescate desde el menú de arranque."
  fi
  show "  El rescate funciona desde la memoria: no ha montado tus cosas (Datos) ni las ranuras."
  show ""
  for s in a b; do
    slot_lines "$s"
    show "  $SLOT_ES"
  done
  show ""
  OFFER=""
  if [ "$UPDATES" -eq 0 ]; then
    show "  No hay ningún disco de actualización de Hélix conectado."
  fi
  i=1
  while [ $i -le "$UPDATES" ]; do
    if [ "$(cat "$R/u$i.ok")" = yes ]; then
      show "  $(cat "$R/u$i.dev"): la versión $(cat "$R/u$i.version"), firmada con tus claves."
      [ -n "$OFFER" ] || OFFER=$i
    else
      show "  $(cat "$R/u$i.dev"): no vale: $(cat "$R/u$i.es")."
    fi
    i=$((i + 1))
  done
  show ""
  TARGET=""
  OPTIONS_EN=""
  if [ -n "$OFFER" ] && [ "$ESP_OK" = yes ]; then
    TARGET=$(target_slot)
    T=$(echo "$TARGET" | tr ab AB)
    show "  e + Intro   escribir la versión $(cat "$R/u$OFFER.version") ($(cat "$R/u$OFFER.dev")) en la ranura $T, y reiniciar"
    OPTIONS_EN="e: write version $(cat "$R/u$OFFER.version") from $(cat "$R/u$OFFER.dev") into slot $T, "
  fi
  show "  b + Intro   buscar otra vez discos de actualización"
  show "  r + Intro   reiniciar"
  show "  a + Intro   apagar"
  OPTIONS_EN="${OPTIONS_EN}b: look for update disks again, r: restart, a: power off"
  show ""
  show "  Escribe la letra y pulsa Intro."
}

# --- run ---------------------------------------------------------------------------------------------
if [ "$ESP_OK" = yes ]; then
  for s in a b; do
    check_slot "$s"
    v=$(get "$s" version)
    [ -n "$v" ] && [ "$v" -gt "$NEWEST" ] && NEWEST=$v
    left=$(get "$s" left)
    [ -n "$(get "$s" entry)" ] && [ "${left:-1}" != 0 ] && CHOSEN=by-hand
  done
else
  log "the EFI system partition could not be mounted: the slots cannot be looked at"
fi
if [ "$CHOSEN" = automatic ]; then
  log "no slot has tries left: the rescue booted by itself"
else
  log "a slot still has tries left: the rescue was chosen by hand"
fi
for s in a b; do
  slot_lines "$s"
  log "$SLOT_EN"
done
find_updates
log_updates
# What is mounted, from the kernel: the EFI system partition and the update disks, never a slot or Datos.
mounted_devices() {
  list=""
  while read -r dev mnt rest; do
    case "$dev" in /dev/*) list="$list $dev on $mnt," ;; esac
  done < /proc/mounts
  echo "${list%,}"
}
while :; do
  draw
  log "mounted:$(mounted_devices)"
  log "waiting for the person ($OPTIONS_EN)"
  answer=""
  while ! read -r answer < "$TTY"; do sleep 5; done
  log "the person typed '$answer'"
  case "$answer" in
    e | E)
      if [ -n "$OFFER" ] && [ -n "$TARGET" ]; then
        write_update "$OFFER" "$TARGET"
      fi
      ;;
    b | B) find_updates; log_updates ;;
    r | R) log "restarting, as the person asked"; restart ;;
    a | A) log "powering off, as the person asked"; power_off ;;
  esac
done
