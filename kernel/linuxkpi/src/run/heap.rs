//! linuxkpi's memory for its own structures (the driver's `net_device`, its `sk_buff`s): blocks
//! of a power of two from 16 bytes to a page, each size with its list of freed ones, carved from
//! pages the kernel gives (`memory`); bigger ones, whole pages, never given back. One thread.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;

use super::sys;

const AT: u64 = 0x1000_0000;
const GROW: u64 = 64; // pages at a time
const PAGE: u64 = 4096;

struct State {
    free: [u64; 9], // 16 << i, i in 0..9 (16 to 4096)
    next: u64,
    end: u64,
}

pub struct Heap(UnsafeCell<State>);
unsafe impl Sync for Heap {}

#[global_allocator]
static HEAP: Heap = Heap(UnsafeCell::new(State { free: [0; 9], next: AT, end: AT }));

fn class(layout: &Layout) -> Option<usize> {
    let size = layout.size().max(layout.align()).max(16).next_power_of_two();
    (size <= PAGE as usize).then(|| size.trailing_zeros() as usize - 4)
}

impl State {
    fn carve(&mut self, bytes: u64, align: u64) -> *mut u8 {
        let at = self.next.next_multiple_of(align);
        while at + bytes > self.end {
            if sys::memory(self.end, GROW) != 0 {
                return core::ptr::null_mut();
            }
            self.end += GROW * PAGE;
        }
        self.next = at + bytes;
        at as *mut u8
    }
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let s = unsafe { &mut *self.0.get() };
        match class(&layout) {
            Some(i) => {
                let head = s.free[i];
                if head != 0 {
                    s.free[i] = unsafe { *(head as *const u64) };
                    unsafe { core::ptr::write_bytes(head as *mut u8, 0, 16 << i) };
                    return head as *mut u8;
                }
                s.carve(16 << i, 16 << i)
            }
            None => s.carve((layout.size() as u64).next_multiple_of(PAGE), PAGE),
        }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        let s = unsafe { &mut *self.0.get() };
        if let Some(i) = class(&layout) {
            unsafe { *(at as *mut u64) = s.free[i] };
            s.free[i] = at as u64;
        }
    }
}
