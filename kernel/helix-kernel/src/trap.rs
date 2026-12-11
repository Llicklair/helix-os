//! Interrupts and exceptions. Every vector enters through one path (`trap_common`): it
//! saves the registers as a `TrapFrame` on the current stack, calls `trap_entry`, and
//! resumes whatever frame that returns. Returning another thread's frame is how the
//! scheduler switches threads (sched.rs).
//!
//! Mejora 13: on every entry from ring 3 and before every way back to it, `swapgs`, so that
//! inside the kernel GS is this CPU's block (smp.rs); and every entry takes the big kernel lock,
//! which the way back to ring 3 lets go (bkl.rs).

use core::mem::size_of;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{self, Global};
use crate::{apic, bkl, gdt, sched, smp, syscall};

pub const TIMER: u64 = 32;
pub const SPURIOUS: u64 = 255;
/// Mejora 13: an interrupt from another CPU: look at what this one runs (it waited with nothing
/// to run and a thread may be ready, or its thread ended or was frozen meanwhile).
pub const WAKE: u64 = 0x40;
/// Mejora 13: another CPU powers the machine off, reboots it or halts it (power.rs): this one
/// stops where it is, for good, without the big kernel lock.
pub const STOP: u64 = 0x41;
/// Mejora 13, phase 3 (tlb.rs): another CPU changed the address space this one runs, and waits
/// until this one has flushed its TLB. Taken without the big kernel lock, which that one has.
pub const FLUSH: u64 = 0x42;
/// `int 0x81`: a kernel thread gives its turn up. Its gate is ring 0 only: from a task it
/// is a general protection fault.
pub const YIELD: u64 = 0x81;

/// The registers of an interrupted context, as `trap_common` leaves them (lowest address
/// first), then what the stub and the CPU pushed.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

// trap_common is ~190 bytes: aligned to 256, it never straddles two pages. Under emulation
// QEMU cannot chain straight from one page of code to another, so a straddling trap_common
// made every interrupt and system call dearer (hito N5: the empty call went from ~590 to
// ~730 cycles when the code before it shrank).
core::arch::global_asm!(
    ".pushsection .text.hot.0, \"ax\"",
    ".balign 256",
    ".global trap_common",
    "trap_common:",
    // From ring 3 (the CS the CPU pushed, above the vector and the error code): GS becomes this
    // CPU's block. syscall_entry has done it already, and comes in below.
    "test byte ptr [rsp + 24], 3",
    "jz 1f",
    "swapgs",
    "1:",
    ".global trap_common_swapped",
    "trap_common_swapped:",
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rdi, rsp",
    "cld",
    "call trap_entry",
    "mov rsp, rax",
    // On the stack of what it goes back to now. What is left to do is in one word (PerCpu::exit),
    // 0 on most ways out. If it switched (2): the stack of the thread it left can be freed from
    // now on (sched::bury), and the next address space goes into CR3 here, which flushes the
    // whole TLB even when it is the same space. Not before: until here the CPU ran on the old
    // thread's stack, and an entry for that stack taken after the switch outlived it; a new
    // thread's first frame written on the reused slot then landed in the old frame (phase 2's
    // first boot). The kernel reaches tasks' memory through its own walk of their tables
    // (syscall::copy_user), never through CR3, so nothing in between needs the next space. If
    // trap_entry said so (1), the big kernel lock goes (bkl.rs): only the CPU inside changes
    // the lock's count.
    "mov rax, gs:[24]",
    "test rax, rax",
    "jz 3f",
    "mov qword ptr gs:[24], 0",
    "test al, 2",
    "jz 5f",
    "mov qword ptr gs:[40], -1",
    "mov rcx, gs:[48]",
    "mov cr3, rcx",
    "5:",
    "test al, 1",
    "jz 3f",
    "inc dword ptr [rip + {now}]",
    "3:",
    // Back into a system call's frame (ring 3, vector 0x80) at a canonical address: the
    // short way, sysretq, which is what system calls are for. Anything else, iretq. The
    // address check matters: sysretq to a non-canonical address faults in ring 0, on the
    // task's own stack.
    "cmp qword ptr [rsp + 15*8], 0x80",
    "jne 2f",
    "mov rcx, [rsp + 17*8]",
    "shr rcx, 47",
    "jnz 2f",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "mov rcx, [rsp + 16]", // where the task goes on
    "mov r11, [rsp + 32]", // its flags
    "mov rsp, [rsp + 40]", // its stack
    "swapgs",              // the task's GS again
    "sysretq",
    "2:",
    "test byte ptr [rsp + 18*8], 3", // to ring 3: the task's GS again
    "jz 4f",
    "swapgs",
    "4:",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "add rsp, 16", // the vector and the error code
    "iretq",
    ".popsection",
    now = sym bkl::NOW,
);

