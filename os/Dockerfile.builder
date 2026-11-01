# Builds Hélix Live (docs/sistema.md, hito A) and boots it in a virtual machine.
# debootstrap makes the system, mtools and mke2fs -d make the partitions without loop
# devices, systemd-boot is the UEFI loader, and QEMU with OVMF is the test machine.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      debootstrap ca-certificates mtools dosfstools e2fsprogs gdisk systemd-boot-efi \
      qemu-system-x86 ovmf python3 uuid-runtime \
 && rm -rf /var/lib/apt/lists/*
