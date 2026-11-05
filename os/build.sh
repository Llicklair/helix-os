#!/usr/bin/env bash
# Builds Hélix Live (docs/sistema.md, hitos A-D, J-L) inside the builder container (os/os.sh):
# an Ubuntu 24.04 minimal system with helix, helix-sensor and helix-enforcer, as a GPT disk
# image with an EFI system partition (systemd-boot), two ext4 system slots and Datos (hito J),
# and the test updates of hito J. Hito K: systemd-boot and each slot's UKI signed with the
# person's db, the updates' SHA256SUMS with their update key (os/keys.sh, kept in /work/keys).
# Hito L: each slot's image is its file system, read-only, and its dm-verity hash tree right
# after it; the tree's root hash goes into that version's UKI (helix.verity=).
# No loop devices: the ESP is written with mtools, the file systems with mke2fs -d, what
# changes in an image with debugfs, and the hash trees with veritysetup on the image files.
#
#   /src  the repository (read-only)    /work  scratch    /out  results
set -euo pipefail

ROOT=/work/root
DISK=/work/helix-live.img
KEYS=/work/keys
ESP_MB=256
ROOT_MB=2560
VERITY_MB=32   # the hash tree, after the file system, in the same slot (about 1/128 of it)
FS_MB=$((ROOT_MB - VERITY_MB))
DATA_MB=1024
SUITE=noble
MIRROR=${MIRROR:-http://archive.ubuntu.com/ubuntu}
log() { echo "[os $(date +%T)] $*"; }
bash /src/os/keys.sh "$KEYS"

# --- 1. The base system ------------------------------------------------------------------
if [ ! -x "$ROOT/usr/bin/apt-get" ]; then
  log "debootstrap $SUITE (minbase)"
  rm -rf "$ROOT"
  debootstrap --variant=minbase --components=main,universe "$SUITE" "$ROOT" "$MIRROR"
fi
for d in proc sys dev dev/pts; do mountpoint -q "$ROOT/$d" || mount --bind "/$d" "$ROOT/$d"; done
trap 'for d in dev/pts dev sys proc; do umount -l "$ROOT/$d" 2> /dev/null || true; done' EXIT
log "packages: kernel, systemd, libbpf, python3, the desktop (cage, WebKitGTK)"
cat > "$ROOT/etc/apt/sources.list" << EOF
deb $MIRROR $SUITE main universe
deb $MIRROR $SUITE-updates main universe
EOF
chroot "$ROOT" apt-get update -q
chroot "$ROOT" env DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends \
  linux-image-virtual initramfs-tools systemd-sysv udev kmod libbpf1 libelf1t64 zlib1g python3 procps less \
  gdisk dosfstools e2fsprogs systemd-boot-efi systemd-boot util-linux iproute2 openssl sbsigntool dmsetup \
  cage seatd python3-gi gir1.2-webkit2-4.1 fonts-dejavu-core tzdata
chroot "$ROOT" apt-get clean

# --- 2. Hélix ----------------------------------------------------------------------------
log "installing Hélix"
install -D -m 755 /src/target/x86_64-unknown-linux-musl/release/helix "$ROOT/usr/bin/helix"
install -D -m 755 /src/target/sensor/helix-sensor "$ROOT/usr/lib/helix/helix-sensor"
install -D -m 755 /src/target/enforcer/helix-enforcer "$ROOT/usr/lib/helix/helix-enforcer"
install -D -m 644 /src/lab/policy.hx "$ROOT/etc/helix/policy.hx"
install -D -m 644 /src/lab/service/app.py "$ROOT/usr/lib/helix/service/app.py"
install -D -m 644 /src/docs/sistema.md "$ROOT/usr/share/doc/helix/sistema.md"
# No learned profile: the first boot learns this machine's own (docs/sistema.md, hito C).
rm -f "$ROOT/var/lib/helix/state.json" "$ROOT/var/lib/helix/audit.jsonl"
# Test image only: traffic that stands in for the service's users.
install -D -m 644 /src/lab/traffic.py "$ROOT/usr/lib/helix/demo/traffic.py"
# The desktop (hito D): the shell of ui/, served on 127.0.0.1 to its kiosk session.
install -d "$ROOT/usr/lib/helix/ui"
install -m 644 /src/ui/*.html /src/ui/*.css /src/ui/*.js /src/ui/composition.json /src/ui/setup-lists.json \
  /src/ui/serve.py "$ROOT/usr/lib/helix/ui/"
# The first console is the desktop's now; helix top moved to the second one.
rm -rf "$ROOT/etc/systemd/system/getty@tty1.service.d"
cp -r /src/os/rootfs/. "$ROOT/"
# A Windows checkout marks everything executable: only the programs should be.
find "$ROOT/etc/systemd/system" -type f -exec chmod 644 {} +
chmod 644 "$ROOT/root/.profile" "$ROOT/etc/helix/helix.conf" "$ROOT/etc/helix/desktop.conf"
chmod 755 "$ROOT/usr/lib/helix/start.sh" "$ROOT/usr/lib/helix/selftest.sh" "$ROOT/usr/lib/helix/quietcheck.sh" \
  "$ROOT/usr/lib/helix/desktopcheck.sh" "$ROOT/usr/lib/helix/desktop/kiosk.py" "$ROOT/usr/sbin/helix-install" \
  "$ROOT/usr/lib/helix/power.sh" "$ROOT/usr/lib/helix/usercheck.py" "$ROOT/usr/lib/helix/powercheck.py" \
  "$ROOT/usr/lib/helix/setup.py" "$ROOT/usr/lib/helix/setupcheck.py" \
  "$ROOT/usr/sbin/helix-update" "$ROOT/usr/lib/helix/health.sh" "$ROOT/usr/lib/helix/settings.sh" \
  "$ROOT/usr/lib/helix/update-report.py" "$ROOT/usr/lib/helix/updatecheck.py" \
  "$ROOT/etc/initramfs-tools/scripts/local-top/helix-root" "$ROOT/etc/initramfs-tools/hooks/helix-root" \
  "$ROOT/etc/initramfs-tools/scripts/local-bottom/helix-state" "$ROOT/usr/lib/systemd/system-generators/helix-disk" \
  "$ROOT/usr/lib/helix/boot-good.sh" "$ROOT/usr/lib/helix/rescue.sh"
chmod 644 "$ROOT/usr/lib/helix/slot.sh"
# Hito K: what is public of the person's keys, for helix-update to check an update with.
install -m 644 "$KEYS/db.crt" "$ROOT/etc/helix/secureboot-db.crt"
install -m 644 "$KEYS/update.pem" "$ROOT/etc/helix/update-key.pem"
# The initrd again, with scripts/local-top/helix-root: it finds the root, which the UKI does not name.
chroot "$ROOT" update-initramfs -u -k all > /dev/null
# The desktop session's user: no password and no shell, it only runs the kiosk. seatd lets
# the video group have the seat.
chroot "$ROOT" id helix > /dev/null 2>&1 || chroot "$ROOT" useradd -m -s /usr/sbin/nologin helix
chroot "$ROOT" usermod -aG video helix
rm -f "$ROOT/etc/pam.d/helix-desktop"   # the first desktop used a logind session (hito D, first boot)
chroot "$ROOT" systemctl enable helix.service helix-selftest.service helix-autoinstall.service \
  helix-quietcheck.service helix-demo-traffic.service \
  helix-shell.service helix-desktop.service helix-desktopcheck.service getty@tty2.service seatd.service \
  helix-power.path helix-usercheck.service helix-powercheck.service helix-setup.path helix-setupcheck.service \
  helix-health.service helix-settings.service helix-update-report.service helix-updatecheck.service \
  helix-boot-good.service
chroot "$ROOT" systemctl disable getty@tty1.service
# Hito M: a boot that came up well gives its entry its 3 tries back (helix-boot-good) instead of
# taking its counter away.
chroot "$ROOT" systemctl mask systemd-bless-boot.service
# It would put an unsigned systemd-boot on the ESP; the signed one is the build's (hito K).
chroot "$ROOT" systemctl mask systemd-boot-update.service
# Hito L: the root is read-only and verified; there is nothing to repair, and e2fsck would want
# to write.
chroot "$ROOT" systemctl mask systemd-fsck-root.service
chroot "$ROOT" systemctl set-default graphical.target
echo helix > "$ROOT/etc/hostname"
: > "$ROOT/etc/machine-id"
chroot "$ROOT" passwd -d root > /dev/null   # Hélix Live: the console logs in as root, no password

# --- 3. The disk (hito J: two system slots and Datos) ------------------------------------------
# GPT: the EFI system partition (systemd-boot and each slot's UKI in /EFI/Linux, signed: hito K),
# Hélix A and Hélix B (the system, the same size; B empty until the first update) and Datos
# (what is the person's and the machine's: /var/lib/helix, /var/lib/private, /home, /srv and the
# choices of hito I, mounted the same by every slot).
ESP_UUID=$(uuidgen); A_UUID=$(uuidgen); B_UUID=$(uuidgen); DATA_UUID=$(uuidgen)
KERNEL=$(ls "$ROOT"/boot/vmlinuz-* | sort -V | tail -1)
INITRD=$(ls "$ROOT"/boot/initrd.img-* | sort -V | tail -1)
log "kernel $(basename "$KERNEL"); slot A PARTUUID $A_UUID, B $B_UUID"
# A slot's UKI (hito K): the kernel, the initrd and the command line in one PE, signed with db
# (or another key, for the tests that refuse). No root=: the initrd finds it (helix-root). Its
# version, for systemd-boot to boot the newest that is not bad, and panic=10, so that a slot that
# cannot even mount its root goes round again instead of stopping. gpt-auto stays off: helix-disk
# mounts the disk's own partitions. Hito L: ro, and helix.verity=, the root hash of that
# version's slot image (seal), for the initrd to mount it through dm-verity.
CMDLINE="ro console=tty1 console=ttyS0,115200 lsm=landlock,lockdown,yama,integrity,apparmor,bpf systemd.show_status=1 systemd.gpt_auto=0 panic=10"
uki() { # version out helix.verity=… [key name]
  local key=${4:-db}
  printf 'ID=helix\nIMAGE_ID=helix\nIMAGE_VERSION=%s\nVERSION_ID=%s\nPRETTY_NAME="Hélix %s"\n' "$1" "$1" "$1" > /work/os-release-uki
  ukify build --linux="$KERNEL" --initrd="$INITRD" --cmdline="$CMDLINE $3" --os-release=@/work/os-release-uki \
    --secureboot-private-key="$KEYS/$key.key" --secureboot-certificate="$KEYS/$key.crt" --output="$2" > /dev/null
}
# Hito M: the rescue entry's UKI: the same kernel and initrd, no root (helix.rescue: the initrd
# runs the rescue), and its own name, helix-rescue, which systemd-boot sorts after every slot with
# tries left (helix) and before the ones without. panic=0: a rescue that cannot start stays on the
# screen instead of going round.
rescue_uki() { # out
  printf 'ID=helix\nIMAGE_ID=helix-rescue\nIMAGE_VERSION=1\nVERSION_ID=1\nPRETTY_NAME="Hélix · rescate"\n' > /work/os-release-rescue
  ukify build --linux="$KERNEL" --initrd="$INITRD" --cmdline="console=tty1 console=ttyS0,115200 panic=0 helix.rescue" \
    --os-release=@/work/os-release-rescue --secureboot-private-key="$KEYS/db.key" --secureboot-certificate="$KEYS/db.crt" \
    --output="$1" > /dev/null
}
# Hito L: a slot image's dm-verity hash tree (SHA-256 of every 4 KiB block, with a salt), written
# right after the file system, with no superblock; prints the command line's
# helix.verity=<data blocks>,<root hash>,<salt>.
seal() { # image
  local blocks salt hash
  blocks=$(( $(stat -c %s "$1") / 4096 ))
  salt=$(openssl rand -hex 32)
  veritysetup format --no-superblock --data-blocks="$blocks" --hash-offset=$(( blocks * 4096 )) --salt="$salt" \
    "$1" "$1" > /work/verity.txt
  hash=$(sed -n 's/^Root hash:[[:space:]]*//p' /work/verity.txt)
  [ -n "$hash" ] || { log "veritysetup gave no root hash for $1"; cat /work/verity.txt; exit 1; }
  [ "$(stat -c %s "$1")" -le $((ROOT_MB * 1048576)) ] || { log "$1 and its hash tree do not fit in a slot"; exit 1; }
  echo "helix.verity=$blocks,$hash,$salt"
}