/// One stub per vector: the vectors where the CPU pushes no error code get a 0 instead, so
/// that every frame looks the same. Then a table of the stubs' addresses, in `VECTORS` order.
macro_rules! stubs {
    ($(($vector:literal, $error:literal)),* $(,)?) => {
        core::arch::global_asm!(concat!(
            ".pushsection .text.hot.0, \"ax\"\n",
            $(
                "trap_stub_", stringify!($vector), ":\n",
                ".if ", stringify!($error), " == 0\n push 0\n.endif\n",
                "push ", stringify!($vector), "\n",
                "jmp trap_common\n",
            )*
            ".popsection\n",
            ".pushsection .rodata\n.balign 8\n.global trap_stubs\ntrap_stubs:\n",
            $( ".quad trap_stub_", stringify!($vector), "\n", )*
            ".popsection\n",
        ));
        const VECTORS: &[u8] = &[$($vector),*];
    };
}

stubs!(
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 1),
    (9, 0),
    (10, 1),
    (11, 1),
    (12, 1),
    (13, 1),
    (14, 1),
    (15, 0),
    (16, 0),
    (17, 1),
    (18, 0),
    (19, 0),
    (20, 0),
    (21, 1),
    (22, 0),
    (23, 0),
    (24, 0),
    (25, 0),
    (26, 0),
    (27, 0),
    (28, 0),
    (29, 1),
    (30, 1),
    (31, 0),
    (32, 0), // the local APIC timer
    (39, 0), // the old PIC's spurious interrupts (it is masked, but they can still come)
    (47, 0),
    (64, 0),  // WAKE: from another CPU (mejora 13)
    (65, 0),  // STOP: from another CPU, which powers off (mejora 13)
    (66, 0),  // FLUSH: from another CPU, which changed the address space (mejora 13)
    (129, 0), // YIELD: a kernel thread gives its turn up (sched::sleep)
    (255, 0), // the local APIC's spurious interrupt
);

/// D3 (irq.rs): one stub per device vector, 0x50 to 0x7f. In `.text`, not `.text.hot.0`: they
/// would push the system calls' way off its page (AGENTS.md), and a device's interrupt is rarer.
macro_rules! irq_stubs {
    ($($vector:literal),* $(,)?) => {
        core::arch::global_asm!(concat!(
            ".pushsection .text\n",
            $(
                "irq_stub_", stringify!($vector), ":\n",
                "push 0\n",
                "push ", stringify!($vector), "\n",
                "jmp trap_common\n",
            )*
            ".popsection\n",
            ".pushsection .rodata\n.balign 8\n.global irq_stubs\nirq_stubs:\n",
            $( ".quad irq_stub_", stringify!($vector), "\n", )*
            ".popsection\n",
        ));
        const IRQ_VECTORS: &[u8] = &[$($vector),*];
    };
}

irq_stubs!(
    80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106,
    107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127
);

