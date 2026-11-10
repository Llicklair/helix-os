//! The few x86_64 instructions the kernel needs, each in one place.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// A kernel global. Only one CPU at a time is inside the kernel (the big kernel lock, bkl.rs,
/// mejora 13), and whoever touches one does it with interrupts off (`without_interrupts`) or
/// before they are on.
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

pub fn inl(port: u16) -> u32 {
    let value: u32;
    unsafe { asm!("in eax, dx", in("dx") port, out("eax") value, options(nomem, nostack, preserves_flags)) }
    value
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

pub fn cr4() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr4", out(reg) value, options(nomem, nostack, preserves_flags)) }
    value
}

/// Unsafe: as for CR0.
pub unsafe fn set_cr4(value: u64) {
    unsafe { asm!("mov cr4, {}", in(reg) value, options(nostack, preserves_flags)) }
}

/// Floating point and SSE for tasks (hito N4): the x87 unit present and its errors as
/// exceptions (CR0 MP and NE, not EM), and SSE with its own exceptions (CR4 OSFXSR and
/// OSXMMEXCPT). The kernel itself is built without them, and never touches those
/// registers: they are the running task's (sched.rs keeps them for each).
pub fn enable_sse() {
    unsafe {
        set_cr0((cr0() & !(1 << 2) & !(1 << 3)) | 1 << 1 | 1 << 5);
        set_cr4(cr4() | 1 << 9 | 1 << 10);
    }
}

/// Saves the floating point and SSE registers into `area` (512 bytes, 16-byte aligned).
pub unsafe fn fxsave(area: *mut u8) {
    unsafe { asm!("fxsave64 [{}]", in(reg) area, options(nostack, preserves_flags)) }
}

/// Hito N13: whether the kernel keeps AVX's registers too (`enable_avx`).
static XSAVE: AtomicBool = AtomicBool::new(false);
/// What XSAVE keeps: x87, SSE and AVX (XCR0's bits 0 to 2).
const XSAVE_MASK: u32 = 7;

/// Hito N13: AVX, if the CPU has it (and XSAVE): the kernel says it keeps its registers
/// (CR4.OSXSAVE, and XCR0 with x87, SSE and AVX), as Linux does, so that a program that sees AVX
/// in CPUID can use it (libatomic does, without asking whether the system keeps it). Whether it
/// is on. Its registers go with XSAVE from then on (`save_registers`).
pub fn enable_avx() -> bool {
    let ecx = cpuid(1)[2];
    if ecx & (1 << 26) == 0 || ecx & (1 << 28) == 0 {
        return false;
    }
    unsafe {
        set_cr4(cr4() | 1 << 18);
        asm!("xsetbv", in("ecx") 0u32, in("eax") XSAVE_MASK, in("edx") 0u32, options(nostack, preserves_flags));
    }
    XSAVE.store(true, Ordering::Relaxed);
    true
}

/// Saves a thread's floating point, SSE and (with `enable_avx`) AVX registers into `area`
/// (REGISTERS bytes, 64-byte aligned): XSAVE, or FXSAVE (its first 512 bytes).
pub unsafe fn save_registers(area: *mut u8) {
    if XSAVE.load(Ordering::Relaxed) {
        unsafe {
            asm!("xsave64 [{}]", in(reg) area, in("eax") XSAVE_MASK, in("edx") 0u32, options(nostack, preserves_flags))
        }
    } else {
        unsafe { fxsave(area) }
    }
}

/// Loads them back from `area`.
pub unsafe fn restore_registers(area: *const u8) {
    if XSAVE.load(Ordering::Relaxed) {
        unsafe {
            asm!("xrstor64 [{}]", in(reg) area, in("eax") XSAVE_MASK, in("edx") 0u32, options(nostack, preserves_flags))
        }
    } else {
        unsafe { asm!("fxrstor64 [{}]", in(reg) area, options(nostack, preserves_flags)) }
    }
}

/// The bytes of a thread's registers as `save_registers` leaves them: XSAVE's legacy region
/// (FXSAVE's 512), its header (64) and AVX's upper halves (256), with room.
pub const REGISTERS: usize = 1024;

/// The base of the FS segment in ring 3: where a task's thread-local storage starts.
pub const FS_BASE: u32 = 0xc000_0100;
/// The base of the GS segment: in ring 3 the task's (hito N9: Wine keeps the Windows thread
/// block there), inside the kernel this CPU's own block (smp.rs, mejora 13).
pub const GS_BASE: u32 = 0xc000_0101;
/// The base `swapgs` swaps with GS's: inside the kernel, the task's own GS base, which goes
/// back into GS on the way to ring 3 (trap.rs).
pub const KERNEL_GS_BASE: u32 = 0xc000_0102;

/// The extended control register 0: which register states XSAVE keeps. Only with CR4.OSXSAVE.
pub fn xcr0() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("xgetbv", in("ecx") 0u32, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) }
    (hi as u64) << 32 | lo as u64
}

/// CPUID `leaf` (subleaf 0): eax, ebx, ecx, edx.
pub fn cpuid(leaf: u32) -> [u32; 4] {
    #[allow(unused_unsafe)]
    let r = unsafe { core::arch::x86_64::__cpuid_count(leaf, 0) };
    [r.eax, r.ebx, r.ecx, r.edx]
}

/// 64 random bits: from the CPU's generator (RDRAND) where it has one; otherwise from the
/// time stamp counter, mixed (not good randomness: said in docs/nucleo.md).
pub fn random() -> u64 {
    if cpuid(1)[2] & 1 << 30 != 0 {
        for _ in 0..10 {
            let (value, ok): (u64, u8);
            unsafe { asm!("rdrand {}", "setc {}", out(reg) value, out(reg_byte) ok, options(nomem, nostack)) };
            if ok != 0 {
                return value;
            }
        }
    }
    // splitmix64 of the cycle count.
    let mut z = cycles().wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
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

/// Runs `f` with interrupts off, and puts them back as they were. Always in line: it is on
/// the hot path (ipc::peek), where a call out costs a lookup under emulation.
#[inline(always)]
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
