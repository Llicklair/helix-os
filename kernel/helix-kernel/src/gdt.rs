//! Segments and the task state: in 64-bit mode they only say which privilege level runs,
//! and which stacks the CPU switches to on an interrupt. Each CPU has its own GDT and task
//! state (mejora 13): loading a task state marks its descriptor busy, and the stacks are its own.

use core::arch::asm;
use core::mem::size_of;

use crate::arch::Global;
use crate::smp::MAX_CPUS;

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

const NO_STATE: TaskState =
    TaskState { _reserved0: 0, rsp: [0; 3], _reserved1: 0, ist: [0; 7], _reserved2: 0, _reserved3: 0, io_map: 0 };

/// The boot CPU's, as before mejora 13 (every interrupt from ring 3 reads it, every switch on
/// it writes it); the other CPUs' are filled when they start (`prepare`).
static TSS: Global<TaskState> = Global::new(TaskState { io_map: size_of::<TaskState>() as u16, ..NO_STATE });
static OTHER_TSS: Global<[TaskState; MAX_CPUS - 1]> = Global::new([NO_STATE; MAX_CPUS - 1]);

/// A double fault (interrupt stack 1) and an NMI (interrupt stack 2) have stacks of their
/// own: a double fault may come from a stack that is no longer usable, and an NMI may come
/// with a task's stack in place, just before sysretq. These are the boot CPU's, here because it
/// needs them before there are frames to hand out; the others get theirs from `smp`.
#[repr(align(16))]
struct Stack(#[allow(dead_code)] [u8; 16384]); // only its address is used
static DOUBLE_FAULT_STACK: Global<Stack> = Global::new(Stack([0; 16384]));
static NMI_STACK: Global<Stack> = Global::new(Stack([0; 16384]));

/// Null, kernel code and data, user data and code (the order `sysret` expects), and the
/// task state, which takes two entries.
type Table = [u64; 7];
const TABLE: Table =
    [0, 0x00af_9a00_0000_ffff, 0x00cf_9200_0000_ffff, 0x00cf_f200_0000_ffff, 0x00af_fa00_0000_ffff, 0, 0];
static GDT: Global<Table> = Global::new(TABLE);
static OTHER_GDT: Global<[Table; MAX_CPUS - 1]> = Global::new([[0; 7]; MAX_CPUS - 1]);

#[inline(always)]
fn task_state(cpu: usize) -> *mut TaskState {
    if cpu == 0 { TSS.get() } else { unsafe { &raw mut (*OTHER_TSS.get())[cpu - 1] } }
}

fn gdt(cpu: usize) -> *mut Table {
    if cpu == 0 { GDT.get() } else { unsafe { &raw mut (*OTHER_GDT.get())[cpu - 1] } }
}

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// The stack CPU `cpu` switches to when an interrupt comes while ring 3 runs on it: the kernel
/// stack of the task it runs.
#[inline(always)]
pub fn set_kernel_stack(cpu: usize, top: u64) {
    unsafe { (*task_state(cpu)).rsp[0] = top };
}

/// The boot CPU's GDT and task state, on the boot CPU.
pub fn init() {
    let double_fault = DOUBLE_FAULT_STACK.get() as u64 + size_of::<Stack>() as u64;
    let nmi = NMI_STACK.get() as u64 + size_of::<Stack>() as u64;
    prepare(0, double_fault, nmi);
    load(0);
}

/// Fills CPU `cpu`'s task state (the tops of its interrupt stacks) and its GDT, with the
/// descriptor of that task state. On any CPU, before `cpu` loads them (`load`).
pub fn prepare(cpu: usize, double_fault_stack: u64, nmi_stack: u64) {
    unsafe {
        let tss = task_state(cpu);
        (*tss).io_map = size_of::<TaskState>() as u16;
        (*tss).ist[0] = double_fault_stack;
        (*tss).ist[1] = nmi_stack;
        let base = tss as u64;
        let limit = size_of::<TaskState>() as u64 - 1;
        let gdt = &mut *gdt(cpu);
        *gdt = TABLE;
        // An available 64-bit task state, present.
        gdt[5] = (limit & 0xffff)
            | (base & 0xff_ffff) << 16
            | 0x89 << 40
            | (limit >> 16 & 0xf) << 48
            | (base >> 24 & 0xff) << 56;
        gdt[6] = base >> 32;
    }
}

/// Where CPU `cpu`'s GDT is (smp.rs checks that each CPU runs on its own).
pub fn table(cpu: usize) -> u64 {
    gdt(cpu) as u64
}

/// Loads CPU `cpu`'s GDT and task state on the CPU that calls it, and its segments.
pub fn load(cpu: usize) {
    unsafe {
        let pointer = Pointer { limit: (size_of::<Table>() - 1) as u16, base: table(cpu) };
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