unsafe extern "C" {
    static trap_stubs: [u64; VECTORS.len()];
    static irq_stubs: [u64; IRQ_VECTORS.len()];
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Gate {
    offset_low: u16,
    selector: u16,
    ist: u8,
    attributes: u8,
    offset_mid: u16,
    offset_high: u32,
    _zero: u32,
}

static IDT: Global<[Gate; 256]> = Global::new(
    [Gate { offset_low: 0, selector: 0, ist: 0, attributes: 0, offset_mid: 0, offset_high: 0, _zero: 0 }; 256],
);

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

pub fn init() {
    let idt = unsafe { &mut *IDT.get() };
    for (i, &vector) in VECTORS.iter().enumerate() {
        let at = unsafe { trap_stubs[i] };
        idt[vector as usize] = Gate {
            offset_low: at as u16,
            selector: gdt::KERNEL_CS,
            // A double fault and an NMI get stacks of their own: a double fault may come from
            // a stack that is no longer usable, and an NMI may come the instant before
            // sysretq, with the task's stack already in place.
            ist: match vector {
                8 => 1,
                2 => 2,
                _ => 0,
            },
            // Present, interrupt gate (interrupts off on entry), ring 0; but int3 may come from
            // ring 3, as on Linux: a program's breakpoint (GLib's G_BREAKPOINT after a fatal
            // message, WebKit's CRASH) is a #BP that ends it with SIGTRAP, not a #GP of the gate.
            attributes: if vector == 3 { 0xee } else { 0x8e },
            offset_mid: (at >> 16) as u16,
            offset_high: (at >> 32) as u32,
            _zero: 0,
        };
    }
    // D3: the devices' vectors, interrupt gates of ring 0, on the stack they come on.
    for (i, &vector) in IRQ_VECTORS.iter().enumerate() {
        let at = unsafe { irq_stubs[i] };
        idt[vector as usize] = Gate {
            offset_low: at as u16,
            selector: gdt::KERNEL_CS,
            ist: 0,
            attributes: 0x8e,
            offset_mid: (at >> 16) as u16,
            offset_high: (at >> 32) as u32,
            _zero: 0,
        };
    }
    load_idt();
}

/// Loads the IDT on the CPU that calls it: every CPU uses the same one (mejora 13).
pub fn load_idt() {
    let pointer = Pointer { limit: (size_of::<[Gate; 256]>() - 1) as u16, base: IDT.get() as u64 };
    unsafe { core::arch::asm!("lidt [{}]", in(reg) &pointer, options(nostack)) };
}

/// Where the IDT is (smp.rs checks that each CPU loaded it).
pub fn idt() -> u64 {
    IDT.get() as u64
}

pub static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);
#[unsafe(link_section = ".data.hot")]
pub static TICKS: AtomicU64 = AtomicU64::new(0);

// --- System calls ------------------------------------------------------------------------------

/// The vector `trap_entry` sees for a system call (no interrupt has it).
pub const SYSCALL: u64 = 0x80;

// `syscall` comes from ring 3 on the task's own stack, with interrupts off (FMASK): GS becomes
// this CPU's block, whose `kernel_rsp` is the running task's kernel stack (sched.rs keeps it up
// to date) and whose `user_rsp` keeps the task's stack pointer meanwhile (smp::PerCpu); onto
// that stack, then the same frame an interrupt from ring 3 would leave, so that the way back
// (iretq) and switching tasks are the same as for interrupts.
core::arch::global_asm!(
    ".pushsection .text.hot.0, \"ax\"",
    ".balign 64", // it is ~50 bytes: within one page, as trap_common
    ".global syscall_entry",
    "syscall_entry:",
    "swapgs",
    "mov gs:[16], rsp",
    "mov rsp, gs:[8]",
    "push {user_ds}",
    "push qword ptr gs:[16]",
    "push r11", // the task's flags
    "push {user_cs}",
    "push rcx", // where the task goes on
    "push 0",
    "push {vector}",
    "jmp trap_common_swapped",
    ".popsection",
    user_ds = const gdt::USER_DS,
    user_cs = const gdt::USER_CS,
    vector = const SYSCALL,
);

unsafe extern "C" {
    fn syscall_entry();
}

pub fn init_syscalls() {
    const EFER: u32 = 0xc000_0080;
    const STAR: u32 = 0xc000_0081;
    const LSTAR: u32 = 0xc000_0082;
    const FMASK: u32 = 0xc000_0084;
    arch::wrmsr(EFER, arch::rdmsr(EFER) | 1); // syscall on
    // Kernel code at 0x08 (data 0x10); for sysret, user data at 0x18 and code at 0x20.
    arch::wrmsr(STAR, 0x10 << 48 | (gdt::KERNEL_CS as u64) << 32);
    arch::wrmsr(LSTAR, syscall_entry as unsafe extern "C" fn() as usize as u64);
    // On entry: interrupts, the trap flag, the direction flag, IOPL, NT and AC off.
    arch::wrmsr(FMASK, 0x47700);
}

// --- Faults the kernel expects, in its own tests ------------------------------------------------

// Pairs (where a fault may happen, where to go on instead), from `.extable` (linker.ld).
unsafe extern "C" {
    static __extable_start: [u64; 0];
    static __extable_end: [u64; 0];
}

fn fixup(rip: u64) -> Option<u64> {
    let (start, end) = unsafe { (__extable_start.as_ptr(), __extable_end.as_ptr()) };
    let pairs = unsafe { core::slice::from_raw_parts(start, (end as usize - start as usize) / 8) };
    pairs.chunks(2).find(|p| p[0] == rip).map(|p| p[1])
}

