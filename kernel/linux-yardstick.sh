#!/usr/bin/env bash
# The Linux of the yardstick, on a machine whose helix-os-work volume has none (this Mac: os/os.sh,
# which installs it with the base system of Hélix Live, never ran here). Without it every boot that
# compares with Linux (linux-bench/boot.sh for N2 to N10, n12.sh, n13.sh, n15.sh, the D pieces...)
# finds no kernel and compares nothing. This puts Ubuntu's 6.8.0-155 kernel and its modules, out of
# the same two packages as N16 (kernel/run.sh fetches them into kernel/out/n16 with their SHA-256,
# with ONLY=N16 or NIC=rtl8139), in the volume's /root, where those scripts look for them. Nothing
# else goes there: os/build.sh, finding no apt-get in /work/root, still makes its base from scratch.
#   bash kernel/linux-yardstick.sh
set -euo pipefail
export DOCKER_DEFAULT_PLATFORM=${DOCKER_DEFAULT_PLATFORM:-linux/amd64}
HERE=$(cd "$(dirname "$0")" && pwd)
deb() { sed -n "s/^$1=//p" "$HERE/run.sh"; }
IMAGE_DEB=$(deb N16_IMAGE_DEB)
MODULES_DEB=$(deb N16_DEB)
for d in "$IMAGE_DEB:$(deb N16_IMAGE_DEB_SHA256)" "$MODULES_DEB:$(deb N16_DEB_SHA256)"; do
  file=$HERE/out/n16/${d%%:*}
  if [ ! -f "$file" ]; then
    echo "[yardstick] no $file: ONLY=N16 RUNS=0 bash kernel/run.sh fetches it" >&2
    exit 1
  fi
  echo "${d#*:}  $file" | shasum -a 256 -c --quiet - || exit 1
done
docker run --rm -v helix-os-work:/work -v "$HERE/out/n16:/debs:ro" helix-os-builder bash -c '
set -euo pipefail
have=$(ls /work/root/boot/vmlinuz-* 2> /dev/null || true)
if [ -n "$have" ]; then
  echo "[yardstick] the volume has its Linux already: $have"
  exit 0
fi
mkdir -p /work/root
dpkg-deb --fsys-tarfile "/debs/$1" | tar -x -C /work/root ./boot
dpkg-deb --fsys-tarfile "/debs/$2" | tar -x -C /work/root ./lib/modules
for m in virtio/virtio_input net/virtio_net block/virtio_blk; do
  f=$(ls /work/root/lib/modules/*/kernel/drivers/$m.ko.zst 2> /dev/null || true)
  echo "[yardstick] $m: ${f:-built in}"
done
echo "[yardstick] $(ls /work/root/boot/vmlinuz-*), $(find /work/root/lib/modules -name "*.ko.zst" | wc -l) modules"
' yardstick "$IMAGE_DEB" "$MODULES_DEB"
