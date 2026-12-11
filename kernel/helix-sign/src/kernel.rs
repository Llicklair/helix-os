//! A signed kernel (N20): the kernel's ELF as the build made it, then its signature with the
//! person's db key (PKCS #1 v1.5 over the ELF's SHA-256), then FOOTER bytes: MAGIC, the
//! signature's length and the ELF's (each a u32, little-endian). It is what goes in a slot
//! (\HELIX\A\KERNEL, \HELIX\B\KERNEL), in an update, and in \HELIX\PROGRAMS\KERNEL for the
//! installer to copy. The loader takes the ELF by its program headers, so a signed kernel still
//! boots where nothing checks it.

use crate::rsa::MAX_BYTES;

pub const MAGIC: [u8; 8] = *b"HXSIGNED";
pub const FOOTER: usize = 16;

/// The ELF and its signature, if `file` is a signed kernel.
pub fn split(file: &[u8]) -> Option<(&[u8], &[u8])> {
    let footer = file.len().checked_sub(FOOTER).map(|at| &file[at..])?;
    if footer[..8] != MAGIC {
        return None;
    }
    let signature = u32::from_le_bytes([footer[8], footer[9], footer[10], footer[11]]) as usize;
    let elf = u32::from_le_bytes([footer[12], footer[13], footer[14], footer[15]]) as usize;
    if signature > MAX_BYTES || elf + signature + FOOTER != file.len() {
        return None;
    }
    Some((&file[..elf], &file[elf..elf + signature]))
}

/// The footer of a signed kernel whose ELF and signature have these lengths.
pub fn footer(elf: usize, signature: usize) -> [u8; FOOTER] {
    let mut out = [0u8; FOOTER];
    out[..8].copy_from_slice(&MAGIC);
    out[8..12].copy_from_slice(&(signature as u32).to_le_bytes());
    out[12..].copy_from_slice(&(elf as u32).to_le_bytes());
    out
}
