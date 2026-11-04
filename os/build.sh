#!/usr/bin/env bash
# Builds Hélix Live (docs/sistema.md, hitos A-D) inside the builder container (os/os.sh):
# an Ubuntu 24.04 minimal system with helix, helix-sensor and helix-enforcer, as a GPT disk
# image with an EFI system partition (systemd-boot) and an ext4 root. No loop devices:
# the ESP is written with mtools and the root with mke2fs -d.
#
#   /src  the repository (read-only)    /work  scratch    /out  results
set -euo pipefail

ROOT=/work/root
DISK=/work/helix-live.img
ESP_MB=256
ROOT_MB=2560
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
  gdisk dosfstools e2fsprogs systemd-boot-efi util-linux iproute2 \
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
  "$ROOT/usr/lib/helix/setup.py" "$ROOT/usr/lib/helix/setupcheck.py"
# The desktop session's user: no password and no shell, it only runs the kiosk. seatd lets
# the video group have the seat.
chroot "$ROOT" id helix > /dev/null 2>&1 || chroot "$ROOT" useradd -m -s /usr/sbin/nologin helix
chroot "$ROOT" usermod -aG video helix
rm -f "$ROOT/etc/pam.d/helix-desktop"   # the first desktop used a logind session (hito D, first boot)
chroot "$ROOT" systemctl enable helix.service helix-selftest.service helix-autoinstall.service \
  helix-quietcheck.service helix-demo-traffic.service \
  helix-shell.service helix-desktop.service helix-desktopcheck.service getty@tty2.service seatd.service \
  helix-power.path helix-usercheck.service helix-powercheck.service helix-setup.path helix-setupcheck.service
chroot "$ROOT" systemctl disable getty@tty1.service
chroot "$ROOT" systemctl set-default graphical.target
echo helix > "$ROOT/etc/hostname"
: > "$ROOT/etc/machine-id"
chroot "$ROOT" passwd -d root > /dev/null   # Hélix Live: the console logs in as root, no password

# --- 3. The disk -----------------------------------------------------------------------------
ESP_UUID=$(uuidgen); ROOT_UUID=$(uuidgen)
KERNEL=$(ls "$ROOT"/boot/vmlinuz-* | sort -V | tail -1)
INITRD=$(ls "$ROOT"/boot/initrd.img-* | sort -V | tail -1)
log "kernel $(basename "$KERNEL"), root PARTUUID $ROOT_UUID"

log "EFI system partition (systemd-boot)"
ESP=/work/esp.img
rm -f "$ESP"
mkfs.vfat -n HELIX-ESP -C "$ESP" $((ESP_MB * 1024)) > /dev/null
mmd -i "$ESP" ::/EFI ::/EFI/BOOT ::/loader ::/loader/entries
mcopy -i "$ESP" /usr/lib/systemd/boot/efi/systemd-bootx64.efi ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$ESP" "$KERNEL" ::/vmlinuz
mcopy -i "$ESP" "$INITRD" ::/initrd.img
printf 'default helix.conf\ntimeout 0\n' > /work/loader.conf
# The BPF LSM is in the kernel but not on its list by default: the enforcer needs it.
printf 'title Hélix Live\nlinux /vmlinuz\ninitrd /initrd.img\noptions root=PARTUUID=%s rw console=tty1 console=ttyS0,115200 lsm=landlock,lockdown,yama,integrity,apparmor,bpf systemd.show_status=1\n' \
  "$ROOT_UUID" > /work/helix.conf
mcopy -i "$ESP" /work/loader.conf ::/loader/loader.conf
mcopy -i "$ESP" /work/helix.conf ::/loader/entries/helix.conf

log "root file system (ext4, ${ROOT_MB} MiB)"
RIMG=/work/root.img
rm -f "$RIMG"
for d in dev/pts dev sys proc; do umount -l "$ROOT/$d" 2> /dev/null || true; done
trap - EXIT
mke2fs -q -t ext4 -L helix-root -d "$ROOT" "$RIMG" "${ROOT_MB}M"

log "GPT disk image"
rm -f "$DISK"
truncate -s $(( (1 + ESP_MB + ROOT_MB + 1) * 1024 * 1024 )) "$DISK"
sgdisk -o \
  -n 1:2048:+${ESP_MB}M -t 1:ef00 -c 1:"EFI system" -u 1:"$ESP_UUID" \
  -n 2:0:+${ROOT_MB}M -t 2:8304 -c 2:"Helix root" -u 2:"$ROOT_UUID" "$DISK" > /dev/null
start() { sgdisk -i "$1" "$DISK" | sed -n 's/^First sector: \([0-9]*\).*/\1/p'; }
dd if="$ESP" of="$DISK" bs=512 seek="$(start 1)" conv=notrunc,sparse status=none
dd if="$RIMG" of="$DISK" bs=512 seek="$(start 2)" conv=notrunc,sparse status=none
sgdisk -p "$DISK" | tail -4
log "done: $DISK ($(du -h --apparent-size "$DISK" | cut -f1))"
