//! Everything the kernel says, kept (mejora 14, P2): the bytes that go to the serial port, in
//! the order they went, in a buffer of the kernel's own. On a PC nobody is at the other end of
//! the serial port, so the stick's driver writes this onto the stick's third partition, and
//! the screen shows the report's lines from it (screen.rs).
//!
//! The driver (`xhci`) is lent its pages, read only (storage.rs): first a page that says how
//! many bytes are kept and whether the end has come (`end`), then the bytes.
//!
//! What does not fit is not kept, and counted: a whole normal boot says about 72 KiB.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::arch::Global;
use crate::{memory, screen};

const SIZE: usize = 2 << 20;
/// The pages lent: the header's, then the bytes'.
pub const PAGES: usize = 1 + SIZE / 4096;

/// The header page, as the driver reads it: how many bytes are kept, then 1 once the end has
/// come (all of it is to be saved now).
#[repr(C)]
struct Header {
    kept: u64,
    end: u64,
    _rest: [u64; 510],
}

#[repr(C, align(4096))]
struct Log {
    header: Header,
    bytes: [u8; SIZE],
}

static LOG: Global<Log> = Global::new(Log { header: Header { kept: 0, end: 0, _rest: [0; 510] }, bytes: [0; SIZE] });
/// Where the line being said starts.
static LINE: AtomicUsize = AtomicUsize::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// A piece of what the kernel says (serial.rs, with interrupts off): kept, and each whole line
/// handed to the screen.
pub fn keep(text: &str) {
    let log = unsafe { &mut *LOG.get() };
    let mut len = log.header.kept as usize;
    for &b in text.as_bytes() {
        if len == SIZE {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        log.bytes[len] = b;
        len += 1;
        if b == b'\n' {
            let line = LINE.load(Ordering::Relaxed);
            screen::said(&log.bytes[line..len - 1]);
            LINE.store(len, Ordering::Relaxed);
        }
    }
    // The count last, after its bytes: a reader of the pages never sees a byte not yet there.
    unsafe { (&raw mut log.header.kept).write_volatile(len as u64) };
}

/// Every whole line kept so far, in order, without its newline (the screen, once it is there).
pub fn lines(mut each: impl FnMut(&[u8])) {
    let log = unsafe { &*LOG.get() };
    for line in log.bytes[..LINE.load(Ordering::Relaxed)].split(|&b| b == b'\n') {
        each(line);
    }
}

/// How many bytes are kept, and how many did not fit.
pub fn kept() -> (u64, u64) {
    let log = unsafe { &*LOG.get() };
    (unsafe { (&raw const log.header.kept).read_volatile() }, DROPPED.load(Ordering::Relaxed))
}

/// The end: whoever saves the log saves all of it now.
pub fn end() {
    let log = unsafe { &mut *LOG.get() };
    unsafe { (&raw mut log.header.end).write_volatile(1) };
}

/// The log's frames, its header's first, to lend them (storage.rs).
pub fn frames() -> Vec<u64> {
    let base = LOG.get() as u64;
    (0..PAGES as u64).filter_map(|p| memory::translate(memory::root(), base + p * 4096)).collect()
}
