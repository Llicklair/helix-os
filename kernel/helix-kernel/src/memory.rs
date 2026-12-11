//! Physical memory (frames, from the firmware's map), the kernel's own page tables, and
//! the address spaces of tasks.
//!
//! Every address space looks like this:
//! - the lower half: the task's own (ring 3), its program and its stack, nothing else;
//! - `PHYSICAL_OFFSET` and up: all physical memory, in 2 MiB pages, never executable
//!   (devices uncached);
//! - `HEAP_BASE`: the kernel heap (heap.rs);
//! - `KERNEL_STACKS`: kernel stacks, each with an unmapped guard page below it (the threads',
//!   then each CPU's own, mejora 13);
//! - `KERNEL_BASE`: the kernel image, its code read-only and its data never executable.
//!
//! The upper half is the very same tables in every address space: they are all made at
//! boot, so that a task made later sees all of the kernel, and none of it as its own.
//!
//! A frame can have more than one holder (hito N5): a task that shared a page of its own
//! with another, the tasks it shared it with, a device that was given it for DMA. Such a
//! frame is counted (`hold`, `let_go`) and freed when the last holder lets it go.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use helix_bootinfo::{self as bi, BootInfo, MemoryDescriptor, PHYSICAL_OFFSET};

use crate::arch::{self, Global, without_interrupts};

pub const PAGE: u64 = 4096;
const GIB: u64 = 1 << 30;

pub const PRESENT: u64 = 1;
pub const WRITABLE: u64 = 1 << 1;
pub const USER: u64 = 1 << 2;
pub const UNCACHED: u64 = (1 << 3) | (1 << 4);
const HUGE: u64 = 1 << 7;
/// A page of a task backed by a frame it does not own (a boot file's, shared by every task
/// that runs the program, read-only; a device's registers; the kernel's own): never freed
/// with the task. A bit the CPU leaves to the system.
pub const BORROWED: u64 = 1 << 9;
/// A page whose frame has more than one holder: counted, and freed by the last (another bit
/// left to the system).
pub const SHARED: u64 = 1 << 10;
/// A page another task shared with this one: not its own, so it cannot share it on.
pub const RECEIVED: u64 = 1 << 11;
/// K3 (docs/ampliacion.md): private memory whose frame fork shares between a parent and its child
/// (with SHARED, so that each holds it and the last to let it go frees it). Never writable while
/// it is so: bits the CPU does not look at.
pub const PRIVATE: u64 = 1 << 53;
/// K3: such a page that may be written: the first write gives it a frame of its own (`break_cow`).
pub const COPY_ON_WRITE: u64 = 1 << 52;
pub const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
/// Where the lower half, a task's own, ends.
pub const USER_END: u64 = 0x0000_8000_0000_0000;

pub const KERNEL_STACKS: u64 = 0xffff_e000_0000_0000;
/// Hito N17: where Windows maps KUSER_SHARED_DATA, the page its kernel shares with every driver
/// (NetKVM reads the time there, at 0xfffff780_00000014, in nine places of its code). It is in the
/// upper half, but under a top-level entry (495) the kernel never uses: a task that is given the
/// page (`map_windows_page`) has that entry of its own, open to ring 3 for that page only, and no
/// other task's changes. Only ndiskpi is given it (net.rs).
pub const WINDOWS_SHARED_PAGE: u64 = 0xffff_f780_0000_0000;
pub const KERNEL_STACK_PAGES: u64 = 4;
/// Each kernel stack has a slot of this many pages: the first is the guard, never mapped.
const STACK_SLOT_PAGES: u64 = 8;
/// One kernel stack a thread (sched::MAX_THREADS): 512 slots, 16 MiB of addresses, their page
/// tables made at boot; the frames only when a thread takes one.
pub const MAX_STACKS: usize = crate::sched::MAX_THREADS;
/// Mejora 13: after the threads' slots, each CPU's own stacks (its kernel stack and its two
/// interrupt stacks), never freed. They do not take the threads' slots: a case of N8 alone runs
/// 48 threads.
const CPU_STACKS: usize = 3;
const STACK_SLOTS: usize = MAX_STACKS + crate::smp::MAX_CPUS * CPU_STACKS;

