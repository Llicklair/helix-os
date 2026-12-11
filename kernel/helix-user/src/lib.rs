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

pub mod heap;
/// D3: a device's interrupts, from its driver's side.
pub mod irq;
pub mod sha256;

/// How a block driver and whoever it serves talk (hito N5).
pub mod block {
    include!("../../block-protocol.rs");
}

/// The GUID Partition Table, read when a disk driver probes its disk (ampliacion.md, I1).
pub mod gpt {
    include!("../../gpt.rs");
}

/// How the kernel and the file server talk (hito N5).
pub mod files {
    include!("../../fs-protocol.rs");
}

/// How the network driver, the network stack's task and the kernel talk (hito N15).
pub mod net {
    include!("../../net-protocol.rs");
}

/// How an input driver and the kernel talk (hito N12; ampliacion.md, D5).
pub mod input {
    include!("../../input-protocol.rs");
}

/// How a USB stick's driver, its file server and the kernel talk (ampliacion.md, D8).
pub mod media {
    include!("../../media-protocol.rs");
}

/// How the sound driver and the kernel talk (ampliacion.md, D4).
pub mod sound {
    include!("../../sound-protocol.rs");
}

pub mod call {
    pub const WRITE: u64 = 0;
    pub const YIELD: u64 = 1;
    pub const TIME: u64 = 2;
    pub const EXIT: u64 = 3;
    pub const NOTHING: u64 = 4;
    pub const CHANNEL: u64 = 5;
    pub const SEND: u64 = 6;
    pub const RECEIVE: u64 = 7;
    pub const DEVICE_CONFIG: u64 = 8;
    pub const MAP_DEVICE: u64 = 9;
    pub const DMA: u64 = 10;
    pub const SHARE: u64 = 11;
    pub const UNMAP: u64 = 12;
    pub const MEMORY: u64 = 13;
    pub const SLEEP: u64 = 14;
    pub const PORT_IN: u64 = 15;
    pub const PORT_OUT: u64 = 16;
    pub const CODE: u64 = 17;
    pub const GS: u64 = 18;
    /// D3: a device's interrupts (irq.rs).
    pub const IRQ_ENABLE: u64 = 19;
    pub const IRQ_WAIT: u64 = 20;
}

/// What a capability lets its holder do with the channel.
pub mod rights {
    pub const SEND: u64 = 1;
    pub const RECEIVE: u64 = 2;
    pub const GRANT: u64 = 4;
    /// It names a device, for its driver: its registers and memory for its DMA.
    pub const DEVICE: u64 = 8;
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
    /// Pages shared with it: where they were mapped, and how many.
    pub pages: Option<(u64, u64)>,
}

/// Waits for a message on the channel in `slot` and puts it in `buffer`.
pub fn receive(slot: u64, buffer: &mut [u8]) -> Received {
    receive_with(slot, buffer, 0)
}

/// A message on the channel in `slot` if there is one now; `len` is `error::AGAIN` if not
/// (hito N15).
pub fn try_receive(slot: u64, buffer: &mut [u8]) -> Received {
    receive_with(slot, buffer, 1)
}

fn receive_with(slot: u64, buffer: &mut [u8], flags: u64) -> Received {
    let (len, cap, from, at, count): (i64, u64, u64, u64, u64);
    unsafe {
        asm!("syscall", inlateout("rax") call::RECEIVE as i64 => len, in("rdi") slot, in("rsi") buffer.as_mut_ptr(),
             inlateout("rdx") buffer.len() => cap, inlateout("r10") flags => from, lateout("r8") at, lateout("r9") count,
             out("rcx") _, out("r11") _, options(nostack));
    }
    Received {
        len,
        cap: (len >= 0 && cap != NONE).then_some(cap),
        from,
        pages: (len >= 0 && count > 0).then_some((at, count)),
    }
}

/// The configuration space of the device in `slot` (256 bytes); its length or an error.
pub fn device_config(slot: u64, out: &mut [u8; 256]) -> i64 {
    unsafe { syscall(call::DEVICE_CONFIG, slot, out.as_mut_ptr() as u64, 0) }
}

