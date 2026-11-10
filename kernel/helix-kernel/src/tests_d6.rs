//! The boot test of D6 (docs/ampliacion.md): the sealed disk on q35's AHCI controller, a SATA
//! disk on port 2, in the boot kernel/d6.sh makes (the boot file d6.boot). There is no virtio-blk
//! and no NVMe controller, so the kernel starts `ahci` for the disk; then the checks of hito N5
//! (tests5.rs) run as they are: the driver outside and stopped where it misbehaves, the whole
//! disk read with the host's SHA-256, the files, the Linux programs' lines (kernel/d6.sh
//! compares them with Linux's), the memory shared, and a driver stopped in the middle of a read.
//! Which port the driver serves, it says in its first line, and kernel/d6.sh looks for it.

use alloc::format;

use crate::tests::Report;
use crate::{files, pci, storage};

/// An AHCI controller's class code: mass storage, SATA, AHCI 1.0.
const AHCI_CLASS: [u8; 3] = [0x01, 0x06, 0x01];

/// Whether this is the boot of kernel/d6.sh.
pub fn boot() -> bool {
    files::get("d6.boot").is_some()
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: D6: a SATA disk, on AHCI (docs/ampliacion.md, kernel/d6.sh)");
    let found = storage::find_device();
    let class = found.as_ref().ok().and_then(|&n| pci::get(n)).map(|d| d.class);
    let ahci = class == Some(AHCI_CLASS);
    let said = match &found {
        Ok(n) => format!("device {n}, class {class:02x?}"),
        Err(why) => format!("none: {why}"),
    };
    r.check(
        "D6",
        1,
        "the disk on AHCI",
        ahci,
        format_args!(
            "the disk's controller: {said} (an AHCI controller, with no virtio-blk or NVMe one: {})",
            if ahci { "ok" } else { "NO" }
        ),
    );
    crate::tests5::run(r);
}
