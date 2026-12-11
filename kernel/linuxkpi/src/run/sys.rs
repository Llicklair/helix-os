//! linuxkpi's calls to the kernel: Hélix's own system calls (docs/nucleo.md, N2 to N16), made
//! here and not taken from the rest of the system (lib.rs: the license).

use core::arch::asm;

const WRITE: u64 = 0;
const YIELD: u64 = 1;
const TIME: u64 = 2;
const EXIT: u64 = 3;
const DEVICE_CONFIG: u64 = 8;
const MAP_DEVICE: u64 = 9;
const DMA: u64 = 10;
const MEMORY: u64 = 13;
const SLEEP: u64 = 14;
const CODE: u64 = 17;
const GS: u64 = 18;
/// In `dma`'s count of pages: one run of frames, below 4 GiB (the kernel's pci::CONTIGUOUS).
pub const CONTIGUOUS: u64 = 1 << 63;
/// A timer tick of the kernel, in nanoseconds (its linux.rs).
pub const NS_PER_TICK: u64 = 524_288;

unsafe fn call(n: u64, a: u64, b: u64, c: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

unsafe fn call4(n: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

/// A line on the serial port (the kernel puts the task's name before it).
pub fn say(text: &str) {
    unsafe { call(WRITE, text.as_ptr() as u64, text.len() as u64, 0) };
}

pub fn time() -> u64 {
    unsafe { call(TIME, 0, 0, 0) as u64 }
}

pub fn yield_now() {
    unsafe { call(YIELD, 0, 0, 0) };
}

pub fn sleep_until(tick: u64) {
    unsafe { call(SLEEP, tick, 0, 0) };
}

pub fn exit(code: u64) -> ! {
    unsafe { call(EXIT, code, 0, 0) };
    loop {
        core::hint::spin_loop();
    }
}

pub fn memory(at: u64, pages: u64) -> i64 {
    unsafe { call(MEMORY, at, pages, 0) }
}

pub fn code(at: u64, pages: u64) -> i64 {
    unsafe { call(CODE, at, pages, 0) }
}

pub fn gs(at: u64) -> i64 {
    unsafe { call(GS, at, 0, 0) }
}

pub fn device_config(slot: u64, out: &mut [u8; 256]) -> i64 {
    unsafe { call(DEVICE_CONFIG, slot, out.as_mut_ptr() as u64, 0) }
}

pub fn map_device(slot: u64, bar: u64, at: u64) -> i64 {
    unsafe { call(MAP_DEVICE, slot, bar, at) }
}

/// `phys.len()` pages for the device's DMA at `at` (with CONTIGUOUS in `flags`, one run), their
/// physical addresses in `phys`.
pub fn dma(slot: u64, at: u64, flags: u64, phys: &mut [u64]) -> i64 {
    unsafe { call4(DMA, slot, at, phys.len() as u64 | flags, phys.as_mut_ptr() as u64) }
}

const SHARE: u64 = 11;
const RECEIVE: u64 = 7;
/// A full channel: try again (the kernel's error::AGAIN).
pub const AGAIN: i64 = -11;

/// Sends `data` on the channel in `slot`, sharing `pages` of the task's own pages from `at` with
/// whoever receives it, to read and to write if `writable`. 0, or an error.
pub fn share(slot: u64, data: &[u8], at: u64, pages: u64, writable: bool) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") SHARE as i64 => r, in("rdi") slot, in("rsi") data.as_ptr(), in("rdx") data.len(),
             in("r10") at, in("r8") pages, in("r9") writable as u64, out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

/// A message on the channel in `slot`, if one is there (it does not wait): its length, or an error.
pub fn try_receive(slot: u64, buffer: &mut [u8]) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") RECEIVE as i64 => r, in("rdi") slot, in("rsi") buffer.as_mut_ptr(),
             inlateout("rdx") buffer.len() => _, inlateout("r10") 1u64 => _, lateout("r8") _, lateout("r9") _,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}