# Datos: what the system had there goes there, and the system keeps empty folders to mount on.
# Hito L: /srv too (the protected service's notes): the slot is read-only.
DATA=/work/data
rm -rf "$DATA" && mkdir -p "$DATA/helix" "$DATA/private" "$DATA/home" "$DATA/settings" "$DATA/srv"
cp -a "$ROOT/var/lib/helix/." "$DATA/helix/" 2> /dev/null || true
cp -a "$ROOT/home/." "$DATA/home/"
cp -a "$ROOT/srv/." "$DATA/srv/"
# The desktop session's home, even when the cached system no longer has it (an earlier build moved it).
install -d -o "$(chroot "$ROOT" id -u helix)" -g "$(chroot "$ROOT" id -g helix)" "$DATA/home/helix"
chmod 700 "$DATA/private"   # as systemd wants /var/lib/private
for d in var/lib/helix var/lib/private home srv; do
  rm -rf "${ROOT:?}/$d" && mkdir -p "$ROOT/$d"
done
chmod 700 "$ROOT/var/lib/private"
mkdir -p "$ROOT/var/lib/helix-data" "$ROOT/efi"   # /efi: the ESP, for bless-boot and helix-update
# Datos and the ESP themselves are mounted by helix-disk (a generator), from the disk this slot
# booted from: every Hélix disk names them the same (hito K).
cat > "$ROOT/etc/fstab" << 'EOF'
# Hito J (docs/sistema.md): Datos, the same for both slots; what is the person's lives there.
# Datos itself (/var/lib/helix-data) and the ESP (/efi): helix-disk, from this slot's own disk.
# Hito L: the slot is read-only (dm-verity); /etc and /var are in memory over it (the initrd's
# helix-state), /tmp is in memory, and /srv is in Datos.
/var/lib/helix-data/helix /var/lib/helix none bind,x-systemd.requires-mounts-for=/var/lib/helix-data 0 0
/var/lib/helix-data/private /var/lib/private none bind,x-systemd.requires-mounts-for=/var/lib/helix-data 0 0
/var/lib/helix-data/home /home none bind,x-systemd.requires-mounts-for=/var/lib/helix-data 0 0
/var/lib/helix-data/srv /srv none bind,x-systemd.requires-mounts-for=/var/lib/helix-data 0 0
tmpfs /tmp tmpfs mode=1777,nosuid,nodev,size=40% 0 0
EOF
echo 1 > "$ROOT/etc/helix/version"
# Hito L: /etc and /var start from the image on every boot. Without these stamps, systemd would
# take each boot for one after an update of /usr and rebuild its caches (hwdb, ldconfig) every time.
USR_NSEC=$(stat -c %.9Y "$ROOT/usr" | tr -d .)
for d in etc var; do
  printf '# Hito L: the image is as up to date as its /usr (systemd-update-done).\nTIMESTAMP_NSEC=%s\n' "$USR_NSEC" > "$ROOT/$d/.updated"
  touch -r "$ROOT/usr" "$ROOT/$d/.updated"