/// Writes `value` at `at`, unless that faults: then says so, and nothing else happens.
#[inline(never)]
pub fn try_write(at: *mut u8, value: u8) -> bool {
    let failed: u64;
    unsafe {
        core::arch::asm!(
            "2:",
            "mov byte ptr [{at}], {value}",
            "xor {failed:e}, {failed:e}",
            "jmp 4f",
            "3:",
            "mov {failed:e}, 1",
            "4:",
            ".pushsection .extable, \"a\"",
            ".balign 8",
            ".quad 2b, 3b",
            ".popsection",
            at = in(reg) at,
            value = in(reg_byte) value,
            failed = out(reg) failed,
            options(nostack),
        )
    }
    failed == 0
}

/// A page of the kernel's data holding `ret`. Data must not run: calling it has to fault,
/// and `trap_entry` then does the `ret` itself (`EXEC_FAULTS` counts it).
#[unsafe(link_section = ".data")]
pub static EXEC_PROBE: [u8; 16] = [0xc3; 16];
pub static EXEC_FAULTS: AtomicU64 = AtomicU64::new(0);

// --- Interrupts and exceptions ------------------------------------------------------------------

pub const NAMES: [&str; 32] = [
    "divide error",
    "debug",
    "NMI",
    "breakpoint",
    "overflow",
    "bound range",
    "invalid opcode",
    "device not available",
    "double fault",
    "coprocessor segment",
    "invalid TSS",
    "segment not present",
    "stack fault",
    "general protection",
    "page fault",
    "reserved",
    "x87 floating point",
    "alignment check",
    "machine check",
    "SIMD floating point",
    "virtualization",
    "control protection",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "hypervisor injection",
    "VMM communication",
    "security",
    "reserved",
];

#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.hot.0")]
extern "sysv64" fn trap_entry(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let from_user = f.cs & 3 == 3;
    match f.vector {
        // Another CPU powers off, reboots or halts (power.rs): this one stops here.
        STOP => loop {
            arch::disable_interrupts();
            arch::halt();
        },
        // Before anything reads GS. An NMI, a machine check or a fault of the way back itself
        // (iretq's) can come in ring 0 after the swapgs to ring 3, with the task's GS: then GS
        // is not a kernel address, and becomes this CPU's block again (the kernel stops anyway).
        2 | 8 | 11 | 12 | 13 | 18 if !from_user && (arch::rdmsr(arch::GS_BASE) as i64) >= 0 => {
            unsafe { core::arch::asm!("swapgs", options(nostack, preserves_flags)) };
        }
        TIMER => {
            let cpu = smp::this();
            if cpu.index == 0 {
                apic::tick(); // only the boot CPU counts time, as the TSC says it (hito N13)
            }
            apic::end_of_interrupt();
            cpu.user_ticks += from_user as u64;
            // Another CPU with nothing to run waits for a WAKE, with its timer stopped (a tick
            // already on its way does nothing): only the boot CPU's ticks wake the threads that
            // sleep, and nothing runs here for the timer to take back.
            if cpu.current == smp::IDLE && cpu.index != 0 {
                return frame;
            }
        }
        WAKE => apic::end_of_interrupt(),
        // Another CPU, which has the lock, waits for this one to flush its TLB (tlb.rs): done,
        // and back to what it ran, without the lock.
        FLUSH => {
            smp::flush_if_asked();
            apic::end_of_interrupt();
            return frame;
        }
        _ => {}
    }
    bkl::enter();
    if f.vector == WAKE {
        // Woken, and with the lock: another WAKE may come from now on (smp::wake_one).
        smp::this().kicked = false;
    }
    sched::bury();
    let next = handle(frame, from_user);
    // Mejora 13, phase 3: a mapping that went or lost rights in this entry is flushed on every
    // other CPU that runs its address space before anything goes back to ring 3 (tlb.rs).
    if crate::tlb::owed() {
        crate::tlb::finish();
    }
    bkl::leave_for(next);
    next
}

