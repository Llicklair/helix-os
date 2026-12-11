//! The user programs the kernel carries for its boot test (kernel/helix-user), built
//! before the kernel by kernel/run.sh into HELIX_USER_DIR.

macro_rules! program {
    ($name:ident, $file:literal) => {
        pub static $name: &[u8] = include_bytes!(concat!(env!("HELIX_USER_DIR"), "/", $file));
    };
}

program!(WORKER, "worker");
program!(OWNER, "owner");
program!(KREAD, "kread");
program!(OTHERWRITE, "otherwrite");
program!(PRIVILEGED, "privileged");
program!(BADSYS, "badsys");
program!(BENCH, "bench");
program!(QUICK, "quick");
program!(OVERFLOW, "overflow");
program!(SERVER, "server");
program!(CLIENT, "client");
program!(CAPTEST, "captest");
program!(TAKER, "taker");
program!(SENDER, "sender");
program!(ROGUE, "rogue");
program!(FPU, "fpu");
// Mejora 13: x87, SSE and AVX values (or none) kept across switches and CPUs (M13.3-dev).
program!(FPU_WIDE, "fpu-wide");
// Hito N5: the disk's driver and file server, and two tasks that share pages.
program!(VIRTIO_BLK, "virtio-blk");
// ampliacion.md, D1: the driver of an NVMe disk, which speaks to `fs` as virtio-blk does.
program!(NVME, "nvme");
// ampliacion.md, D6: the driver of an AHCI controller's SATA disk, which speaks to `fs` as
// virtio-blk does.
program!(AHCI, "ahci");
// Hito N12: the keyboard's and the mouse's driver.
program!(VIRTIO_INPUT, "virtio-input");
// ampliacion.md, D5: the driver of an xHCI controller, for the keyboards and mice on its ports.
program!(XHCI, "xhci");
// ampliacion.md, D4: the sound card's driver.
program!(VIRTIO_SND, "virtio-snd");
// ampliacion.md, H1: the driver of a PC's Intel HD Audio controller, under the same protocol.
program!(HDA, "hda");
// ampliacion.md, D7: the driver of the PC's PS/2 keyboard (the i8042 controller).
program!(I8042, "i8042");
program!(FS, "fs");
// ampliacion.md, D8: a USB stick's file server (FAT32 and exFAT), as `fs` is for helixfs.
program!(FAT, "fat");
program!(LENDER, "lender");
program!(BORROWER, "borrower");
// Hito N15: the network's driver and stack, outside the kernel (net.rs). Until the merge
// these are placeholder bins that only exit (helix-user/src/bin/{virtio-net,net}.rs).
program!(VIRTIO_NET, "virtio-net");
program!(NET, "net");
// ampliacion.md, D2: the driver of Intel's e1000 cards, which speaks to `net` as virtio-net does.
program!(E1000, "e1000");
// Mejora 14: the internal disks' drivers, which only read: no command of theirs writes
// (tests_m14.rs; check.sh looks). D1's `nvme` and D6's `ahci` also write.
program!(NVME_READ, "nvme-read");
program!(AHCI_READ, "ahci-read");
