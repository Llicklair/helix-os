//! Memory for a Hélix program that needs it (hito N9: the file server's writable layer),
//! from the kernel's `memory` call, as a `GlobalAlloc`. A program that wants it says
//! `#[global_allocator] static HEAP: Heap = Heap::new(BASE);`.
//!
//! Small blocks (up to 2 KiB) come in classes of powers of two, carved from 64 KiB chunks
//! and kept on a free list per class once freed. Bigger ones are whole pages of their own,
//! given back with `unmap` when freed; their addresses are kept, so that a block of as many
//! pages takes them again, and the page tables under them serve again (a program that asks
//! for the same big blocks over and over stays the same size). One thread only, as every
//! Hélix task.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;

use crate::{memory, unmap};

const PAGE: u64 = 4096;
const CLASSES: usize = 8; // 16, 32, ..., 2048 bytes
const SMALLEST: usize = 16;
const CHUNK_PAGES: u64 = 16;
/// How many freed big blocks' addresses are kept.
const SPANS: usize = 64;

struct Inner {
    /// The next virtual address nothing has used.
    next: u64,
    /// Where the current chunk has room, and where it ends.
    chunk: u64,
    chunk_end: u64,
    /// Each class's free blocks, linked through their first word.
    free: [u64; CLASSES],
    /// Freed big blocks: (address, pages), 0 pages for none.
    spans: [(u64, u64); SPANS],
}

pub struct Heap(UnsafeCell<Inner>);

unsafe impl Sync for Heap {}

impl Heap {
    pub const fn new(base: u64) -> Self {
        Heap(UnsafeCell::new(Inner { next: base, chunk: 0, chunk_end: 0, free: [0; CLASSES], spans: [(0, 0); SPANS] }))
    }
}

/// The class of a block of `size` bytes aligned to `align`, if it is small.
fn class_of(size: usize, align: usize) -> Option<usize> {
    let need = size.max(align).max(SMALLEST).next_power_of_two();
    let class = need.trailing_zeros() as usize - SMALLEST.trailing_zeros() as usize;
    (class < CLASSES).then_some(class)
}

impl Inner {
    /// `pages` fresh pages, where a freed block of as many was or at a new virtual address
    /// (a page left unmapped after them).
    fn pages(&mut self, pages: u64) -> *mut u8 {
        if let Some(span) = self.spans.iter_mut().find(|s| s.1 == pages) {
            let at = span.0;
            if memory(at, pages) != 0 {
                return core::ptr::null_mut();
            }
            *span = (0, 0);
            return at as *mut u8;
        }
        let at = self.next;
        if memory(at, pages) != 0 {
            return core::ptr::null_mut();
        }
        self.next = at + (pages + 1) * PAGE;
        at as *mut u8
    }
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let h = unsafe { &mut *self.0.get() };
        let Some(class) = class_of(layout.size(), layout.align()) else {
            if layout.align() > PAGE as usize {
                return core::ptr::null_mut();
            }
            return h.pages((layout.size() as u64).div_ceil(PAGE).max(1));
        };
        if h.free[class] != 0 {
            let block = h.free[class];
            h.free[class] = unsafe { *(block as *const u64) };
            return block as *mut u8;
        }
        let size = (SMALLEST << class) as u64;
        // Blocks of a class are aligned to their size: chunks are page aligned, and a chunk
        // is carved from its start in steps of whatever size, each block at its own alignment.
        let mut at = h.chunk.next_multiple_of(size);
        if h.chunk == 0 || at + size > h.chunk_end {
            let chunk = h.pages(CHUNK_PAGES);
            if chunk.is_null() {
                return chunk;
            }
            h.chunk = chunk as u64;
            h.chunk_end = h.chunk + CHUNK_PAGES * PAGE;
            at = h.chunk;
        }
        h.chunk = at + size;
        at as *mut u8
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let h = unsafe { &mut *self.0.get() };
        match class_of(layout.size(), layout.align()) {
            Some(class) => {
                unsafe { *(ptr as *mut u64) = h.free[class] };
                h.free[class] = ptr as u64;
            }
            None => {
                let pages = (layout.size() as u64).div_ceil(PAGE).max(1);
                unmap(ptr as u64, pages);
                if let Some(span) = h.spans.iter_mut().find(|s| s.1 == 0) {
                    *span = (ptr as u64, pages);
                }
            }
        }
    }
}