done

log "slot images (ext4, ${FS_MB} MiB, then its hash tree): version 1, 2, and 3 with helix broken"
RIMG=/work/root.img
DIMG=/work/data.img
rm -f "$RIMG" "$DIMG" /work/root-2.img /work/root-3.img
for d in dev/pts dev sys proc; do umount -l "$ROOT/$d" 2> /dev/null || true; done
trap - EXIT
# One name for both slots: the partition says which slot it is (GPT), and the file system is the
# same bytes wherever it is written.
mke2fs -q -t ext4 -L helix-system -d "$ROOT" "$RIMG" "${FS_MB}M"
mke2fs -q -t ext4 -L helix-data -d "$DATA" "$DIMG" "${DATA_MB}M"
# debugfs writes a file only into the folder it is in: a list of requests, one a line.
dbg() { # image request...
  local img=$1
  shift
  printf '%s\n' "$@" > /work/debugfs.txt
  debugfs -w -f /work/debugfs.txt "$img" > /dev/null 2>&1
}
version_of() { # image version (the slot's /etc/helix/version)
  printf '%s\n' "$2" > /work/version.txt
  dbg "$1" "cd /etc/helix" "rm version" "write /work/version.txt version"
}
# The test versions are version 1 with their number (and 3 with helix broken), changed before
# they are sealed.
cp --sparse=always "$RIMG" /work/root-2.img && version_of /work/root-2.img 2
cp --sparse=always "$RIMG" /work/root-3.img && version_of /work/root-3.img 3
printf 'not a program: hito J'"'"'s broken version 3\n' > /work/broken-helix
dbg /work/root-3.img "cd /usr/bin" "rm helix" "write /work/broken-helix helix" "sif helix mode 0100755"
V1=$(seal "$RIMG")
V2=$(seal /work/root-2.img)
V3=$(seal /work/root-3.img)
log "version 1: $V1"
uki 1 /work/helix-1.efi "$V1"
uki 2 /work/helix-2.efi "$V2"
uki 3 /work/helix-3.efi "$V3"
uki 3 /work/helix-3-other-db.efi "$V3" other-db
rescue_uki /work/helix-rescue.efi

