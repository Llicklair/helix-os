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
