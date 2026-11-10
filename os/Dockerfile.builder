# Builds Hélix Live (docs/sistema.md, hito A) and boots it in a virtual machine.
# debootstrap makes the system, mtools and mke2fs -d make the partitions without loop
# devices, systemd-boot is the UEFI loader, and QEMU with OVMF is the test machine. Hito K:
# ukify and sbsign make and sign the UKIs, virt-fw-vars puts the person's keys in OVMF, and
# pefile, zstd and git let the judge look inside the UKIs and the repository's history. Hito L:
# veritysetup makes each slot's hash tree, and checks the slots from outside.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      debootstrap ca-certificates mtools dosfstools e2fsprogs gdisk systemd-boot-efi \
      qemu-system-x86 ovmf python3 uuid-runtime \
      openssl sbsigntool systemd-ukify python3-pefile python3-virt-firmware zstd git cryptsetup-bin \
 && rm -rf /var/lib/apt/lists/*
# Hito M: systemd-boot from Ubuntu 26.04 (systemd 259), only its EFI program, which build.sh signs
# with db. Since 258 it restarts when the firmware refuses an entry that has tries left
# (reboot-on-error), so that try counts. apt checks the archive's signature, as for the rest; the
# pin keeps every other package from 24.04.
RUN printf 'Types: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: resolute-updates\nComponents: universe\nSigned-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n' \
      > /etc/apt/sources.list.d/resolute.sources \
 && printf 'Package: *\nPin: release n=resolute-updates\nPin-Priority: 1\n' > /etc/apt/preferences.d/resolute \
 && apt-get update \
 && cd /tmp && apt-get download systemd-boot-efi/resolute-updates \
 && mkdir -p /opt/systemd-boot-259 && dpkg-deb -x systemd-boot-efi_*.deb /tmp/sdboot \
 && cp /tmp/sdboot/usr/lib/systemd/boot/efi/systemd-bootx64.efi /opt/systemd-boot-259/ \
 && dpkg-deb -f systemd-boot-efi_*.deb Version > /opt/systemd-boot-259/version \
 && rm -rf /tmp/sdboot /tmp/systemd-boot-efi_*.deb /etc/apt/sources.list.d/resolute.sources \
      /etc/apt/preferences.d/resolute /var/lib/apt/lists/*
