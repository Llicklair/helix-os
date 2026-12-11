//! Hito N11 (docs/nucleo.md): the seal of the system disk. kernel/run.sh builds this kernel
//! with HELIX_SEAL, the SHA-256 of the disk's inode table, the root of helixfs's Merkle tree:
//! the file server serves only that disk, checks each content against its inode the first
//! time it reads it, and lets only the disk's data places be written (fs.rs). Here, what the
//! kernel itself does with it: only programs and code from the sealed disk run, and what did
//! not match or was refused is told. A kernel built without HELIX_SEAL runs any disk, as up to
//! hito N10 (mejora 7's chain writes its disk).

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};

/// The seal this kernel carries, if it was built with one.
pub const SEAL: Option<[u8; 32]> = parse(option_env!("HELIX_SEAL"));

const fn parse(hex: Option<&str>) -> Option<[u8; 32]> {
    let Some(hex) = hex else { return None };
    let b = hex.as_bytes();
    if b.is_empty() {
        return None;
    }
    assert!(b.len() == 64, "HELIX_SEAL is 64 hexadecimal digits");
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = digit(b[2 * i]) << 4 | digit(b[2 * i + 1]);
        i += 1;
    }
    Some(out)
}

const fn digit(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("HELIX_SEAL is 64 lowercase hexadecimal digits"),
    }
}

pub fn sealed() -> bool {
    SEAL.is_some()
}

/// Hito N21: the seal again, after a mark, so that the rescue reads it from a slot's kernel file
/// without running it (helix-install/src/sealed.rs, MARK): the mark, then the 32 bytes of the seal,
/// zeros without one. `sealed` reads it, so that the linker keeps it.
static SEAL_MARK: [u8; 48] = {
    let mut out = [0u8; 48];
    let mark = b"HELIX-SEAL-MARK1";
    let mut i = 0;
    while i < 16 {
        out[i] = mark[i];
        i += 1;
    }
    if let Some(seal) = SEAL {
        while i < 48 {
            out[i] = seal[i - 16];
            i += 1;
        }
    }
    out
};

/// The mark, as the rescue finds it: kept in the kernel's image (`main` reads it at boot).
pub fn mark() -> &'static [u8; 48] {
    core::hint::black_box(&SEAL_MARK)
}

/// The disk contents that did not match the SHA-256 their inode keeps, by path, each told once.
static BROKEN: Global<Vec<Vec<u8>>> = Global::new(Vec::new());
/// How many times a program or code was not run because it is not on the sealed disk.
pub static REFUSED: AtomicU64 = AtomicU64::new(0);

/// `path` gave EIO from a sealed disk: its content does not match its inode's SHA-256.
pub fn broken(path: &[u8]) {
    let new = without_interrupts(|| {
        let all = unsafe { &mut *BROKEN.get() };
        if all.iter().any(|p| p == path) {
            false
        } else {
            all.push(path.to_vec());
            true
        }
    });
    if new {
        kprintln!(
            "HELIX-KERNEL: seal: {} does not match the SHA-256 its inode keeps: EIO",
            core::str::from_utf8(path).unwrap_or("?")
        );
    }
}

/// The paths told by `broken`, in the order they were.
pub fn broken_paths() -> Vec<Vec<u8>> {
    without_interrupts(|| unsafe { (*BROKEN.get()).clone() })
}

/// `what` at `path` was not run (EACCES): it is not on the sealed disk.
pub fn refused(what: &str, path: &[u8]) {
    REFUSED.fetch_add(1, Ordering::Relaxed);
    kprintln!(
        "HELIX-KERNEL: seal: {what} {} not run: it is not on the sealed disk (EACCES)",
        core::str::from_utf8(path).unwrap_or("?")
    );
}