/// Maps the registers of BAR `bar` of the device in `slot` at `at`; their size or an error.
pub fn map_device(slot: u64, bar: u64, at: u64) -> i64 {
    unsafe { syscall(call::MAP_DEVICE, slot, bar, at) }
}

/// `phys.len()` fresh pages at `at` for the DMA of the device in `slot`, with their physical
/// addresses in `phys`; how many, or an error.
pub fn dma(slot: u64, at: u64, phys: &mut [u64]) -> i64 {
    dma_with(slot, at, 0, phys)
}

/// In `dma_with`'s flags: the pages are one run of frames, below 4 GiB (hito N16).
pub const CONTIGUOUS: u64 = 1 << 63;

/// As `dma`, with `flags` (CONTIGUOUS).
pub fn dma_with(slot: u64, at: u64, flags: u64, phys: &mut [u64]) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") call::DMA as i64 => r, in("rdi") slot, in("rsi") at,
             in("rdx") phys.len() as u64 | flags, in("r10") phys.as_mut_ptr(), out("rcx") _, out("r11") _,
             options(nostack));
    }
    r
}

/// Makes `pages` of the program's own pages at `at` code: run, never written again (hito N16; the
/// kernel refuses pages it borrowed, shared or received). 0 or an error.
pub fn code(at: u64, pages: u64) -> i64 {
    unsafe { syscall(call::CODE, at, pages, 0) }
}

/// Points the program's GS at `at` (hito N16: what a foreign driver's code reads there). 0 or an
/// error.
pub fn gs_base(at: u64) -> i64 {
    unsafe { syscall(call::GS, at, 0, 0) }
}

/// Sends `data` on the channel in `slot`, sharing `pages` of the program's own pages from
/// `at` with whoever receives it, to read, and to write too if `writable`.
pub fn share(slot: u64, data: &[u8], at: u64, pages: u64, writable: bool) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") call::SHARE as i64 => r, in("rdi") slot, in("rsi") data.as_ptr(),
             in("rdx") data.len(), in("r10") at, in("r8") pages, in("r9") writable as u64, out("rcx") _, out("r11") _,
             options(nostack));
    }
    r
}

/// `pages` fresh zeroed pages of the program's own at `at` (hito N9); 0 or an error.
pub fn memory(at: u64, pages: u64) -> i64 {
    unsafe { syscall(call::MEMORY, at, pages, 0) }
}

/// Sleeps until timer tick `tick` (hito N12: a driver that polls, between looks).
pub fn sleep_until(tick: u64) {
    unsafe { syscall(call::SLEEP, tick, 0, 0) };
}

/// A port of the legacy device in `slot` (ampliacion.md, D7: the i8042's 0x60 and 0x64): its
/// byte, or `error::NO_RIGHT`.
pub fn port_in(slot: u64, port: u16) -> i64 {
    unsafe { syscall(call::PORT_IN, slot, port as u64, 0) }
}

/// Writes `value` to a port of the legacy device in `slot`: 0, or `error::NO_RIGHT`.
pub fn port_out(slot: u64, port: u16, value: u8) -> i64 {
    unsafe { syscall(call::PORT_OUT, slot, port as u64, value as u64) }
}

/// Lets go of `pages` pages at `at`; how many were mapped.
pub fn unmap(at: u64, pages: u64) -> i64 {
    unsafe { syscall(call::UNMAP, at, pages, 0) }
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
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Where and why, written on the stack: a program that panics may have no heap left.
    struct Line {
        buf: [u8; 240],
        len: usize,
    }
    impl core::fmt::Write for Line {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let n = s.len().min(self.buf.len() - self.len);
            self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
            self.len += n;
            Ok(())
        }
    }
    let mut line = Line { buf: [0; 240], len: 0 };
    let _ = match info.location() {
        Some(at) => core::fmt::Write::write_fmt(
            &mut line,
            format_args!("panic at {}:{}: {}\n", at.file(), at.line(), info.message()),
        ),
        None => core::fmt::Write::write_str(&mut line, "panic\n"),
    };
    write(core::str::from_utf8(&line.buf[..line.len]).unwrap_or("panic\n"));
    exit(u64::MAX)
}
