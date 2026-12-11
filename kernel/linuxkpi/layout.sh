#!/usr/bin/env bash
# linuxkpi's src/layout.rs (docs/nucleo.md, hito N16): the structures a driver of Linux and
# linuxkpi share, as Ubuntu's kernel 6.8.0-155-generic lays them out, from its own BTF (pahole).
# In a container of Ubuntu 24.04, from the two packages with their SHA-256 fixed here:
#   bash kernel/linuxkpi/layout.sh
set -euo pipefail
cd "$(dirname "$0")"
HERE=$(pwd -W 2> /dev/null || pwd)
MSYS_NO_PATHCONV=1 docker run --rm --platform linux/amd64 -v "$HERE:/l" ubuntu:24.04 bash -c '
set -euo pipefail
apt-get update -qq > /dev/null
apt-get install -y -qq dwarves zstd python3 > /dev/null
cd /tmp
apt-get download -qq linux-image-unsigned-6.8.0-155-generic linux-modules-6.8.0-155-generic > /dev/null
echo "37142e8a90eeaca30d0b1c8ffe53ea6996be0d676772e9b618da7a4adb18262f  linux-image-unsigned-6.8.0-155-generic_6.8.0-155.155_amd64.deb" > sums
echo "724188657b98fa17f6d7119d19bacdc51128865e01434a7578255f8a92d0fee8  linux-modules-6.8.0-155-generic_6.8.0-155.155_amd64.deb" >> sums
sha256sum -c sums
dpkg-deb -x linux-image-unsigned-*.deb img
dpkg-deb -x linux-modules-*.deb mod
zstd -qdf mod/lib/modules/6.8.0-155-generic/kernel/drivers/net/ethernet/realtek/8139too.ko.zst -o 8139too.ko
# The kernel, out of its vmlinuz: the zstd stream in it that gives an ELF.
python3 - img/boot/vmlinuz-6.8.0-155-generic <<PY
import subprocess, sys
d = open(sys.argv[1], "rb").read()
at = 0
while (i := d.find(b"\x28\xb5\x2f\xfd", at)) >= 0:
    r = subprocess.run(["zstd", "-dc"], input=d[i:], capture_output=True)
    if r.stdout[:4] == b"\x7fELF":
        open("vmlinux", "wb").write(r.stdout)
        sys.exit(0)
    at = i + 1
sys.exit("no kernel in the vmlinuz")
PY
mkdir -p p
for s in net_device netdev_queue sk_buff pci_dev device napi_struct pci_driver pci_device_id \
         net_device_ops ethtool_ops rtnl_link_stats64 net_device_stats work_struct delayed_work \
         timer_list skb_shared_info dql resource netdev_hw_addr_list; do
  pahole -F btf -C $s vmlinux > p/pahole-$s.txt
done
# Of the mii module, not the kernel: from the driver'"'"'s own BTF.
pahole -F btf --btf_base vmlinux -C mii_if_info 8139too.ko > p/pahole-mii_if_info.txt
python3 /l/layout.py p > /l/src/layout.rs
'
echo "[linuxkpi] src/layout.rs: $(grep -c '^pub mod' src/layout.rs) structures, $(grep -c 'pub const' src/layout.rs) constants"