# Hito M: systemd-boot 259 (Ubuntu 26.04's, in the builder: Dockerfile.builder), for
# reboot-on-error. Slot A's entry starts with its 3 tries: every boot counts. The rescue entry has
# no counter: it is there for when no slot has tries left.
log "EFI system partition (systemd-boot $(cat /opt/systemd-boot-259/version), slot A's UKI and the rescue's, signed with db)"
ESP=/work/esp.img
rm -f "$ESP"
mkfs.vfat -n HELIX-ESP -C "$ESP" $((ESP_MB * 1024)) > /dev/null
mmd -i "$ESP" ::/EFI ::/EFI/BOOT ::/EFI/Linux ::/loader
sbsign --key "$KEYS/db.key" --cert "$KEYS/db.crt" --output /work/BOOTX64.EFI \
  /opt/systemd-boot-259/systemd-bootx64.efi > /dev/null 2>&1
mcopy -i "$ESP" /work/BOOTX64.EFI ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$ESP" /work/helix-1.efi ::/EFI/Linux/helix-a+3.efi
mcopy -i "$ESP" /work/helix-rescue.efi ::/EFI/Linux/helix-rescue.efi
printf 'default helix-*\ntimeout 0\nreboot-on-error auto\n' > /work/loader.conf
mcopy -i "$ESP" /work/loader.conf ::/loader/loader.conf

