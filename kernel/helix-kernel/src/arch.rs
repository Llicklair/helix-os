//! The few x86_64 instructions the kernel needs, each in one place.

use core::arch::asm;
use core::cell::UnsafeCell;

/// A kernel global. The kernel runs on one CPU for now, and whoever touches one does it
/// with interrupts off (`without_interrupts`) or before they are on.
pub struct Global<T>(UnsafeCell<T>);
unsafe impl<T> Sync for Global<T> {}
impl<T> Global<T> {
    pub const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }
    pub fn get(&self) -> *mut T {
        self.0.get()
    }
}

pub fn outb(port: u16, value: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) }
}

pub fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags)) }
    value
}

pub fn outl(port: u16, value: u32) {
    unsafe { asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags)) }
}

pub fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) }
    (hi as u64) << 32 | lo as u64
}

pub fn wrmsr(msr: u32, value: u64) {
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32,
             options(nostack, preserves_flags))
    }
}

pub fn cr0() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr0", out(reg) value, options(nomem, nostack, preserves_flags)) }
    value
}

/// Unsafe: the bits of CR0 change how the CPU runs everything.
pub unsafe fn set_cr0(value: u64) {
    unsafe { asm!("mov cr0, {}", in(reg) value, options(nostack, preserves_flags)) }
}

pub fn cr3() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr3", out(reg) value, options(nomem, nostack, preserves_flags)) }
    value
}

pub fn cycles() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) }
    (hi as u64) << 32 | lo as u64
}

pub fn cr2() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) }
    value
}

/// Switches address space. Unsafe: the new tables must map the code, the stack and every
/// kernel global the CPU is about to touch.
pub unsafe fn set_cr3(root: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) }
}

pub fn invlpg(virt: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags)) }
}

pub fn interrupts_enabled() -> bool {
    let flags: u64;
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(nomem, preserves_flags)) }
    flags & (1 << 9) != 0
}

// `sti`, `cli`, `hlt` and `int3` are not `nomem`: an interrupt changes memory, so the
// compiler must neither move memory accesses across them nor keep a value read before them
// (a loop that waits with `hlt` for a counter would never read it again).
pub fn enable_interrupts() {
    unsafe { asm!("sti", options(nostack)) }
}

pub fn disable_interrupts() {
    unsafe { asm!("cli", options(nostack)) }
}

/// Runs `f` with interrupts off, and puts them back as they were.
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    let was = interrupts_enabled();
    disable_interrupts();
    let r = f();
    if was {
        enable_interrupts();
    }
    r
}

/// Waits for the next interrupt.
pub fn halt() {
    unsafe { asm!("hlt", options(nostack, preserves_flags)) }
}

pub fn breakpoint() {
    unsafe { asm!("int3", options(nostack)) }
}

/// Ends the machine under QEMU (its isa-debug-exit device, at port 0xf4): QEMU exits with
/// `code * 2 + 1`. On a real machine the port means nothing, and it just halts.
pub fn exit(code: u32) -> ! {
    outl(0xf4, code);
    loop {
        disable_interrupts();
        halt();
    }
}
pub const EXIT_PASS: u32 = 0x10;
pub const EXIT_FAIL: u32 = 0x11;
