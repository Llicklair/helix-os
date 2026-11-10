# The test machine's UEFI firmware (docs/sistema.md, hito K), for the scripts that boot Hélix Live
# in QEMU: OVMF with Secure Boot on (it needs SMM) and only the person's keys in PK, KEK and db
# (os/keys.sh), as two flash chips, the code read-only and a fresh copy of the variables for
# each machine. OVMF_CODE cannot be loaded with -bios.
#   . firmware.sh; firmware <vars copy>    sets MACHINE and FIRMWARE (an array)
KEYS=${KEYS:-/work/keys}
ACCEL=tcg
[ -e /dev/kvm ] && ACCEL=kvm

firmware() {
  cp "$KEYS/ovmf-vars.fd" "$1"
  MACHINE="q35,smm=on,accel=$ACCEL"
  FIRMWARE=(-global driver=cfi.pflash01,property=secure,value=on
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd
    -drive if=pflash,format=raw,unit=1,file="$1")
}