log "GPT disk image"
rm -f "$DISK"
truncate -s $(( (1 + ESP_MB + 2 * ROOT_MB + DATA_MB + 1) * 1024 * 1024 )) "$DISK"
sgdisk -o \
  -n 1:2048:+${ESP_MB}M -t 1:ef00 -c 1:helix-esp -u 1:"$ESP_UUID" \
  -n 2:0:+${ROOT_MB}M -t 2:8304 -c 2:helix-a -u 2:"$A_UUID" \
  -n 3:0:+${ROOT_MB}M -t 3:8304 -c 3:helix-b -u 3:"$B_UUID" \
  -n 4:0:+${DATA_MB}M -t 4:8300 -c 4:helix-data -u 4:"$DATA_UUID" "$DISK" > /dev/null
start() { sgdisk -i "$1" "$DISK" | sed -n 's/^First sector: \([0-9]*\).*/\1/p'; }
dd if="$ESP" of="$DISK" bs=512 seek="$(start 1)" conv=notrunc,sparse status=none
dd if="$RIMG" of="$DISK" bs=512 seek="$(start 2)" conv=notrunc,sparse status=none
dd if="$DIMG" of="$DISK" bs=512 seek="$(start 4)" conv=notrunc,sparse status=none
sgdisk -p "$DISK" | tail -5
log "done: $DISK ($(du -h --apparent-size "$DISK" | cut -f1))"

