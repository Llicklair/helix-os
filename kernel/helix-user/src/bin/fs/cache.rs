//! Mejora 11 (docs/nucleo.md): a cache of the disk's blocks, in this server's own memory. Each
//! trip to the disk costs about a million cycles under emulation, and opening a file took three
//! (one per folder of its path): what was read once is kept here, and read from here again.
//!
//! 2048 blocks of 4 KiB (8 MiB), in fixed memory from the start (it never grows), in sets of 4
//! by block number: in each set, the block used longest ago goes first. Only this server writes
//! the disk, so the cache knows every change: what is written goes in it once the disk has it.
//! When something goes wrong (a write fails, the driver starts again) it is emptied, and the
//! disk is what counts again.

use core::cell::UnsafeCell;

/// Blocks the cache holds at most.
pub const BLOCKS: usize = 2048;
const WAYS: usize = 4;
const SETS: usize = BLOCKS / WAYS;
const BLOCK: usize = 4096;
/// An entry that holds nothing.
const NONE: u64 = u64::MAX;

/// What each entry holds (its block, or NONE), and when it was last used.
struct Entries {
    block: [u64; BLOCKS],
    used: [u64; BLOCKS],
    clock: u64,
}

/// What the cache says of itself (CACHE): blocks found and not found, blocks put in it, times
/// it was emptied, and requests asked of the driver.
#[derive(Clone, Copy, Default)]
pub struct Counts {
    pub hits: u64,
    pub misses: u64,
    pub stored: u64,
    pub emptied: u64,
    pub asks: u64,
}

struct Cell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for Cell<T> {}

#[repr(C, align(4096))]
struct Data([[u8; BLOCK]; BLOCKS]);

// Zeros, so that it costs nothing in the program's file: the loader gives the pages.
static DATA: Cell<Data> = Cell(UnsafeCell::new(Data([[0; BLOCK]; BLOCKS])));
static ENTRIES: Cell<Entries> = Cell(UnsafeCell::new(Entries { block: [NONE; BLOCKS], used: [0; BLOCKS], clock: 0 }));
static COUNTS: Cell<Counts> = Cell(UnsafeCell::new(Counts { hits: 0, misses: 0, stored: 0, emptied: 0, asks: 0 }));

// One thread only, as every Hélix task: the statics are this server's alone.
fn entries() -> &'static mut Entries {
    unsafe { &mut *ENTRIES.0.get() }
}

fn data(i: usize) -> &'static mut [u8; BLOCK] {
    unsafe { &mut (*DATA.0.get()).0[i] }
}

fn counts() -> &'static mut Counts {
    unsafe { &mut *COUNTS.0.get() }
}

/// The entry that holds `block`, if one does.
fn find(block: u64) -> Option<usize> {
    let set = (block % SETS as u64) as usize * WAYS;
    let e = entries();
    (set..set + WAYS).find(|&i| e.block[i] == block)
}

fn touch(i: usize) {
    let e = entries();
    e.clock += 1;
    e.used[i] = e.clock;
}

/// Blocks [first, first + count) into `window`, one after another, if the cache has every one
/// of them; otherwise nothing is copied, and false.
pub fn read(first: u64, count: u64, window: &mut [u8]) -> bool {
    let mut at = [0usize; 64];
    if count as usize > at.len() {
        counts().misses += count;
        return false;
    }
    for k in 0..count {
        match find(first + k) {
            Some(i) => at[k as usize] = i,
            None => {
                counts().misses += count;
                return false;
            }
        }
    }
    for k in 0..count as usize {
        let i = at[k];
        window[k * BLOCK..(k + 1) * BLOCK].copy_from_slice(&data(i)[..]);
        touch(i);
    }
    counts().hits += count;
    true
}

/// Block `block`, if the cache has it, to read from it in place.
pub fn block(block: u64) -> Option<&'static [u8; BLOCK]> {
    // One it does not have is counted where it is read from the disk (`read`).
    let i = find(block)?;
    touch(i);
    counts().hits += 1;
    Some(data(i))
}

/// Blocks [first, first + count), as the disk has them now (they are in `window`, one after
/// another), into the cache: in place of the old ones, or of what each set used longest ago.
pub fn store(first: u64, count: u64, window: &[u8]) {
    for k in 0..count {
        let block = first + k;
        let i = find(block).unwrap_or_else(|| {
            let set = (block % SETS as u64) as usize * WAYS;
            let e = entries();
            (set..set + WAYS).min_by_key(|&i| if e.block[i] == NONE { 0 } else { e.used[i] }).unwrap()
        });
        let k = k as usize;
        data(i).copy_from_slice(&window[k * BLOCK..(k + 1) * BLOCK]);
        entries().block[i] = block;
        touch(i);
        counts().stored += 1;
    }
}

/// Nothing is kept any more: the disk is what counts.
pub fn empty() {
    let e = entries();
    e.block.fill(NONE);
    counts().emptied += 1;
}

/// One request more asked of the driver.
pub fn asked() {
    counts().asks += 1;
}

/// What the cache says (CACHE), as u64s: hits, misses, blocks stored, times emptied, requests
/// to the driver, blocks held now, and the most it holds.
pub fn report(out: &mut [u8]) -> usize {
    let c = *counts();
    let held = entries().block.iter().filter(|&&b| b != NONE).count() as u64;
    let values = [c.hits, c.misses, c.stored, c.emptied, c.asks, held, BLOCKS as u64];
    for (i, v) in values.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    values.len() * 8
}
