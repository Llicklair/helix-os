//! The programs helix-boot brought along: the files of `\HELIX\PROGRAMS` on the boot
//! partition, read whole into memory before the firmware left (there is no disk driver
//! yet, hito N5). They are only data to the kernel: what runs them is ring 3.

use helix_bootinfo::{BootInfo, File, MAX_FILES};

use crate::arch::Global;
use crate::memory;

static FILES: Global<([File; MAX_FILES], usize)> =
    Global::new(([File { name: [0; 32], name_len: 0, phys: 0, size: 0 }; MAX_FILES], 0));

pub fn init(info: &BootInfo) {
    let count = (info.file_count as usize).min(MAX_FILES);
    unsafe { *FILES.get() = (info.files, count) };
}

/// The file called `name`: its bytes, and the physical address they start at (a page).
pub fn get(name: &str) -> Option<(&'static [u8], u64)> {
    let (files, count) = unsafe { &*FILES.get() };
    let file = files[..*count].iter().find(|f| f.name() == name.as_bytes())?;
    let bytes = unsafe { core::slice::from_raw_parts(memory::virt(file.phys), file.size as usize) };
    Some((bytes, file.phys))
}

/// The names of all of them, with their sizes.
pub fn list() -> impl Iterator<Item = (&'static str, u64)> {
    let (files, count) = unsafe { &*FILES.get() };
    files[..*count].iter().map(|f| (core::str::from_utf8(f.name()).unwrap_or("?"), f.size))
}