# --- 4. The test updates (hitos J and K), each a disk: its version, the slot's image (hito L:
# with its hash tree), its UKI (signed with db), SHA256SUMS and SHA256SUMS.sig (SHA256SUMS signed
# with the update key).
#   2  the same system with its number          3  helix broken: it boots but Hélix does not watch
#   bad  version 3 with root.img changed after it was summed           old  version 1
#   unsigned, other-key, sums-changed  version 3 without SHA256SUMS.sig, signed with someone
#        else's update key, and with SHA256SUMS changed after it was signed
#   uki-not-db  version 3 signed right, its UKI signed with someone else's db
log "test updates: 2, 3 (helix broken), bad, old, unsigned, other-key, sums-changed, uki-not-db"
bundle() { # name version root-image uki [how: signed|unsigned|other-key|sums-changed|piece-changed]
  local dir=/work/update-$1 img=/work/update-$1.img how=${5:-signed}
  rm -rf "$dir" "$img" && mkdir -p "$dir"
  echo "$2" > "$dir/version"
  cp "$4" "$dir/helix.efi"
  cp --sparse=always "$3" "$dir/root.img"
  (cd "$dir" && sha256sum version helix.efi root.img > SHA256SUMS)
  local key=update
  [ "$how" = other-key ] && key=other-update
  [ "$how" = unsigned ] || openssl dgst -sha256 -sign "$KEYS/$key.key" -out "$dir/SHA256SUMS.sig" "$dir/SHA256SUMS"
  case "$how" in
    sums-changed) echo "# a line added after it was signed" >> "$dir/SHA256SUMS" ;;
    piece-changed) printf 'X' | dd of="$dir/root.img" bs=1 seek=1000000 conv=notrunc status=none ;;
  esac
  mke2fs -q -t ext4 -L helix-update -d "$dir" "$img" "$(( $(du -m --apparent-size "$3" | cut -f1) + 400 ))M"
  rm -rf "$dir"
}
bundle 2 2 /work/root-2.img /work/helix-2.efi
bundle 3 3 /work/root-3.img /work/helix-3.efi
rm -f /work/root-2.img /work/root-3.img
# The ones that are refused are version 3 (newer than 2, so that it is not their version that
# refuses them), with a small root image; old is version 1.
truncate -s 4M /work/root-small.img && mke2fs -q -t ext4 /work/root-small.img
bundle bad 3 /work/root-small.img /work/helix-3.efi piece-changed
bundle old 1 /work/root-small.img /work/helix-1.efi
bundle unsigned 3 /work/root-small.img /work/helix-3.efi unsigned
bundle other-key 3 /work/root-small.img /work/helix-3.efi other-key
bundle sums-changed 3 /work/root-small.img /work/helix-3.efi sums-changed
bundle uki-not-db 3 /work/root-small.img /work/helix-3-other-db.efi
rm -f /work/root-small.img
ls -la --block-size=M /work/update-*.img | awk '{print "  " $5, $9}'
