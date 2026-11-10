#!/usr/bin/env bash
# Hito K (docs/sistema.md): with Secure Boot and only the person's keys, what their db did not
# sign does not boot (K2). On a copy of the disk firstboot-test.sh left, slot A's UKI is swapped,
# in turn, for: itself with one byte changed, a UKI signed only with someone else's key, and Ubuntu's
# own kernel and initrd with a text entry (signed by Canonical, not by the person). Each machine
# runs until a kernel line, systemd-boot's refusal, or 3 minutes. Then update-judge.py judges
# K1-K6 from everything the other tests left.
#   secure-test.sh <out dir>
set -uo pipefail
OUT=$1
HERE=$(dirname "$0")
. "$HERE/firmware.sh"
DISK=/work/k2.img
cp --sparse=always /work/after-firstboot.img "$DISK"
OFF=$(( $(sgdisk -i 1 "$DISK" | sed -n 's/^First sector: \([0-9]*\).*/\1/p') * 512 ))
ESP="$DISK@@$OFF"
W=/tmp/k2
rm -rf "$W" && mkdir -p "$W"
# Hito M: A's entry has a counter in its name (helix-a+3.efi): every boot counts.
a_entries() { mdir -/ -b -i "$ESP" ::/EFI/Linux 2> /dev/null | grep '/helix-a[^/]*\.efi$'; }
A_ENTRY=$(a_entries | head -n 1)
[ -n "$A_ENTRY" ] || { echo "[secure] slot A has no entry on the disk the first boots left"; exit 1; }
mcopy -n -i "$ESP" "$A_ENTRY" "$W/good.efi"

cp "$W/good.efi" "$W/byte-changed.efi"
printf '\x5a' | dd of="$W/byte-changed.efi" bs=1 seek=20000000 conv=notrunc status=none
# Signed with someone else's key only: build.sh's (signing a signed image again adds a signature,
# and one of the person's is enough for the firmware).
cp /work/helix-3-other-db.efi "$W/other-key.efi"
if sbverify --cert "$KEYS/db.crt" "$W/other-key.efi" > /dev/null 2>&1; then
  echo "[secure] the other key's UKI verifies against the person's db: not a test of K2"
  exit 1
fi
KERNEL=$(ls /work/root/boot/vmlinuz-* | sort -V | tail -1)
INITRD=$(ls /work/root/boot/initrd.img-* | sort -V | tail -1)
A_UUID=$(sgdisk -i 2 "$DISK" | sed -n 's/^Partition unique GUID: \(\S*\).*/\1/p' | tr A-Z a-z)
printf 'title Ubuntu kernel\nlinux /ubuntu/vmlinuz\ninitrd /ubuntu/initrd.img\noptions root=PARTUUID=%s rw console=ttyS0,115200\n' \
  "$A_UUID" > "$W/helix-a.conf"

# What is refused goes in as helix-a.efi, without a counter, as in hito K: systemd-boot hands the
# firmware's refusal back to it (reboot-on-error auto restarts only an entry with tries left), and
# the firmware stops. M2 is the case with tries. The rescue entry goes too, as in hito K the ESP had
# only what is refused: systemd-boot sorts a text entry (no sort key) after the rescue's UKI, so with
# it there the Ubuntu kernel would not even be tried (the first pass of hito M).
clear_esp() {
  for f in $(a_entries); do mdel -i "$ESP" "$f" 2> /dev/null || true; done
  mdel -i "$ESP" ::/EFI/Linux/helix-rescue.efi 2> /dev/null || true
  mdel -i "$ESP" ::/loader/entries/helix-a.conf 2> /dev/null || true
}
boot() { # case
  local dir=$OUT/secure/k2-$1
  mkdir -p "$dir"
  local serial=$dir/serial.log monitor=/tmp/qemu-monitor-k2
  : > "$serial"
  firmware "/tmp/ovmf-vars-k2.fd"
  echo "[secure] $(date +%T) K2 $1: QEMU, Secure Boot, KVM: $([ "$ACCEL" = kvm ] && echo yes || echo no, software)"
  qemu-system-x86_64 -machine "$MACHINE" -cpu max -smp 2 -m 2048 "${FIRMWARE[@]}" \
    -drive file="$DISK",format=raw,if=virtio -nic none -display none \
    -serial file:"$serial" -monitor unix:"$monitor",server,nowait 2> "$dir/qemu.err" &
  local qemu=$!
  for _ in $(seq 90); do
    grep -aq "Linux version\|No bootable option" "$serial" && break
    kill -0 $qemu 2> /dev/null || break
    sleep 2
  done
  sleep 3
  python3 -c 'import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall(b"quit\n"); time.sleep(1)' \
    "$monitor" 2> /dev/null
  wait $qemu 2> /dev/null
  echo "[secure]   kernel lines: $(grep -ac 'Linux version' "$serial"); $(sed 's/\r/\n/g' "$serial" | grep -a 'Error loading' | head -1)"
}

clear_esp; mcopy -i "$ESP" "$W/byte-changed.efi" ::/EFI/Linux/helix-a.efi
boot byte-changed
clear_esp; mcopy -i "$ESP" "$W/other-key.efi" ::/EFI/Linux/helix-a.efi
boot other-key
clear_esp; mmd -D s -i "$ESP" ::/ubuntu ::/loader/entries 2> /dev/null || true
mcopy -o -i "$ESP" "$KERNEL" ::/ubuntu/vmlinuz
mcopy -o -i "$ESP" "$INITRD" ::/ubuntu/initrd.img
mcopy -o -i "$ESP" "$W/helix-a.conf" ::/loader/entries/helix-a.conf
boot ubuntu-kernel
rm -rf "$W" "$DISK"

python3 "$HERE/update-judge.py" secure "$OUT"