/// What `trap_entry` does with the big kernel lock taken.
#[inline(always)]
fn handle(frame: *mut TrapFrame, from_user: bool) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    // Mejora 13: a task ended, frozen or stopped while it ran here (from another CPU, or by its
    // own call), or a Linux one once the person's console opened, makes no more calls and takes
    // no more faults: it leaves the CPU now. Looked at only when something said so
    // (PerCpu::leave), so that the usual entry costs one load.
    if from_user && smp::this().leave {
        if sched::must_leave() {
            // A call it was making is not made here: one that runs again (stopped and continued,
            // or moved to one of its own CPUs, S4) makes it then, as after a wait.
            if f.vector == SYSCALL {
                f.rip -= 2;
            }
            return sched::tick(frame);
        }
        smp::this().leave = false; // it went on again (thawed, continued) before this entry
    }
    match f.vector {
        TIMER | WAKE => sched::tick(frame),
        // D3: a device's interrupt: its driver, if it waits, runs as soon as it may.
        v if crate::irq::is_device(v) => {
            crate::irq::fired(v);
            sched::tick(frame)
        }
        // A Linux task's call goes straight to its personality: the way of a call stays on one
        // page of code (trap_common, trap_entry, linux::dispatch), which matters under emulation.
        SYSCALL if sched::current_personality() == sched::Personality::Linux => crate::linux::dispatch(frame),
        SYSCALL => syscall::dispatch(frame),
        39 | 47 | SPURIOUS => frame, // spurious: nothing happened, and no end of interrupt
        YIELD if !from_user => sched::tick(frame),
        // A Linux task's stack grows down on its own, and its anonymous memory gets its pages
        // when first touched, as on Linux.
        14 if from_user && crate::linux::fault(arch::cr2(), f.error) => frame,
        // A Linux task with a handler for the signal of its fault takes it (hito N9).
        0 | 6 | 13 | 14
            if from_user
                && sched::current_personality() == sched::Personality::Linux
                && crate::signals::fault(frame, f.vector, f.error, arch::cr2()) =>
        {
            frame
        }
        // A task that faults is stopped there, and the others go on.
        v if from_user => {
            #[cfg(feature = "trace")]
            crate::trace::fault(f, if v == 14 { arch::cr2() } else { 0 });
            sched::kill_current(v, f.error, f.rip, if v == 14 { arch::cr2() } else { 0 })
        }
        3 => {
            BREAKPOINTS.fetch_add(1, Ordering::Relaxed);
            frame
        }
        14 if f.rip == EXEC_PROBE.as_ptr() as u64 => {
            // The probe ran into NX: do its `ret` and go on.
            EXEC_FAULTS.fetch_add(1, Ordering::Relaxed);
            f.rip = unsafe { *(f.rsp as *const u64) };
            f.rsp += 8;
            frame
        }
        14 | 13 if fixup(f.rip).is_some() => {
            f.rip = fixup(f.rip).unwrap();
            frame
        }
        // A kernel stack ran into its guard page: the CPU could not even push the page
        // fault, so it is a double fault, on its own stack. A thread that may (a test) is
        // stopped; for any other it is a kernel bug.
        8 => match sched::kernel_stack_overflow(arch::cr2()) {
            Some(next) => next,
            None => unexpected(f),
        },
        _ => unexpected(f),
    }
}

/// A kernel bug: the kernel stops, and says what came where. Out of line, so that trap_entry and
/// what follows it stay on the first page of code (mejora 13 made the entry longer).
#[cold]
#[inline(never)]
fn unexpected(f: &TrapFrame) -> ! {
    let v = f.vector;
    if v == 8 {
        panic!("double fault at rip {:#x}, address {:#x}", f.rip, arch::cr2());
    }
    let name = NAMES.get(v as usize).copied().unwrap_or("interrupt");
    let at = if v == 14 { arch::cr2() } else { 0 };
    // In ring 0, which CPU and thread, and the five words at the faulting stack: for a fault of
    // iretq (trap_common's last instruction), the frame it was going back to.
    if f.cs & 3 == 0 {
        let c = smp::this();
        let words = if f.rsp >= 0xffff_8000_0000_0000 {
            unsafe { core::ptr::read_volatile(f.rsp as *const [u64; 5]) }
        } else {
            [0; 5]
        };
        kprintln!(
            "HELIX-KERNEL: on cpu {} (slot {}, leaving {}, root {:#x}, cr3 {:#x}); at rsp {:#x}: {:#x} {:#x} {:#x} {:#x} {:#x}; rax {:#x} rcx {:#x} r11 {:#x}",
            c.index,
            c.current,
            c.leaving as i64,
            c.root,
            arch::cr3(),
            f.rsp,
            words[0],
            words[1],
            words[2],
            words[3],
            words[4],
            f.rax,
            f.rcx,
            f.r11
        );
    }
    panic!("unexpected {name} (vector {v}, error {:#x}) at rip {:#x}, address {at:#x}", f.error, f.rip);
}
