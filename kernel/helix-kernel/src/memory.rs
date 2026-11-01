//! Physical memory (frames, from the firmware's map) and the kernel's own page tables.
//!
//! Layout of the kernel's address space:
//! - `PHYSICAL_OFFSET` and up: all physical memory, in 2 MiB pages (devices uncached);
//! - `HEAP_BASE`: the kernel heap (heap.rs), 4 KiB pages;
//! - `KERNEL_BASE`: the kernel image, 4 KiB pages, as the loader placed it.
//!
//! The lower half is empty: it is for tasks (hito N2).

use helix_bootinfo::{self as bi, BootInfo, MemoryDescriptor, PHYSICAL_OFFSET};

use crate::arch::{self, Global, without_interrupts};

pub const PAGE: u64 = 4096;
const GIB: u64 = 1 << 30;

pub const PRESENT: u64 = 1;
pub const WRITABLE: u64 = 1 << 1;
const UNCACHED: u64 = (1 << 3) | (1 << 4);
const HUGE: u64 = 1 << 7;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

/// What a physical address looks like from the kernel.
pub fn virt(phys: u64) -> *mut u8 {
    (PHYSICAL_OFFSET + phys) as *mut u8
}

/// Free and used frames, one bit each (1: used). A frame given out twice, or freed twice,
/// stops the kernel: nothing else must ever be able to hand the same memory to two owners.
struct Frames {
    bitmap: *mut u64,
    words: usize,
    free: u64,
    total: u64,
    hint: usize,
}

static FRAMES: Global<Frames> =
    Global::new(Frames { bitmap: core::ptr::null_mut(), words: 0, free: 0, total: 0, hint: 0 });
static ROOT: Global<u64> = Global::new(0);
static DIRECT_END: Global<u64> = Global::new(0);

fn descriptors(info: &BootInfo) -> impl Iterator<Item = &MemoryDescriptor> {
    (0..info.memory_map_count)
        .map(move |i| unsafe { &*(virt(info.memory_map + i * info.memory_desc_size) as *const MemoryDescriptor) })
}

/// Memory the firmware no longer needs and nothing of the loader's lives in.
fn usable(d: &MemoryDescriptor) -> bool {
    matches!(d.kind, bi::MEMORY_CONVENTIONAL | bi::MEMORY_BOOT_SERVICES_CODE | bi::MEMORY_BOOT_SERVICES_DATA)
}

pub fn init(info: &BootInfo) {
    // --- Frames: a bitmap as long as the highest usable frame, kept in the first usable
    // region big enough for it.
    let end = descriptors(info).filter(|d| usable(d)).map(|d| d.phys_start + d.pages * PAGE).max().unwrap_or(0);
    let frames_count = end / PAGE;
    let words = frames_count.div_ceil(64) as usize;
    let bitmap_pages = (words as u64 * 8).div_ceil(PAGE);
    let home = descriptors(info)
        .find(|d| usable(d) && d.pages >= bitmap_pages && d.phys_start > 0)
        .expect("no room for the frame bitmap")
        .phys_start;
    let frames = unsafe { &mut *FRAMES.get() };
    frames.bitmap = virt(home) as *mut u64;
    frames.words = words;
    unsafe { core::ptr::write_bytes(frames.bitmap, 0xff, words) };
    for d in descriptors(info).filter(|d| usable(d)) {
        for f in d.phys_start / PAGE..d.phys_start / PAGE + d.pages {
            frames.set(f as usize, false);
            frames.free += 1;
        }
    }
    for f in home / PAGE..home / PAGE + bitmap_pages {
        frames.set(f as usize, true);
        frames.free -= 1;
    }
    if !frames.get(0) {
        frames.set(0, true); // physical address 0 is never handed out: it would look like null
        frames.free -= 1;
    }
    frames.total = frames.free;

    // --- The kernel's own page tables: physical memory (all RAM, and at least the first
    // 4 GiB, where the devices are) and the kernel image. Nothing of the loader's.
    let ram_end = descriptors(info)
        .filter(|d| (1..=bi::MEMORY_CONVENTIONAL).contains(&d.kind) || d.kind == 9 || d.kind == 10)
        .map(|d| d.phys_start + d.pages * PAGE)
        .max()
        .unwrap_or(0);
    let direct_end = ram_end.max(4 * GIB).div_ceil(GIB) * GIB;
    let root = new_table();
    for phys in (0..direct_end).step_by(2 << 20) {
        let flags = if (3 * GIB..4 * GIB).contains(&phys) { UNCACHED } else { 0 };
        let pd = walk(root, PHYSICAL_OFFSET + phys, 2);
        unsafe { *pd.add(index(PHYSICAL_OFFSET + phys, 1)) = phys | PRESENT | WRITABLE | HUGE | flags };
    }
    for s in &info.segments[..info.segment_count as usize] {
        for p in 0..s.pages {
            map(root, s.virt + p * PAGE, s.phys + p * PAGE, WRITABLE);
        }
    }
    unsafe {
        *ROOT.get() = root;
        *DIRECT_END.get() = direct_end;
        arch::set_cr3(root);
    }
}

