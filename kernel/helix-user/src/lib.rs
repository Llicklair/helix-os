//! What a Hélix user program can ask the kernel for (its system calls), and the little a
//! program needs to stand on its own: a panic handler and a way to print numbers.
//!
//! The calling convention: the number in rax, arguments in rdi, rsi, rdx, r10 and r8, the
//! result in rax (receive also gives rdx and r10). A negative result is an error (as the
//! numbers in `error`).
//!
//! Channels are named by the slot of a capability in the program's own table: slots 0, 1,
//! ... hold what it was started with, and the rest what it creates or receives.
#![no_std]

use core::arch::asm;

pub mod call {
    pub const WRITE: u64 = 0;
    pub const YIELD: u64 = 1;
    pub const TIME: u64 = 2;
    pub const EXIT: u64 = 3;
    pub const NOTHING: u64 = 4;
    pub const CHANNEL: u64 = 5;
    pub const SEND: u64 = 6;
    pub const RECEIVE: u64 = 7;
}

/// What a capability lets its holder do with the channel.
pub mod rights {
    pub const SEND: u64 = 1;
    pub const RECEIVE: u64 = 2;
    pub const GRANT: u64 = 4;
}

/// No capability (sending without granting one; receiving a message that brought none).
pub const NONE: u64 = u64::MAX;

pub mod error {
    /// The capability does not have the right for it.
    pub const NO_RIGHT: i64 = -1;
    /// No capability in that slot.
    pub const BAD_CAP: i64 = -9;
    /// The channel is full: try again.
    pub const AGAIN: i64 = -11;
    /// The law forbids it.
    pub const FORBIDDEN: i64 = -13;
    /// No room for another channel or capability.
    pub const NO_ROOM: i64 = -24;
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

/// A new channel; the slot of a capability for it with every right.
pub fn channel() -> i64 {
    unsafe { syscall(call::CHANNEL, 0, 0, 0) }
}

pub fn send(slot: u64, data: &[u8]) -> i64 {
    send_granting(slot, data, NONE, 0)
}

/// Sends `data` on the channel in `slot`, granting the capability in slot `give` with
/// `rights` (no more than it has; it needs the right to grant).
pub fn send_granting(slot: u64, data: &[u8], give: u64, rights: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") call::SEND as i64 => r, in("rdi") slot, in("rsi") data.as_ptr(),
             in("rdx") data.len(), in("r10") give, in("r8") rights, out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

pub struct Received {
    /// The message's length, or an error.
    pub len: i64,
    /// The slot of the capability that came with it.
    pub cap: Option<u64>,
    /// Who sent it.
    pub from: u64,
}

/// Waits for a message on the channel in `slot` and puts it in `buffer`.
pub fn receive(slot: u64, buffer: &mut [u8]) -> Received {
    let (len, cap, from): (i64, u64, u64);
    unsafe {
        asm!("syscall", inlateout("rax") call::RECEIVE as i64 => len, in("rdi") slot, in("rsi") buffer.as_mut_ptr(),
             inlateout("rdx") buffer.len() => cap, inlateout("r10") 0u64 => from, out("rcx") _, out("r11") _,
             options(nostack));
    }
    Received { len, cap: (len >= 0 && cap != NONE).then_some(cap), from }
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