/// What a physical address looks like from the kernel.
pub fn virt(phys: u64) -> *mut u8 {
    (PHYSICAL_OFFSET + phys) as *mut u8
}

/// Free and used frames, one bit each (1: used). A frame given out twice, or freed twice,
/// stops the kernel: nothing must ever be able to hand the same memory to two owners.
struct Frames {
    bitmap: *mut u64,
    words: usize,
    free: u64,
    total: u64,
    hint: usize,
}

static FRAMES: Global<Frames> =
    Global::new(Frames { bitmap: core::ptr::null_mut(), words: 0, free: 0, total: 0, hint: 0 });
/// How many hold each frame that has more than one holder. A frame that is not here has one
/// (or none, if free): entries exist only while two or more hold it.
static HOLDERS: Global<BTreeMap<u64, u32>> = Global::new(BTreeMap::new());
static ROOT: Global<u64> = Global::new(0);
static DIRECT_END: Global<u64> = Global::new(0);
static STACK_USED: Global<[bool; MAX_STACKS]> = Global::new([false; MAX_STACKS]);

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
    let words = (end / PAGE).div_ceil(64) as usize;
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

    // Pages marked not executable mean something only with this on.
    const EFER: u32 = 0xc000_0080;
    arch::wrmsr(EFER, arch::rdmsr(EFER) | 1 << 11);

    // --- The kernel's own page tables. Every upper-half table is made now, to be shared.
    let ram_end = descriptors(info)
        .filter(|d| (1..=bi::MEMORY_CONVENTIONAL).contains(&d.kind) || d.kind == 9 || d.kind == 10)
        .map(|d| d.phys_start + d.pages * PAGE)
        .max()
        .unwrap_or(0);
    let direct_end = ram_end.max(4 * GIB).div_ceil(GIB) * GIB;
    let root = new_table();
    for i in 256..512 {
        unsafe { *(virt(root) as *mut u64).add(i) = new_table() | PRESENT | WRITABLE };
    }
    for phys in (0..direct_end).step_by(2 << 20) {
        let flags = if (3 * GIB..4 * GIB).contains(&phys) { UNCACHED } else { 0 };
        let pd = walk(root, PHYSICAL_OFFSET + phys, 2);
        unsafe {
            *pd.add(index(PHYSICAL_OFFSET + phys, 1)) = phys | PRESENT | WRITABLE | HUGE | NO_EXECUTE | flags;
        }
    }
    // W^X: code can be run and not written; everything else can be written and not run.
    for s in &info.segments[..info.segment_count as usize] {
        let flags = if s.flags & 2 != 0 { WRITABLE } else { 0 } | if s.flags & 1 != 0 { 0 } else { NO_EXECUTE };
        for p in 0..s.pages {
            map(root, s.virt + p * PAGE, s.phys + p * PAGE, flags);
        }
    }
    // The tables of the kernel stacks' region, so that mapping a stack never makes one.
    for slot in 0..STACK_SLOTS as u64 {
        walk(root, KERNEL_STACKS + slot * STACK_SLOT_PAGES * PAGE, 3);
    }
    unsafe {
        *ROOT.get() = root;
        *DIRECT_END.get() = direct_end;
        arch::set_cr3(root);
        // Write protection holds for the kernel too: its code is read-only even to itself.
        arch::set_cr0(arch::cr0() | 1 << 16);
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

/// Hito N16: `n` free frames one after the other, below 4 GiB, now used: the physical address of
/// the first. For a device that reads and writes a buffer longer than a page by its physical
/// address and cannot be given a list (the RTL8139's receive ring, 32 KiB and more), and that
/// only has 32 bits of address. `None` if there is no such run.
pub fn alloc_run(n: usize) -> Option<u64> {
    without_interrupts(|| {
        let frames = unsafe { &mut *FRAMES.get() };
        let below_4g = ((1u64 << 32) / PAGE) as usize;
        let last = (frames.words * 64).min(below_4g);
        let mut start = 0;
        while start + n <= last {
            match (start..start + n).find(|&f| frames.get(f)) {
                Some(used) => start = used + 1,
                None => {
                    for f in start..start + n {
                        frames.set(f, true);
                    }
                    frames.free -= n as u64;
                    return Some(start as u64 * PAGE);
                }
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

/// One more holder of `frame` (the first is whoever had it alone).
pub fn hold(frame: u64) {
    without_interrupts(|| *unsafe { &mut *HOLDERS.get() }.entry(frame).or_insert(1) += 1)
}

/// One holder of `frame` lets it go: the last one frees it.
pub fn let_go(frame: u64) {
    without_interrupts(|| {
        let holders = unsafe { &mut *HOLDERS.get() };
        match holders.get_mut(&frame) {
            Some(count) => {
                *count -= 1;
                if *count == 1 {
                    holders.remove(&frame);
                }
            }
            None => free_frame(frame), // its only holder
        }
    })
}

/// What happens to the frame of a page entry that goes: it is let go if shared, freed if it
/// is the task's own, and left alone if borrowed.
fn drop_entry(entry: u64) {
    if entry & SHARED != 0 {
        let_go(entry & ADDRESS);
    } else if entry & BORROWED == 0 {
        free_frame(entry & ADDRESS);
    }
}

/// `drop_entry`, once no CPU can reach the frame any more (tlb.rs).
pub fn drop_entry_now(entry: u64) {
    drop_entry(entry);
}

/// Mejora 13, phase 3: a page entry of `root` that was there goes (`old`): its frame now, or, if
/// another CPU runs `root` and may still translate with it, once that CPU has flushed (tlb.rs).
fn gone(root: u64, old: u64) {
    if crate::tlb::remote(root) {
        crate::tlb::changed(root);
        crate::tlb::drop_later(old);
    } else {
        drop_entry(old);
    }
}

/// A frame that a page of task `root` had until now, held once more than it is mapped (a kept
/// page of a file, mprotect): let go now, or once every CPU that may reach it has flushed.
pub fn let_go_unmapped(root: u64, frame: u64) {
    if crate::tlb::remote(root) {
        crate::tlb::changed(root);
        crate::tlb::drop_later(frame | PRESENT | SHARED);
    } else {
        let_go(frame);
    }
}

/// (free frames, frames the kernel could ever hand out).
pub fn frame_counts() -> (u64, u64) {
    without_interrupts(|| unsafe { ((*FRAMES.get()).free, (*FRAMES.get()).total) })
}

/// The kernel's own address space.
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

/// The table `levels` steps down from `root` that maps `virt_addr`, made on the way if
/// missing (in the lower half, open to ring 3: the last entry decides). Stops the kernel
/// if a huge page is in the way.
fn walk(root: u64, virt_addr: u64, levels: u32) -> *mut u64 {
    let open = if virt_addr < USER_END { USER } else { 0 };
    let mut table = root;
    for level in (4 - levels..4).rev() {
        let entry = unsafe { &mut *(virt(table) as *mut u64).add(index(virt_addr, level)) };
        if *entry & PRESENT == 0 {
            *entry = new_table() | PRESENT | WRITABLE | open;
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

/// The last-level entry that maps `virt_addr`, if every table on the way is there (none is
/// made).
fn leaf(root: u64, virt_addr: u64) -> Option<&'static mut u64> {
    let mut table = root;
    for level in (1..4).rev() {
        let entry = unsafe { *(virt(table) as *const u64).add(index(virt_addr, level)) };
        if entry & PRESENT == 0 || entry & HUGE != 0 {
            return None;
        }
        table = entry & ADDRESS;
    }
    Some(unsafe { &mut *(virt(table) as *mut u64).add(index(virt_addr, 0)) })
}

/// The pages mapped in [start, end) of `root`, in order (hito N10). The tables on the way that
/// are not there are skipped whole, so that a large empty range (Wine reserves gigabytes) costs
/// little.
pub fn mapped_in(root: u64, start: u64, end: u64) -> Vec<u64> {
    let mut out = Vec::new();
    if start < end {
        without_interrupts(|| mapped_below(root, 3, 0, start, end, &mut out));
    }
    out
}

/// How many pages are mapped in [start, end) of `root`, and how many of those are not the
/// process's own (`BORROWED` or `SHARED`: a file's pages, memory shared with others): what
/// /proc/<pid>/statm says is resident and shared (hito N13). Walks the tables as `mapped_in`,
/// without a list: a process of the desktop has some hundred thousand pages.
pub fn resident_in(root: u64, start: u64, end: u64) -> (u64, u64) {
    let mut counts = (0, 0);
    if start < end {
        without_interrupts(|| resident_below(root, 3, 0, start, end, &mut counts));
    }
    counts
}

fn resident_below(table: u64, level: u32, base: u64, start: u64, end: u64, counts: &mut (u64, u64)) {
    let span = 1u64 << (12 + 9 * level);
    let entries = unsafe { core::slice::from_raw_parts(virt(table) as *const u64, 512) };
    let first = if start > base { ((start - base) / span) as usize } else { 0 };
    for (i, &e) in entries.iter().enumerate().skip(first) {
        let at = base + i as u64 * span;
        if at >= end {
            break;
        }
        if e & PRESENT == 0 {
            continue;
        }
        if level == 0 {
            counts.0 += 1;
            if e & (BORROWED | SHARED) != 0 {
                counts.1 += 1;
            }
        } else if e & HUGE == 0 {
            resident_below(e & ADDRESS, level - 1, at, start.max(at), end, counts);
        }
    }
}

fn mapped_below(table: u64, level: u32, base: u64, start: u64, end: u64, out: &mut Vec<u64>) {
    let span = 1u64 << (12 + 9 * level);
    let entries = unsafe { core::slice::from_raw_parts(virt(table) as *const u64, 512) };
    let first = if start > base { ((start - base) / span) as usize } else { 0 };
    for (i, &e) in entries.iter().enumerate().skip(first) {
        let at = base + i as u64 * span;
        if at >= end {
            break;
        }
        if e & PRESENT == 0 {
            continue;
        }
        if level == 0 {
            out.push(at);
        } else if e & HUGE == 0 {
            mapped_below(e & ADDRESS, level - 1, at, start.max(at), end, out);
        }
    }
}

/// Unmaps the 4 KiB page at `virt_addr` and says which frame it had, and whether that
/// frame is borrowed (`BORROWED`: not the caller's to free).
pub fn unmap_page(root: u64, virt_addr: u64) -> Option<(u64, bool)> {
    without_interrupts(|| {
        let entry = leaf(root, virt_addr)?;
        if *entry & PRESENT == 0 {
            return None;
        }
        let page = (*entry & ADDRESS, *entry & BORROWED != 0);
        *entry = 0;
        arch::invlpg(virt_addr);
        Some(page)
    })
}

/// Unmaps the 4 KiB page at `virt_addr` and says which frame it had (the caller owns it).
pub fn unmap(root: u64, virt_addr: u64) -> Option<u64> {
    unmap_page(root, virt_addr).map(|(phys, _)| phys)
}

/// Unmaps a task's page at `virt_addr`, and its frame goes as `drop_entry` says. False if
/// nothing was mapped there.
pub fn release(root: u64, virt_addr: u64) -> bool {
    without_interrupts(|| {
        let Some(entry) = leaf(root, virt_addr) else { return false };
        let old = *entry;
        if old & PRESENT == 0 {
            return false;
        }
        *entry = 0;
        arch::invlpg(virt_addr);
        gone(root, old);
        true
    })
}

/// C2 (mremap): the page mapped at `from` goes to `to`, which nothing maps, with its frame and
/// every bit of its entry (who holds the frame does not change: one mapping of it still). Another
/// CPU that runs `root` flushes `from` before the call returns (tlb.rs). False if nothing was
/// mapped at `from`.
pub fn move_page(root: u64, from: u64, to: u64) -> bool {
    without_interrupts(|| {
        let Some(entry) = leaf(root, from) else { return false };
        let old = *entry;
        if old & PRESENT == 0 {
            return false;
        }
        *entry = 0;
        arch::invlpg(from);
        if crate::tlb::remote(root) {
            crate::tlb::changed(root);
        }
        let pt = walk(root, to, 3);
        let target = unsafe { &mut *pt.add(index(to, 0)) };
        assert!(*target & PRESENT == 0, "{to:#x} is already mapped");
        *target = old;
        true
    })
}

/// The page at `virt_addr` as mapped: its frame and its flags (the entry's own bits).
pub fn page(root: u64, virt_addr: u64) -> Option<(u64, u64)> {
    without_interrupts(|| {
        let entry = leaf(root, virt_addr)?;
        (*entry & PRESENT != 0).then_some((*entry & ADDRESS, *entry & !ADDRESS))
    })
}

/// Gives the mapped page at `virt_addr` the frame `phys` and `flags` instead of what it
/// had; false if nothing is mapped there.
pub fn remap(root: u64, virt_addr: u64, phys: u64, flags: u64) -> bool {
    without_interrupts(|| {
        let Some(entry) = leaf(root, virt_addr) else { return false };
        let old = *entry;
        if old & PRESENT == 0 {
            return false;
        }
        let new = phys | PRESENT | flags;
        *entry = new;
        arch::invlpg(virt_addr);
        // Mejora 13, phase 3: another frame, or fewer rights (writing, ring 3, running), and
        // another CPU that runs `root` flushes before the call returns (tlb.rs). More rights, or
        // only the system's own bits, need nothing: a stale entry only faults, and the fault
        // finds the page as it is.
        let fewer = (old & ADDRESS) != phys
            || (old & WRITABLE != 0 && new & WRITABLE == 0)
            || (old & USER != 0 && new & USER == 0)
            || (old & NO_EXECUTE == 0 && new & NO_EXECUTE != 0);
        if fewer && crate::tlb::remote(root) {
            crate::tlb::changed(root);
        }
        true
    })
}

/// The physical address behind `virt_addr` and what may be done there, as the CPU decides
/// it: writable and open to ring 3 only if every level says so, not executable if any does.
pub fn lookup(root: u64, virt_addr: u64) -> Option<(u64, u64)> {
    let mut table = root;
    let mut allowed = WRITABLE | USER;
    let mut no_execute = 0;
    for level in (0..4).rev() {
        let entry = unsafe { *(virt(table) as *const u64).add(index(virt_addr, level)) };
        if entry & PRESENT == 0 {
            return None;
        }
        allowed &= entry;
        no_execute |= entry & NO_EXECUTE;
        if level > 0 && entry & HUGE != 0 {
            let size = 1u64 << (12 + 9 * level);
            return Some(((entry & ADDRESS & !(size - 1)) + (virt_addr & (size - 1)), allowed | no_execute));
        }
        table = entry & ADDRESS;
    }
    Some((table + (virt_addr & (PAGE - 1)), allowed | no_execute))
}

pub fn translate(root: u64, virt_addr: u64) -> Option<u64> {
    lookup(root, virt_addr).map(|(phys, _)| phys)
}

/// The frame behind a task's page, if ring 3 may read it (and write it, if asked).
pub fn user_page(root: u64, virt_addr: u64, write: bool) -> Option<u64> {
    if virt_addr >= USER_END {
        return None;
    }
    let (phys, flags) = lookup(root, virt_addr)?;
    (flags & USER != 0 && (!write || flags & WRITABLE != 0)).then_some(phys)
}

/// Hito N17: `frame` mapped at WINDOWS_SHARED_PAGE in the address space `root`, with `flags` (ring 3
/// may reach it), under tables of that address space's own; freed with it.
pub fn map_windows_page(root: u64, frame: u64, flags: u64) {
    without_interrupts(|| {
        let top = index(WINDOWS_SHARED_PAGE, 3);
        let kernels = unsafe { *(virt(self::root()) as *const u64).add(top) };
        let entry = unsafe { &mut *(virt(root) as *mut u64).add(top) };
        assert!(*entry == kernels, "the task has its Windows page already");
        let mut table = new_table();
        *entry = table | PRESENT | WRITABLE | USER;
        for level in [2, 1] {
            let next = new_table();
            unsafe {
                *(virt(table) as *mut u64).add(index(WINDOWS_SHARED_PAGE, level)) = next | PRESENT | WRITABLE | USER
            };
            table = next;
        }
        unsafe { *(virt(table) as *mut u64).add(index(WINDOWS_SHARED_PAGE, 0)) = frame | PRESENT | USER | flags };
    })
}

/// A new address space: empty lower half, the kernel's upper half.
pub fn new_address_space() -> Option<u64> {
    let root = alloc_frame()?;
    unsafe {
        core::ptr::write_bytes(virt(root), 0, PAGE as usize);
        core::ptr::copy_nonoverlapping(
            (virt(self::root()) as *const u64).add(256),
            (virt(root) as *mut u64).add(256),
            256,
        );
    }
    Some(root)
}

/// Frees everything a task's address space has in its lower half (but borrowed frames, and
/// shared ones others still hold), its tables and the address space itself. The upper half
/// is the kernel's, and stays.
pub fn destroy_address_space(root: u64) {
    fn free_tree(table: u64, level: u32) {
        for i in 0..512 {
            let entry = unsafe { *(virt(table) as *const u64).add(i) };
            if entry & PRESENT == 0 {
                continue;
            }
            if level > 0 {
                assert!(entry & HUGE == 0, "a task has a huge page");
                free_tree(entry & ADDRESS, level - 1);
            } else {
                drop_entry(entry);
            }
        }
        free_frame(table);
    }
    without_interrupts(|| {
        assert!(root != self::root(), "the kernel's address space is not a task's");
        // Mejora 13: never one another CPU still runs (its tables would be freed under it).
        assert!(!crate::tlb::remote(root), "address space {root:#x} freed while another CPU runs it");
        for i in 0..256 {
            let entry = unsafe { *(virt(root) as *const u64).add(i) };
            if entry & PRESENT != 0 {
                free_tree(entry & ADDRESS, 2);
            }
        }
        // Hito N17: the Windows page's entry, if the task had one of its own.
        let top = index(WINDOWS_SHARED_PAGE, 3);
        let entry = unsafe { *(virt(root) as *const u64).add(top) };
        if entry != unsafe { *(virt(self::root()) as *const u64).add(top) } {
            free_tree(entry & ADDRESS, 2);
        }
        free_frame(root);
    })
}

/// A copy of a task's address space, for a process `fork` makes (hito N7): its own pages are
/// copied whole (not copy on write yet), borrowed ones are borrowed again, and shared ones
/// get one more holder. `None` if memory runs out (nothing of the copy is left then).
pub fn fork_space(parent: u64) -> Option<u64> {
    let child = new_address_space()?;
    let mut cow_parent = false;
    let entries = |table: u64| unsafe { core::slice::from_raw_parts(virt(table) as *const u64, 512) };
    for (i4, &e4) in entries(parent)[..256].iter().enumerate() {
        if e4 & PRESENT == 0 {
            continue;
        }
        for (i3, &e3) in entries(e4 & ADDRESS).iter().enumerate() {
            if e3 & PRESENT == 0 {
                continue;
            }
            for (i2, &e2) in entries(e3 & ADDRESS).iter().enumerate() {
                if e2 & PRESENT == 0 {
                    continue;
                }
                for (i1, &e1) in entries(e2 & ADDRESS).iter().enumerate() {
                    if e1 & PRESENT == 0 {
                        continue;
                    }
                    let at = (i4 as u64) << 39 | (i3 as u64) << 30 | (i2 as u64) << 21 | (i1 as u64) << 12;
                    let (frame, flags) = (e1 & ADDRESS, e1 & !ADDRESS & !PRESENT);
                    let mut flags = flags;
                    let mapped = if e1 & SHARED != 0 {
                        hold(frame);
                        frame
                    } else if e1 & BORROWED != 0 {
                        frame
                    } else if e1 & WRITABLE != 0 {
                        // K3: shared by the two, read-only, until one of them writes it: the parent's
                        // entry too (and any CPU that runs the parent forgets its old one, tlb.rs).
                        hold(frame);
                        flags = (flags & !WRITABLE) | SHARED | PRIVATE | COPY_ON_WRITE;
                        let pt = virt(e2 & ADDRESS) as *mut u64;
                        unsafe { *pt.add(i1) = frame | PRESENT | flags };
                        arch::invlpg(at);
                        cow_parent = true;
                        frame
                    } else {
                        let Some(copy) = alloc_frame() else {
                            destroy_address_space(child);
                            return None;
                        };
                        unsafe { core::ptr::copy_nonoverlapping(virt(frame), virt(copy), PAGE as usize) };
                        copy
                    };
                    map(child, at, mapped, flags);
                }
            }
        }
    }
    if cow_parent && crate::tlb::remote(parent) {
        crate::tlb::changed(parent);
    }
    Some(child)
}

/// How many hold `frame` (one, unless more were added: SHARED).
fn holders_of(frame: u64) -> u32 {
    unsafe { &*HOLDERS.get() }.get(&frame).copied().unwrap_or(1)
}

/// K3: a write to the copy-on-write page at `virt_addr` of `root`: it gets a frame of its own (the
/// same one, if nobody else holds it any more), writable and never executable (W^X). Whether it
/// was such a page.
pub fn break_cow(root: u64, virt_addr: u64) -> bool {
    without_interrupts(|| {
        let Some(entry) = leaf(root, virt_addr) else { return false };
        let old = *entry;
        if old & PRESENT == 0 || old & COPY_ON_WRITE == 0 {
            return false;
        }
        let frame = old & ADDRESS;
        let flags = (old & !ADDRESS & !(COPY_ON_WRITE | PRIVATE | SHARED)) | WRITABLE | NO_EXECUTE;
        if holders_of(frame) == 1 {
            *entry = frame | flags;
            arch::invlpg(virt_addr);
            return true;
        }
        let Some(copy) = alloc_frame() else { return false };
        unsafe { core::ptr::copy_nonoverlapping(virt(frame), virt(copy), PAGE as usize) };
        *entry = copy | flags;
        arch::invlpg(virt_addr);
        // The shared frame: one holder less, once no CPU of this space can reach it.
        let_go_unmapped(root, frame);
        true
    })
}

/// A kernel stack: its slot and the address of its top. The page below it is never
/// mapped, so running off its end is a fault and not someone else's memory. Its frames are
/// zeroed (mejora 12): no stack starts with another task's bytes, and under QEMU the code it
/// translated from them before is dropped now, not kept for the thread's whole life.
pub fn alloc_kernel_stack() -> Option<(usize, u64)> {
    without_interrupts(|| {
        let used = unsafe { &mut *STACK_USED.get() };
        let slot = used.iter().position(|u| !u)?;
        let top = map_stack(slot)?;
        used[slot] = true;
        Some((slot, top))
    })
}

/// Maps the stack of `slot`, on zeroed frames, and says where its top is.
fn map_stack(slot: usize) -> Option<u64> {
    let base = KERNEL_STACKS + slot as u64 * STACK_SLOT_PAGES * PAGE;
    for p in 1..=KERNEL_STACK_PAGES {
        let frame = alloc_frame()?;
        unsafe { core::ptr::write_bytes(virt(frame), 0, PAGE as usize) };
        map(root(), base + p * PAGE, frame, WRITABLE | NO_EXECUTE);
    }
    Some(base + (1 + KERNEL_STACK_PAGES) * PAGE)
}

/// Mejora 13: the top of stack `which` (of `CPU_STACKS`) of CPU `cpu`, made now, as a kernel
/// stack is (zeroed, with its guard page); `None` when memory is out.
pub fn alloc_cpu_stack(cpu: usize, which: usize) -> Option<u64> {
    assert!(cpu < crate::smp::MAX_CPUS && which < CPU_STACKS, "no slot for stack {which} of cpu {cpu}");
    without_interrupts(|| map_stack(MAX_STACKS + cpu * CPU_STACKS + which))
}

pub fn free_kernel_stack(slot: usize) {
    without_interrupts(|| {
        let base = KERNEL_STACKS + slot as u64 * STACK_SLOT_PAGES * PAGE;
        for p in 1..=KERNEL_STACK_PAGES {
            if let Some(frame) = unmap(root(), base + p * PAGE) {
                // Mejora 13: freed once no other CPU can still reach it through its TLB (tlb.rs).
                crate::tlb::kernel_stack_gone(frame);
            }
        }
        // Now, and not at the end of the entry: a kernel thread that reaps is in none, and what
        // it counts (the boot tests' free frames) is then as it should be.
        if crate::tlb::owed() {
            crate::tlb::finish();
        }
        unsafe { (*STACK_USED.get())[slot] = false };
    })
}

/// The kernel stack whose guard page `addr` is in, if it is in one.
pub fn stack_guard_of(addr: u64) -> Option<usize> {
    let region = STACK_SLOT_PAGES * PAGE;
    if !(KERNEL_STACKS..KERNEL_STACKS + MAX_STACKS as u64 * region).contains(&addr) {
        return None;
    }
    let offset = addr - KERNEL_STACKS;
    (offset % region < PAGE).then_some((offset / region) as usize)
}
