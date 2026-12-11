//! What helix-boot hands to helix-kernel: where memory is, where the kernel landed, where
//! the screen is, the programs it brought along, the ACPI tables and the page the other CPUs
//! start in. Both sides use this one definition (`repr(C)`, physical addresses only, nothing
//! that points into the loader).
#![no_std]

/// "HELIXBOO": the kernel refuses anything else.
pub const MAGIC: u64 = 0x4845_4c49_5842_4f4f;
/// All physical memory is mapped here, in the loader's page tables and in the kernel's own.
pub const PHYSICAL_OFFSET: u64 = 0xffff_8000_0000_0000;
/// Where the kernel image lives (kernel/helix-kernel/linker.ld).
pub const KERNEL_BASE: u64 = 0xffff_ffff_8000_0000;
pub const MAX_SEGMENTS: usize = 8;
pub const MAX_FILES: usize = 16;

/// UEFI memory types the loader gives what it leaves to the kernel (UEFI reserves
/// 0x8000_0000 and up for operating system loaders).
pub const MEMORY_KERNEL: u32 = 0x8000_0000;
/// The loader's page tables, the first kernel stack and this boot information.
pub const MEMORY_BOOT: u32 = 0x8000_0001;
/// The files the loader read for the kernel (`files`).
pub const MEMORY_FILES: u32 = 0x8000_0002;
/// Mejora 13: the page below 1 MiB where the other CPUs start (`trampoline`).
pub const MEMORY_TRAMPOLINE: u32 = 0x8000_0003;

/// UEFI memory types the kernel may take once the firmware is gone.
pub const MEMORY_BOOT_SERVICES_CODE: u32 = 3;
pub const MEMORY_BOOT_SERVICES_DATA: u32 = 4;
pub const MEMORY_CONVENTIONAL: u32 = 7;

/// A piece of the kernel image: `pages` pages at `virt`, backed by `phys`, with the ELF
/// permissions of its segment (`flags`: 1 execute, 2 write, 4 read).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Segment {
    pub virt: u64,
    pub phys: u64,
    pub pages: u64,
    pub flags: u64,
}

/// The firmware's framebuffer (UEFI GOP). `format` 0: RGB, 1: BGR, anything else: unknown.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Framebuffer {
    pub base: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
}

/// A file of the boot partition's `\HELIX\PROGRAMS`, read whole: `size` bytes at `phys`, page
/// aligned. Its name is ASCII, `name_len` bytes of `name`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct File {
    pub name: [u8; 32],
    pub name_len: u64,
    pub phys: u64,
    pub size: u64,
}

impl File {
    pub fn name(&self) -> &[u8] {
        &self.name[..(self.name_len as usize).min(32)]
    }
}

#[repr(C)]
pub struct BootInfo {
    pub magic: u64,
    /// The firmware's memory map as UEFI gives it: `memory_map_count` descriptors,
    /// `memory_desc_size` bytes apart (wider than `MemoryDescriptor` on some firmware).
    pub memory_map: u64,
    pub memory_map_count: u64,
    pub memory_desc_size: u64,
    pub segments: [Segment; MAX_SEGMENTS],
    pub segment_count: u64,
    pub framebuffer: Framebuffer,
    pub files: [File; MAX_FILES],
    pub file_count: u64,
    /// Hito N13: the wall clock as the firmware said it before the kernel started (UEFI's
    /// GetTime), in seconds since 1970, UTC; 0 if it said nothing.
    pub time: u64,
    /// ampliacion.md, E1: where the ACPI tables start (the RSDP, from UEFI's configuration
    /// table), physical; 0 if the firmware has none. Mejora 13 reads the MADT through it too.
    pub acpi: u64,
    // Mejora 13. New fields go at the end: the loader's page for this is zeroed, so a kernel
    // started by an older loader reads 0 in them (one CPU), and an older kernel ignores them.
    /// The physical address of a page below 1 MiB, of type `MEMORY_TRAMPOLINE`, for the code the
    /// other CPUs start in (a start-up IPI names a page there); 0 if none.
    pub trampoline: u64,
    /// Hito N19: the slot of an installed disk this kernel was loaded from (1 is A, 2 is B), by
    /// the slots' state (kernel/slots-protocol.rs); 0 for the kernel the loader carries (a medium,
    /// or a disk with no slots).
    pub slot: u64,
    /// Hito N20: 1 if Secure Boot was on, so that the firmware started only a loader signed by a
    /// key of its db, and the loader only a kernel signed by one too: its own (inside it, signed
    /// with it) or a slot's, checked against the same keys. 0 if it was off: nothing was checked.
    pub secure: u64,
    /// With Secure Boot on and a slot's kernel: the common name of the certificate whose key
    /// signed it (its first SIGNER bytes); empty for the loader's own kernel.
    pub signer: [u8; SIGNER],
    pub signer_len: u64,
    /// Hito N21: 1 if the loader started this kernel (the one inside it) as the rescue: no slot had
    /// a try left, or a kernel it could start.
    pub rescue: u64,
    /// For the rescue: each slot's kernel as the loader checked it. 0 not checked (Secure Boot off,
    /// or no kernel in the slot), 1 signed by a key of the firmware's db, 2 not.
    pub slot_kernels: [u64; 2],
}

/// The room BootInfo has for a signer's name.
pub const SIGNER: usize = 64;

/// One UEFI memory descriptor.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryDescriptor {
    pub kind: u32,
    pub _pad: u32,
    pub phys_start: u64,
    pub virt_start: u64,
    pub pages: u64,
    pub attribute: u64,
}
