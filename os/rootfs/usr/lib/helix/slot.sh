# Hito L (docs/sistema.md): the running slot's partition, for helix-update, helix-install and
# helix-disk. The root is the slot's dm-verity device (/dev/mapper/helix-root); the partition is
# the one under it. Sourced, not run.
slot_partition() {
  _src=$(findmnt -no SOURCE / 2> /dev/null) || return 1
  case "$_src" in
    /dev/mapper/* | /dev/dm-*) lsblk -dnpo PKNAME "$_src" 2> /dev/null | head -n 1 ;;
    *) echo "$_src" ;;
  esac
}
