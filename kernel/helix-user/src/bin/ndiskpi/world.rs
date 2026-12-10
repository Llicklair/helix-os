//! What ndiskpi keeps for the driver: the IRQL it thinks it is at, the DPCs and work items it
//! queued, the memory it was given, and the card. One thread: nothing here is ever touched by two
//! at once, as nothing in a Windows driver runs here but when ndiskpi calls it.

use alloc::alloc::{Layout, alloc_zeroed, dealloc};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use helix_user::{CONTIGUOUS, dma_with, exit, write};

/// The card: the kernel gives it in slot 1.
pub const DEVICE: u64 = 1;
/// Where the DMA memory the driver asks for goes, one run after another.
const DMA_AT: u64 = 0x6000_0000;
/// And where its registers are mapped, a BAR after another.
pub const MMIO_AT: u64 = 0x5000_0000;
pub const PAGE: u64 = 4096;

/// A DPC the driver queued: its KDPC, run with its two arguments.
pub struct Dpc {
    pub kdpc: u64,
}

/// A work item the driver queued (NdisQueueIoWorkItem): its routine and context.
pub struct Work {
    pub item: u64,
    pub routine: u64,
    pub context: u64,
}

pub struct State {
    /// The IRQL the driver raised itself to (KfRaiseIrql, spin locks): only told back to it.
    pub irql: u8,
    pub dpcs: VecDeque<Dpc>,
    pub works: VecDeque<Work>,
    /// What NdisAllocateMemory... gave: its address and layout, to free it with no length.
    pub blocks: BTreeMap<u64, Layout>,
    /// The DMA memory given: its address, length and physical address (one run each).
    pub dma: BTreeMap<u64, (u64, u64)>,
    pub dma_next: u64,
    /// The BARs mapped: their number, physical address, where they are mapped, and length.
    pub bars: Vec<(u8, u64, u64, u64)>,
    pub mmio_next: u64,
    /// The card's configuration space, as the kernel gave it.
    pub config: [u8; 256],
}

struct Cell(UnsafeCell<Option<State>>);
unsafe impl Sync for Cell {}
static STATE: Cell = Cell(UnsafeCell::new(None));

pub fn state() -> &'static mut State {
    let s = unsafe { &mut *STATE.0.get() };
    s.get_or_insert_with(|| State {
        irql: 0,
        dpcs: VecDeque::new(),
        works: VecDeque::new(),
        blocks: BTreeMap::new(),
        dma: BTreeMap::new(),
        dma_next: DMA_AT,
        bars: Vec::new(),
        mmio_next: MMIO_AT,
        config: [0; 256],
    })
}

pub fn say(text: &str) {
    write(&format!("ndiskpi: {text}"));
}

pub fn fail(why: &str) -> ! {
    say(why);
    exit(1)
}

pub fn r8(at: u64) -> u8 {
    unsafe { core::ptr::read_volatile(at as *const u8) }
}
pub fn r16(at: u64) -> u16 {
    unsafe { core::ptr::read_volatile(at as *const u16) }
}
pub fn r32(at: u64) -> u32 {
    unsafe { core::ptr::read_volatile(at as *const u32) }
}
pub fn r64(at: u64) -> u64 {
    unsafe { core::ptr::read_volatile(at as *const u64) }
}
pub fn w8(at: u64, v: u8) {
    unsafe { core::ptr::write_volatile(at as *mut u8, v) }
}
pub fn w16(at: u64, v: u16) {
    unsafe { core::ptr::write_volatile(at as *mut u16, v) }
}
pub fn w32(at: u64, v: u32) {
    unsafe { core::ptr::write_volatile(at as *mut u32, v) }
}
pub fn w64(at: u64, v: u64) {
    unsafe { core::ptr::write_volatile(at as *mut u64, v) }
}
pub fn zero(at: u64, len: u64) {
    unsafe { core::ptr::write_bytes(at as *mut u8, 0, len as usize) }
}

/// Zeroed memory of ndiskpi's heap, kept until `free`: what a driver's pool allocations are.
pub fn allocate(len: u64, align: u64) -> u64 {
    let layout = Layout::from_size_align(len.max(1) as usize, align.max(16) as usize).unwrap();
    let at = unsafe { alloc_zeroed(layout) } as u64;
    if at != 0 {
        state().blocks.insert(at, layout);
    }
    at
}

pub fn free(at: u64) {
    if let Some(layout) = state().blocks.remove(&at) {
        unsafe { dealloc(at as *mut u8, layout) };
    }
}

/// `len` bytes the card can reach, in one run of frames below 4 GiB: their address here and the
/// card's (physical) one. Never given back: the card could still be using them.
pub fn dma(len: u64) -> Option<(u64, u64)> {
    let s = state();
    let pages = len.div_ceil(PAGE).max(1);
    let at = s.dma_next;
    let mut phys = alloc::vec![0u64; pages as usize];
    if dma_with(DEVICE, at, CONTIGUOUS, &mut phys) < 0 {
        return None;
    }
    s.dma_next += (pages + 1) * PAGE; // a page left between runs
    s.dma.insert(at, (pages * PAGE, phys[0]));
    Some((at, phys[0]))
}

/// The physical address of `at`, if it is in DMA memory.
pub fn physical(at: u64) -> Option<u64> {
    let (&start, &(len, phys)) = state().dma.range(..=at).next_back()?;
    (at < start + len).then(|| phys + (at - start))
}

/// A UTF-16 string the driver gave (NUL-ended) as ASCII.
pub fn wide(at: u64) -> alloc::string::String {
    let mut s = alloc::string::String::new();
    if at == 0 {
        return s;
    }
    for i in 0..256 {
        let c = r16(at + i * 2);
        if c == 0 {
            break;
        }
        s.push(if c < 0x80 { c as u8 as char } else { '?' });
    }
    s
}

/// A UNICODE_STRING as ASCII.
pub fn unicode(at: u64) -> alloc::string::String {
    if at == 0 {
        return alloc::string::String::new();
    }
    let len = r16(at) as u64 / 2;
    let buffer = r64(at + 8);
    (0..len).map(|i| r16(buffer + i * 2)).map(|c| if c < 0x80 { c as u8 as char } else { '?' }).collect()
}
