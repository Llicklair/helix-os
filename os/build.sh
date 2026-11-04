#!/usr/bin/env bash
# Builds Hélix Live (docs/sistema.md, hitos A-D) inside the builder container (os/os.sh):
# an Ubuntu 24.04 minimal system with helix, helix-sensor and helix-enforcer, as a GPT disk
# image with an EFI system partition (systemd-boot), two ext4 system slots and Datos (hito J),
# and the test updates of hito J. No loop devices: the ESP is written with mtools, the
# file systems with mke2fs -d, and what changes in an image with debugfs.
#
#   /src  the repository (read-only)    /work  scratch    /out  results
set -euo pipefail

ROOT=/work/root
DISK=/work/helix-live.img
ESP_MB=256
ROOT_MB=2560
DATA_MB=1024
SUITE=noble
MIRROR=${MIRROR:-http://archive.ubuntu.com/ubuntu}
log() { echo "[os $(date +%T)] $*"; }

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
  gdisk dosfstools e2fsprogs systemd-boot-efi systemd-boot util-linux iproute2 \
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
  "$ROOT/usr/lib/helix/update-report.py" "$ROOT/usr/lib/helix/updatecheck.py"
# The desktop session's user: no password and no shell, it only runs the kiosk. seatd lets
# the video group have the seat.
chroot "$ROOT" id helix > /dev/null 2>&1 || chroot "$ROOT" useradd -m -s /usr/sbin/nologin helix
chroot "$ROOT" usermod -aG video helix
rm -f "$ROOT/etc/pam.d/helix-desktop"   # the first desktop used a logind session (hito D, first boot)
chroot "$ROOT" systemctl enable helix.service helix-selftest.service helix-autoinstall.service \
  helix-quietcheck.service helix-demo-traffic.service \
  helix-shell.service helix-desktop.service helix-desktopcheck.service getty@tty2.service seatd.service \
  helix-power.path helix-usercheck.service helix-powercheck.service helix-setup.path helix-setupcheck.service \
  helix-health.service helix-settings.service helix-update-report.service helix-updatecheck.service
chroot "$ROOT" systemctl disable getty@tty1.service
chroot "$ROOT" systemctl set-default graphical.target
echo helix > "$ROOT/etc/hostname"
: > "$ROOT/etc/machine-id"
chroot "$ROOT" passwd -d root > /dev/null   # Hélix Live: the console logs in as root, no password

# --- 3. The disk (hito J: two system slots and Datos) ------------------------------------------
# GPT: the EFI system partition (systemd-boot; each slot's kernel and initrd in /A and /B),
# Hélix A and Hélix B (the system, the same size; B empty until the first update) and Datos
# (what is the person's and the machine's: /var/lib/helix, /var/lib/private, /home and the
# choices of hito I, mounted the same by every slot through its /etc/fstab).
ESP_UUID=$(uuidgen); A_UUID=$(uuidgen); B_UUID=$(uuidgen); DATA_UUID=$(uuidgen)
KERNEL=$(ls "$ROOT"/boot/vmlinuz-* | sort -V | tail -1)
INITRD=$(ls "$ROOT"/boot/initrd.img-* | sort -V | tail -1)
log "kernel $(basename "$KERNEL"); slot A PARTUUID $A_UUID, B $B_UUID"

# Datos: what the system had there goes there, and the system keeps empty folders to mount on.
DATA=/work/data
rm -rf "$DATA" && mkdir -p "$DATA/helix" "$DATA/private" "$DATA/home" "$DATA/settings"
cp -a "$ROOT/var/lib/helix/." "$DATA/helix/" 2> /dev/null || true
cp -a "$ROOT/home/." "$DATA/home/"
# The desktop session's home, even when the cached system no longer has it (an earlier build moved it).
install -d -o "$(chroot "$ROOT" id -u helix)" -g "$(chroot "$ROOT" id -g helix)" "$DATA/home/helix"
chmod 700 "$DATA/private"   # as systemd wants /var/lib/private
for d in var/lib/helix var/lib/private home; do
  rm -rf "${ROOT:?}/$d" && mkdir -p "$ROOT/$d"
done
chmod 700 "$ROOT/var/lib/private"
mkdir -p "$ROOT/var/lib/helix-data" "$ROOT/efi"   # /efi: the ESP, for bless-boot and helix-update
# The ESP by its name, mounted when it is used: systemd's gpt-auto did not mount it on this disk
# (docs/sistema.md, hito J), and the slots' images are the same on every machine.
cat > "$ROOT/etc/fstab" << 'EOF'
# Hito J (docs/sistema.md): Datos, the same for both slots; what is the person's lives there.
PARTLABEL=helix-esp /efi vfat umask=0077,x-systemd.automount,x-systemd.idle-timeout=120 0 0
PARTLABEL=helix-data /var/lib/helix-data ext4 defaults 0 2
/var/lib/helix-data/helix /var/lib/helix none bind,x-systemd.requires-mounts-for=/var/lib/helix-data 0 0
/var/lib/helix-data/private /var/lib/private none bind,x-systemd.requires-mounts-for=/var/lib/helix-data 0 0
/var/lib/helix-data/home /home none bind,x-systemd.requires-mounts-for=/var/lib/helix-data 0 0
EOF
echo 1 > "$ROOT/etc/helix/version"

# The entry of a slot: its version first (systemd-boot boots the newest that is not bad), and
# panic=10, so that a slot that cannot even mount its root goes round again instead of stopping.
entry() { # slot version partuuid
  printf 'title Hélix %s (ranura %s)\nsort-key helix\nversion %s\nlinux /%s/vmlinuz\ninitrd /%s/initrd.img\noptions root=PARTUUID=%s rw console=tty1 console=ttyS0,115200 lsm=landlock,lockdown,yama,integrity,apparmor,bpf systemd.show_status=1 panic=10\n' \
    "$2" "$1" "$2" "$1" "$1" "$3"
}

log "EFI system partition (systemd-boot)"
ESP=/work/esp.img
rm -f "$ESP"
mkfs.vfat -n HELIX-ESP -C "$ESP" $((ESP_MB * 1024)) > /dev/null
mmd -i "$ESP" ::/EFI ::/EFI/BOOT ::/loader ::/loader/entries ::/A ::/B
mcopy -i "$ESP" /usr/lib/systemd/boot/efi/systemd-bootx64.efi ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$ESP" "$KERNEL" ::/A/vmlinuz
mcopy -i "$ESP" "$INITRD" ::/A/initrd.img
printf 'default helix-*\ntimeout 0\n' > /work/loader.conf
entry A 1 "$A_UUID" > /work/helix-a.conf
mcopy -i "$ESP" /work/loader.conf ::/loader/loader.conf
mcopy -i "$ESP" /work/helix-a.conf ::/loader/entries/helix-a.conf

log "slot A (ext4, ${ROOT_MB} MiB) and Datos (ext4, ${DATA_MB} MiB)"
RIMG=/work/root.img
DIMG=/work/data.img
rm -f "$RIMG" "$DIMG"
for d in dev/pts dev sys proc; do umount -l "$ROOT/$d" 2> /dev/null || true; done
trap - EXIT
mke2fs -q -t ext4 -L helix-a -d "$ROOT" "$RIMG" "${ROOT_MB}M"
mke2fs -q -t ext4 -L helix-data -d "$DATA" "$DIMG" "${DATA_MB}M"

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

# --- 4. The test updates (hito J), each a disk: its version, the slot's image, its kernel and initrd,
# and the SHA-256 of each (SHA256SUMS). 2: the same system with its number; 3: helix broken, so that
# it boots but Hélix does not watch; bad: version 3 with its kernel changed after it was summed;
# old: version 1.
log "test updates: 2, 3 (helix broken), bad (a piece changed) and old (version 1)"
bundle() { # name version root-image
  local dir=/work/update-$1 img=/work/update-$1.img
  rm -rf "$dir" "$img" && mkdir -p "$dir"
  echo "$2" > "$dir/version"
  cp "$KERNEL" "$dir/vmlinuz"
  cp "$INITRD" "$dir/initrd.img"
  cp --sparse=always "$3" "$dir/root.img"
  (cd "$dir" && sha256sum version vmlinuz initrd.img root.img > SHA256SUMS)
  mke2fs -q -t ext4 -L "helix-update-$1" -d "$dir" "$img" "$(( $(du -m --apparent-size "$3" | cut -f1) + 400 ))M"
  rm -rf "$dir"
}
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
cp --sparse=always "$RIMG" /work/root-2.img && version_of /work/root-2.img 2
bundle 2 2 /work/root-2.img
cp --sparse=always "$RIMG" /work/root-3.img && version_of /work/root-3.img 3
printf 'not a program: hito J'"'"'s broken version 3\n' > /work/broken-helix
dbg /work/root-3.img "cd /usr/bin" "rm helix" "write /work/broken-helix helix" "sif helix mode 0100755"
bundle 3 3 /work/root-3.img
rm -f /work/root-2.img /work/root-3.img
# bad: summed as version 3 (newer than 2, so that it is its sum that refuses it), then one byte of
# its kernel changed; with a small root image (the kernel's sum fails first). old: version 1.
truncate -s 4M /work/root-small.img && mke2fs -q -t ext4 /work/root-small.img
bundle bad 3 /work/root-small.img
head -c 1000000 "$KERNEL" > /work/vmlinuz-changed && printf 'X' >> /work/vmlinuz-changed && tail -c +1000002 "$KERNEL" >> /work/vmlinuz-changed
dbg /work/update-bad.img "rm vmlinuz" "write /work/vmlinuz-changed vmlinuz"
bundle old 1 /work/root-small.img
rm -f /work/root-small.img /work/vmlinuz-changed
ls -la --block-size=M /work/update-*.img | awk '{print "  " $5, $9}'