impl Frames {
    fn get(&self, f: usize) -> bool {
        unsafe { *self.bitmap.add(f / 64) & (1 << (f % 64)) != 0 }
    }
    fn set(&mut self, f: usize, used: bool) {
        let word = unsafe { &mut *self.bitmap.add(f / 64) };
        if used { *word |= 1 << (f % 64) } else { *word &= !(1 << (f % 64)) }
    }
}

/// A free frame (its physical address), now used; `None` when memory is out.
pub fn alloc_frame() -> Option<u64> {
    without_interrupts(|| {
        let frames = unsafe { &mut *FRAMES.get() };
        for n in 0..frames.words {
            let w = (frames.hint + n) % frames.words;
            let word = unsafe { *frames.bitmap.add(w) };
            if word != u64::MAX {
                let f = w * 64 + (!word).trailing_zeros() as usize;
                frames.set(f, true);
                frames.free -= 1;
                frames.hint = w;
                return Some(f as u64 * PAGE);
            }
        }
        None
    })
}

pub fn free_frame(phys: u64) {
    without_interrupts(|| {
        let frames = unsafe { &mut *FRAMES.get() };
        let f = (phys / PAGE) as usize;
        assert!(phys % PAGE == 0 && f < frames.words * 64 && frames.get(f), "frame {phys:#x} freed but not in use");
        frames.set(f, false);
        frames.free += 1;
    })
}

/// (free frames, frames the kernel could ever hand out).
pub fn frame_counts() -> (u64, u64) {
    without_interrupts(|| unsafe { ((*FRAMES.get()).free, (*FRAMES.get()).total) })
}

pub fn root() -> u64 {
    unsafe { *ROOT.get() }
}

pub fn direct_end() -> u64 {
    unsafe { *DIRECT_END.get() }
}

fn new_table() -> u64 {
    let phys = alloc_frame().expect("out of memory for page tables");
    unsafe { core::ptr::write_bytes(virt(phys), 0, PAGE as usize) };
    phys
}

/// Which entry of the table at `level` (3: the top, 0: the last) `virt` goes through.
fn index(virt: u64, level: u32) -> usize {
    ((virt >> (12 + 9 * level)) & 511) as usize
}

/// The table at `level` that maps `virt`, made on the way if missing. Stops the kernel
/// if a huge page is in the way.
fn walk(root: u64, virt_addr: u64, levels: u32) -> *mut u64 {
    let mut table = root;
    for level in (4 - levels..4).rev() {
        let entry = unsafe { &mut *(virt(table) as *mut u64).add(index(virt_addr, level)) };
        if *entry & PRESENT == 0 {
            *entry = new_table() | PRESENT | WRITABLE;
        }
        assert!(*entry & HUGE == 0, "{virt_addr:#x} is inside a huge page");
        table = *entry & ADDRESS;
    }
    virt(table) as *mut u64
}

/// Maps the 4 KiB page at `virt_addr` to `phys`. It must not be mapped already.
pub fn map(root: u64, virt_addr: u64, phys: u64, flags: u64) {
    without_interrupts(|| {
        let pt = walk(root, virt_addr, 3);
        let entry = unsafe { &mut *pt.add(index(virt_addr, 0)) };
        assert!(*entry & PRESENT == 0, "{virt_addr:#x} is already mapped");
        *entry = phys | PRESENT | flags;
    })
}

/// Unmaps the 4 KiB page at `virt_addr` and says which frame it had (the caller owns it).
pub fn unmap(root: u64, virt_addr: u64) -> Option<u64> {
    without_interrupts(|| {
        let pt = walk(root, virt_addr, 3);
        let entry = unsafe { &mut *pt.add(index(virt_addr, 0)) };
        if *entry & PRESENT == 0 {
            return None;
        }
        let phys = *entry & ADDRESS;
        *entry = 0;
        arch::invlpg(virt_addr);
        Some(phys)
    })
}

/// The physical address behind `virt_addr`, following the tables as the CPU does.
pub fn translate(root: u64, virt_addr: u64) -> Option<u64> {
    let mut table = root;
    for level in (0..4).rev() {
        let entry = unsafe { *(virt(table) as *const u64).add(index(virt_addr, level)) };
        if entry & PRESENT == 0 {
            return None;
        }
        if level > 0 && entry & HUGE != 0 {
            let size = 1u64 << (12 + 9 * level);
            return Some((entry & ADDRESS & !(size - 1)) + (virt_addr & (size - 1)));
        }
        table = entry & ADDRESS;
    }
    Some(table + (virt_addr & (PAGE - 1)))
}
