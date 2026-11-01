//! Interrupts and exceptions. Every vector enters through one path (`trap_common`): it
//! saves the registers as a `TrapFrame` on the current stack, calls `trap_entry`, and
//! resumes whatever frame that returns. Returning another thread's frame is how the
//! scheduler switches threads (sched.rs).

use core::mem::size_of;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{self, Global};
use crate::{apic, gdt, sched};

pub const TIMER: u64 = 32;
pub const SPURIOUS: u64 = 255;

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

core::arch::global_asm!(
    ".global trap_common",
    "trap_common:",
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
);

/// One stub per vector: the vectors where the CPU pushes no error code get a 0 instead, so
/// that every frame looks the same. Then a table of the stubs' addresses, in `VECTORS` order.
macro_rules! stubs {
    ($(($vector:literal, $error:literal)),* $(,)?) => {
        core::arch::global_asm!(concat!(
            $(
                "trap_stub_", stringify!($vector), ":\n",
                ".if ", stringify!($error), " == 0\n push 0\n.endif\n",
                "push ", stringify!($vector), "\n",
                "jmp trap_common\n",
            )*
            ".section .rodata\n.balign 8\n.global trap_stubs\ntrap_stubs:\n",
            $( ".quad trap_stub_", stringify!($vector), "\n", )*
            ".section .text\n",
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
    (255, 0), // the local APIC's spurious interrupt
);

unsafe extern "C" {
    static trap_stubs: [u64; VECTORS.len()];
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
            ist: if vector == 8 { 1 } else { 0 }, // double fault: its own stack
            attributes: 0x8e,                     // present, ring 0, interrupt gate (interrupts off on entry)
            offset_mid: (at >> 16) as u16,
            offset_high: (at >> 32) as u32,
            _zero: 0,
        };
    }
    let pointer = Pointer { limit: (size_of::<[Gate; 256]>() - 1) as u16, base: IDT.get() as u64 };
    unsafe { core::arch::asm!("lidt [{}]", in(reg) &pointer, options(nostack)) };
}

pub static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);
pub static TICKS: AtomicU64 = AtomicU64::new(0);

const NAMES: [&str; 32] = [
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
extern "sysv64" fn trap_entry(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &*frame };
    match f.vector {
        3 => {
            BREAKPOINTS.fetch_add(1, Ordering::Relaxed);
            frame
        }
        TIMER => {
            TICKS.fetch_add(1, Ordering::Relaxed);
            apic::end_of_interrupt();
            sched::tick(frame)
        }
        39 | 47 | SPURIOUS => frame, // spurious: nothing happened, and no end of interrupt
        v => {
            // Nothing else is expected yet: say exactly what happened and stop.
            let name = NAMES.get(v as usize).copied().unwrap_or("interrupt");
            let at = if v == 14 { arch::cr2() } else { 0 };
            panic!("unexpected {name} (vector {v}, error {:#x}) at rip {:#x}, address {at:#x}", f.error, f.rip);
        }
    }
}
