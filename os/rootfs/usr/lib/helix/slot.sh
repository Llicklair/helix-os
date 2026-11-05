# Hito L (docs/sistema.md): the running slot's partition, for helix-update, helix-install and
# helix-disk. The root is the slot's dm-verity device (/dev/mapper/helix-root); the partition is
# the one under it, from sysfs (the device's slaves). Not lsblk: with -d it does not read the
# device-mapper's slaves, and gives no parent. Sourced, not run.
slot_partition() {
  _src=$(findmnt -no SOURCE / 2> /dev/null) || return 1
  case "$_src" in
    /dev/mapper/* | /dev/dm-*) ;;
    *) echo "$_src"; return 0 ;;
  esac
  for _d in /sys/block/dm-*; do
    if [ "$(cat "$_d/dm/name" 2> /dev/null)" = "${_src##*/}" ] || [ "/dev/${_d##*/}" = "$_src" ]; then
      for _s in "$_d"/slaves/*; do
        [ -e "$_s" ] && { echo "/dev/${_s##*/}"; return 0; }
      done
    fi
  done
  return 1
}

# The disk a partition is on, by name (vda for /dev/vda2): in sysfs, a partition's directory is
# inside its disk's.
disk_of() {
  _p=$(readlink -f "/sys/class/block/${1##*/}") || return 1
  [ -e "$_p/partition" ] || return 1
  _p=${_p%/*}
  echo "${_p##*/}"
}
