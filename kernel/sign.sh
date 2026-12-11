#!/usr/bin/env bash
# docs/nucleo.md, N20: what kernel/run.sh built, signed with the person's db key, from a folder made
# by os/keys.sh, outside the repository:
#   - the loader, for the firmware (sbsign): a firmware with only the person's keys in db starts
#     nothing else;
#   - the kernel, for the loader (helix-install --sign-kernel: the signature after the ELF, checked
#     against db.crt): the loader starts a slot's kernel only if a key of db signed it.
# In the builder container, where sbsign and openssl are, with the keys' folder read-only: nothing
# private is written to out/. kernel/run.sh calls it when given HELIX_KEYS.
#   bash kernel/sign.sh KEYS
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
KEYS=$(cd "${1:?usage: sign.sh KEYS, a folder made by os/keys.sh}" && pwd)
for f in db.key db.crt update.pem; do
  [ -s "$KEYS/$f" ] || { echo "[sign] $KEYS has no $f (os/keys.sh makes it)"; exit 1; }
done
case "$KEYS/" in
  "$(cd "$HERE/.." && pwd)"/*) echo "[sign] $KEYS is inside the repository: the private keys live outside it"; exit 1 ;;
esac
export DOCKER_DEFAULT_PLATFORM=${DOCKER_DEFAULT_PLATFORM:-linux/amd64}
MSYS_NO_PATHCONV=1 docker run --rm -v "$HERE/out:/out" -v "$KEYS:/keys:ro" helix-os-builder bash -c '
  set -euo pipefail
  sbsign --key /keys/db.key --cert /keys/db.crt --output /tmp/BOOTX64.EFI /out/esp/EFI/BOOT/BOOTX64.EFI 2> /dev/null
  sbverify --cert /keys/db.crt /tmp/BOOTX64.EFI > /dev/null
  /out/helix-install --sign-kernel /out/kernel.elf --key /keys/db.key --cert /keys/db.crt --out /tmp/kernel.signed
  cp /tmp/BOOTX64.EFI /out/esp/EFI/BOOT/BOOTX64.EFI
  cp /tmp/kernel.signed /out/kernel.elf
  # What the installer copies (/dev/helix/loader, /dev/helix/kernel), signed too.
  cp /out/esp/EFI/BOOT/BOOTX64.EFI /out/esp/HELIX/PROGRAMS/BOOTX64.EFI
  cp /out/kernel.elf /out/esp/HELIX/PROGRAMS/KERNEL
'
echo "[sign] the loader and the kernel, signed with db: $(openssl x509 -in "$KEYS/db.crt" -noout -subject)"
