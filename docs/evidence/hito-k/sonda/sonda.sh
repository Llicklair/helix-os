# Probe for hito K (not a test): does Hélix Live boot and watch with Secure Boot on, with
# keys of its own (PK, KEK, db) and a signed UKI? Runs in a throwaway builder container.
set -euo pipefail
apt-get update -qq > /dev/null
apt-get install -y -qq --no-install-recommends sbsigntool systemd-ukify python3-pefile python3-virt-firmware binutils > /dev/null 2>&1
P=/work/probe-k
rm -rf "$P" && mkdir -p "$P" && cd "$P"
for k in PK KEK db; do
  openssl req -quiet -new -x509 -newkey rsa:2048 -nodes -sha256 -days 3650 \
    -subj "/CN=Helix probe $k/" -keyout $k.key -out $k.crt 2> /dev/null
done
OWNER=$(cat /proc/sys/kernel/random/uuid)
virt-fw-vars --input /usr/share/OVMF/OVMF_VARS_4M.fd --output vars.fd \
  --set-pk "$OWNER" PK.crt --add-kek "$OWNER" KEK.crt --add-db "$OWNER" db.crt --secure-boot 2>&1 | tail -3
cp --sparse=always /work/after-firstboot.img disk.img
OFF=$(( $(sgdisk -i 1 disk.img | sed -n 's/^First sector: \([0-9]*\).*/\1/p') * 512 ))
ESP="disk.img@@$OFF"
mcopy -n -i "$ESP" ::/loader/entries/helix-a.conf entry.conf
mcopy -n -i "$ESP" ::/A/vmlinuz vmlinuz
mcopy -n -i "$ESP" ::/A/initrd.img initrd.img
CMDLINE=$(sed -n 's/^options //p' entry.conf)
echo "cmdline: $CMDLINE"
ukify build --linux=vmlinuz --initrd=initrd.img --cmdline="$CMDLINE" --os-release=@/work/root/etc/os-release \
  --secureboot-private-key=db.key --secureboot-certificate=db.crt --output=helix-a.efi 2>&1 | tail -2
sbsign --key db.key --cert db.crt --output BOOTX64.EFI /usr/lib/systemd/boot/efi/systemd-bootx64.efi 2>&1 | tail -1
sbverify --cert db.crt helix-a.efi && sbverify --cert db.crt BOOTX64.EFI
ls -la helix-a.efi BOOTX64.EFI
mmd -D s -i "$ESP" ::/EFI/Linux 2> /dev/null || true
mcopy -o -i "$ESP" helix-a.efi ::/EFI/Linux/helix-a.efi
mcopy -o -i "$ESP" BOOTX64.EFI ::/EFI/BOOT/BOOTX64.EFI
mdel -i "$ESP" ::/loader/entries/helix-a.conf
mdir -/ -b -i "$ESP" ::/ | grep -v random-seed
echo "[probe] $(date +%T) booting with Secure Boot on"
: > serial.log
timeout 25m qemu-system-x86_64 -machine q35,smm=on,accel=tcg -cpu max -smp 2 -m 2048 \
  -global driver=cfi.pflash01,property=secure,value=on \
  -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd \
  -drive if=pflash,format=raw,unit=1,file=vars.fd \
  -drive file=disk.img,format=raw,if=virtio -nic none -display none -serial file:serial.log \
  -monitor unix:/tmp/probe-monitor,server,nowait &
QEMU=$!
for _ in $(seq 1500); do
  grep -aq "HELIX-SELFTEST: \(PASS\|FAIL\)\|Kernel panic\|Security Violation\|Access Denied" serial.log && break
  kill -0 $QEMU 2> /dev/null || break
  sleep 1
done
sleep 5
echo quit | python3 -c "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect('/tmp/probe-monitor'); s.send(b'quit\n')" 2> /dev/null || true
wait $QEMU 2> /dev/null || true
echo "[probe] $(date +%T) done"
tr -d '\r' < serial.log | grep -a -i "secure boot\|secureboot\|lockdown\|locked down\|Linux version\|HELIX-SELFTEST\|HELIX-UPDATE:\|Security Violation\|Access Denied\|bpf\|helix-sensor\|panic" | grep -v "^\[ *[0-9.]*\] HELIX" | cut -c1-220 | head -40
