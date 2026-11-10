# Probe 2 for hito K (not a test): what the machine does, with Secure Boot on, with what is
# not signed by its own db. Reuses the keys and the disk copy of probe-k.sh.
set -euo pipefail
apt-get update -qq > /dev/null
apt-get install -y -qq --no-install-recommends sbsigntool systemd-ukify python3-pefile binutils > /dev/null 2>&1
cd /work/probe-k
OFF=$(( $(sgdisk -i 1 disk.img | sed -n 's/^First sector: \([0-9]*\).*/\1/p') * 512 ))
ESP="disk.img@@$OFF"
CMDLINE=$(sed -n 's/^options //p' entry.conf)
openssl req -quiet -new -x509 -newkey rsa:2048 -nodes -sha256 -days 3650 -subj "/CN=Someone else/" \
  -keyout other.key -out other.crt 2> /dev/null
uki() { # version out [key]
  printf 'ID=helix\nIMAGE_ID=helix\nIMAGE_VERSION=%s\nPRETTY_NAME="Hélix %s"\n' "$1" "$1" > osrel-$1
  ukify build --linux=vmlinuz --initrd=initrd.img --cmdline="$CMDLINE" --os-release=@osrel-$1 \
    --secureboot-private-key=${3:-db}.key --secureboot-certificate=${3:-db}.crt --output="$2" > /dev/null 2>&1
}
flip() { printf '\x5a' | dd of="$1" bs=1 seek=20000000 conv=notrunc status=none; }
clear_esp() {
  for f in $(mdir -/ -b -i "$ESP" ::/EFI/Linux 2> /dev/null | grep -v '/$'); do mdel -i "$ESP" "$f"; done
  for f in $(mdir -/ -b -i "$ESP" ::/loader/entries 2> /dev/null | grep -v '/$'); do mdel -i "$ESP" "$f"; done
}
boot() { # name seconds
  local log=s-$1.log; : > "$log"
  echo "[probe2] $(date +%T) $1"
  timeout $(( $2 + 30 )) qemu-system-x86_64 -machine q35,smm=on,accel=tcg -cpu max -smp 2 -m 2048 \
    -global driver=cfi.pflash01,property=secure,value=on \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd \
    -drive if=pflash,format=raw,unit=1,file=vars.fd \
    -drive file=disk.img,format=raw,if=virtio -nic none -display none -serial file:"$log" \
    -monitor unix:/tmp/m-$1,server,nowait &
  local q=$! t=0
  while [ $t -lt $2 ] && kill -0 $q 2> /dev/null; do
    grep -aq "HELIX-SELFTEST: \(PASS\|FAIL\)" "$log" && break
    sleep 2; t=$((t + 2))
  done
  python3 -c "import socket; s=socket.socket(socket.AF_UNIX); s.connect('/tmp/m-$1'); s.send(b'quit\n')" 2> /dev/null || true
  wait $q 2> /dev/null || true
  echo "  kernels: $(grep -ac 'Linux version' "$log"); selftest: $(grep -ao 'HELIX-SELFTEST: \(PASS\|FAIL\)' "$log" | head -1)"
  # What the firmware and the boot loader wrote, without escapes.
  sed 's/\x1b\[[0-9;?]*[a-zA-Z]//g; s/\r/\n/g' "$log" | grep -a -v '^\s*$' | grep -av '^\[ *[0-9]' | \
    grep -a -i -v 'systemd\[\|^ *\(OK\|Starting\|Started\|Mounting\|Mounted\|Reached\|Finished\|Listening\|Created\)' | head -12 | cut -c1-160 | sed 's/^/  | /'
  echo "  ESP after: $(mdir -/ -b -i "$ESP" ::/EFI/Linux 2> /dev/null | grep -v '/$' | tr '\n' ' ') $(mdir -/ -b -i "$ESP" ::/loader/entries 2> /dev/null | grep -v '/$' | tr '\n' ' ')"
}

uki 1 a-good.efi
cp a-good.efi a-flipped.efi && flip a-flipped.efi
uki 1 a-other.efi other
uki 2 b-good.efi
cp b-good.efi b-flipped.efi && flip b-flipped.efi
echo "sbverify, a byte changed: $(sbverify --cert db.crt a-flipped.efi 2>&1 | tail -1 || true)"
echo "sbverify, another key: $(sbverify --cert db.crt a-other.efi 2>&1 | tail -1 || true)"

clear_esp; mcopy -i "$ESP" a-flipped.efi ::/EFI/Linux/helix-a.efi
boot a-byte-changed 150
clear_esp; mcopy -i "$ESP" a-other.efi ::/EFI/Linux/helix-a.efi
boot a-other-key 150
clear_esp; mcopy -i "$ESP" entry.conf ::/loader/entries/helix-a.conf
boot type1-ubuntu-vmlinuz 150
clear_esp; mcopy -i "$ESP" a-good.efi ::/EFI/Linux/helix-a.efi; mcopy -i "$ESP" b-flipped.efi ::/EFI/Linux/helix-b+3.efi
boot good-a-bad-b-3-tries 400
clear_esp; mcopy -i "$ESP" a-good.efi ::/EFI/Linux/helix-a.efi; mcopy -i "$ESP" b-good.efi ::/EFI/Linux/helix-b+3.efi
boot good-a-good-b-3-tries 150
