//! The kernel heap: a fixed region of fresh frames, and a first-fit allocator over a free
//! list kept in address order, so that neighbouring free blocks merge back.
//!
//! Every block is a multiple of 16 bytes and 16-aligned, so carving one never leaves a
//! piece too small to track: what is freed is exactly what was taken, and `free_bytes`
//! comes back to where it was when everything is freed (hito N1.5).

use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

use crate::arch::{Global, without_interrupts};
use crate::memory::{self, NO_EXECUTE, PAGE, WRITABLE};

pub const HEAP_BASE: u64 = 0xffff_c000_0000_0000;
/// 64 MiB since N14.3 (docs/nucleo.md): with the desktop up, the first boot's learning in 16 MiB
/// left none for a block of 256 KiB, and the kernel stopped. Its frames are taken at boot.
pub const HEAP_SIZE: u64 = 64 << 20;
const UNIT: usize = 16;

struct Block {
    size: usize,
    next: *mut Block,
}

struct Heap {
    head: *mut Block,
    free_bytes: usize,
}

static HEAP: Global<Heap> = Global::new(Heap { head: null_mut(), free_bytes: 0 });

pub fn init() {
    let root = memory::root();
    for p in 0..HEAP_SIZE / PAGE {
        let frame = memory::alloc_frame().expect("out of memory for the heap");
        memory::map(root, HEAP_BASE + p * PAGE, frame, WRITABLE | NO_EXECUTE);
    }
    let heap = unsafe { &mut *HEAP.get() };
    let block = HEAP_BASE as *mut Block;
    unsafe { block.write(Block { size: HEAP_SIZE as usize, next: null_mut() }) };
    heap.head = block;
    heap.free_bytes = HEAP_SIZE as usize;
}

pub fn free_bytes() -> usize {
    without_interrupts(|| unsafe { (*HEAP.get()).free_bytes })
}

fn round(layout: &Layout) -> (usize, usize) {
    (layout.size().max(1).next_multiple_of(UNIT), layout.align().max(UNIT))
}

impl Heap {
    unsafe fn alloc(&mut self, layout: Layout) -> *mut u8 {
        let (size, align) = round(&layout);
        let mut prev: *mut Block = null_mut();
        let mut cur = self.head;
        while !cur.is_null() {
            let start = cur as usize;
            let block = unsafe { &mut *cur };
            let at = start.next_multiple_of(align);
            let front = at - start; // a multiple of 16: 0, or a free block of its own
            if front + size <= block.size {
                let back = block.size - front - size;
                let next = block.next;
                // What stays free: the front piece (in this block's place) and the back piece.
                let after = if back > 0 {
                    let b = (at + size) as *mut Block;
                    unsafe { b.write(Block { size: back, next }) };
                    b
                } else {
                    next
                };
                if front > 0 {
                    block.size = front;
                    block.next = after;
                } else if prev.is_null() {
                    self.head = after;
                } else {
                    unsafe { (*prev).next = after };
                }
                self.free_bytes -= size;
                return at as *mut u8;
            }
            prev = cur;
            cur = block.next;
        }
        null_mut()
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, layout: Layout) {
        let (size, _) = round(&layout);
        let at = ptr as usize;
        let (base, end) = (HEAP_BASE as usize, (HEAP_BASE + HEAP_SIZE) as usize);
        assert!(at >= base && at + size <= end && at % UNIT == 0, "freeing {at:#x}, which the heap never gave");
        // Find its place in address order.
        let mut prev: *mut Block = null_mut();
        let mut cur = self.head;
        while !cur.is_null() && (cur as usize) < at {
            prev = cur;
            cur = unsafe { (*cur).next };
        }
        assert!(cur.is_null() || at + size <= cur as usize, "freeing {at:#x}, which overlaps free memory");
        if !prev.is_null() {
            assert!(prev as usize + unsafe { (*prev).size } <= at, "freeing {at:#x}, which overlaps free memory");
        }
        let block = at as *mut Block;
        unsafe { block.write(Block { size, next: cur }) };
        // Merge with the next free block, then with the previous one.
        if !cur.is_null() && at + size == cur as usize {
            unsafe {
                (*block).size += (*cur).size;
                (*block).next = (*cur).next;
            }
        }
        if !prev.is_null() && prev as usize + unsafe { (*prev).size } == at {
            unsafe {
                (*prev).size += (*block).size;
                (*prev).next = (*block).next;
            }
        } else if prev.is_null() {
            self.head = block;
        } else {
            unsafe { (*prev).next = block };
        }
        self.free_bytes += size;
    }
}

struct Allocator;

unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        without_interrupts(|| unsafe { (*HEAP.get()).alloc(layout) })
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        without_interrupts(|| unsafe { (*HEAP.get()).dealloc(ptr, layout) })
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
