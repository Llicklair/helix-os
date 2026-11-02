//! Segments and the task state: in 64-bit mode they only say which privilege level runs,
//! and which stacks the CPU switches to on an interrupt.

use core::arch::asm;
use core::mem::size_of;

use crate::arch::Global;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const USER_DS: u16 = 0x18 | 3;
pub const USER_CS: u16 = 0x20 | 3;
pub const TSS_SELECTOR: u16 = 0x28;

/// 104 bytes, as the CPU reads it.
#[repr(C, packed)]
struct TaskState {
    _reserved0: u32,
    rsp: [u64; 3],
    _reserved1: u64,
    ist: [u64; 7],
    _reserved2: u64,
    _reserved3: u16,
    io_map: u16,
}

static TSS: Global<TaskState> = Global::new(TaskState {
    _reserved0: 0,
    rsp: [0; 3],
    _reserved1: 0,
    ist: [0; 7],
    _reserved2: 0,
    _reserved3: 0,
    io_map: size_of::<TaskState>() as u16,
});

/// A double fault (interrupt stack 1) and an NMI (interrupt stack 2) have stacks of their
/// own: a double fault may come from a stack that is no longer usable, and an NMI may come
/// with a task's stack in place, just before sysretq.
#[repr(align(16))]
struct Stack(#[allow(dead_code)] [u8; 16384]); // only its address is used
static DOUBLE_FAULT_STACK: Global<Stack> = Global::new(Stack([0; 16384]));
static NMI_STACK: Global<Stack> = Global::new(Stack([0; 16384]));

/// Null, kernel code and data, user data and code (the order `sysret` expects), and the
/// task state, which takes two entries.
static GDT: Global<[u64; 7]> =
    Global::new([0, 0x00af_9a00_0000_ffff, 0x00cf_9200_0000_ffff, 0x00cf_f200_0000_ffff, 0x00af_fa00_0000_ffff, 0, 0]);

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// The stack the CPU switches to when an interrupt comes while ring 3 runs: the kernel
/// stack of the task that runs.
pub fn set_kernel_stack(top: u64) {
    unsafe { (*TSS.get()).rsp[0] = top };
}

pub fn init() {
    unsafe {
        let stack = DOUBLE_FAULT_STACK.get() as u64 + size_of::<Stack>() as u64;
        (*TSS.get()).ist[0] = stack;
        (*TSS.get()).ist[1] = NMI_STACK.get() as u64 + size_of::<Stack>() as u64;
        let base = TSS.get() as u64;
        let limit = size_of::<TaskState>() as u64 - 1;
        let gdt = &mut *GDT.get();
        // An available 64-bit task state, present.
        gdt[5] = (limit & 0xffff)
            | (base & 0xff_ffff) << 16
            | 0x89 << 40
            | (limit >> 16 & 0xf) << 48
            | (base >> 24 & 0xff) << 56;
        gdt[6] = base >> 32;
        let pointer = Pointer { limit: (size_of::<[u64; 7]>() - 1) as u16, base: GDT.get() as u64 };
        asm!(
            "lgdt [{pointer}]",
            // A far return is the way to load a new code segment.
            "push {cs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ds, {ds:x}",
            "mov es, {ds:x}",
            "mov ss, {ds:x}",
            "mov fs, {ds:x}",
            "mov gs, {ds:x}",
            "ltr {tss:x}",
            pointer = in(reg) &pointer,
            cs = const KERNEL_CS,
            tmp = out(reg) _,
            ds = in(reg) KERNEL_DS as u64,
            tss = in(reg) TSS_SELECTOR as u64,
        );
    }
}
