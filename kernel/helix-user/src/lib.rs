//! What a Hélix user program can ask the kernel for (its system calls), and the little a
//! program needs to stand on its own: a panic handler and a way to print numbers.
//!
//! The calling convention: the number in rax, arguments in rdi, rsi and rdx, the result
//! in rax. A negative result is an error (as the numbers in `error`).
#![no_std]

use core::arch::asm;

pub mod call {
    pub const WRITE: u64 = 0;
    pub const YIELD: u64 = 1;
    pub const TIME: u64 = 2;
    pub const EXIT: u64 = 3;
    pub const NOTHING: u64 = 4;
}

pub mod error {
    /// The memory a call was given is not the program's to read.
    pub const FAULT: i64 = -14;
    /// An argument out of range.
    pub const INVALID: i64 = -22;
    /// No such call.
    pub const NO_CALL: i64 = -38;
}

/// The address of the page the kernel maps for the `owner` program only (hito N2.2).
pub const OWNER_PAGE: u64 = 0x10_0000_0000;

/// # Safety
/// The arguments must make sense for the call: the kernel checks them, but a program can
/// still hand it its own memory to overwrite.
pub unsafe fn syscall(n: u64, a: u64, b: u64, c: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

pub fn write(text: &str) -> i64 {
    unsafe { syscall(call::WRITE, text.as_ptr() as u64, text.len() as u64, 0) }
}

pub fn yield_now() {
    unsafe { syscall(call::YIELD, 0, 0, 0) };
}

/// Timer ticks since the kernel started.
pub fn time() -> u64 {
    unsafe { syscall(call::TIME, 0, 0, 0) as u64 }
}

/// The call that does nothing: what a system call costs, and nothing else.
pub fn nothing() -> i64 {
    unsafe { syscall(call::NOTHING, 0, 0, 0) }
}

pub fn exit(code: u64) -> ! {
    unsafe { syscall(call::EXIT, code, 0, 0) };
    loop {} // the kernel never comes back here
}

pub fn cycles() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    (hi as u64) << 32 | lo as u64
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    write("panic\n");
    exit(u64::MAX)
}
