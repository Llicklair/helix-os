//! The local APIC: the timer that lets the kernel take the CPU back from a thread that
//! never gives it up. The old PIC is set aside: remapped, so that its spurious interrupts
//! land on known vectors (39, 47), and masked.

use crate::arch::{outb, rdmsr};
use crate::memory;
use crate::trap::{SPURIOUS, TIMER};

const APIC_BASE_MSR: u32 = 0x1b;
const EOI: usize = 0xb0;
const SPURIOUS_VECTOR: usize = 0xf0;
const LVT_TIMER: usize = 0x320;
const TIMER_INITIAL: usize = 0x380;
const TIMER_DIVIDE: usize = 0x3e0;

/// Counts of the APIC timer between interrupts, divided by 16. QEMU counts at 1 GHz, so
/// this is a tick about every 0.5 ms; a real machine counts at its own bus speed.
const TIMER_COUNT: u32 = 0x8000;

fn register(offset: usize) -> *mut u32 {
    let base = rdmsr(APIC_BASE_MSR) & 0xffff_f000;
    unsafe { memory::virt(base).add(offset) as *mut u32 }
}

fn write(offset: usize, value: u32) {
    unsafe { register(offset).write_volatile(value) }
}

pub fn init() {
    // The PIC: vectors 32-47, then every line masked.
    for (port, value) in
        [(0x20, 0x11), (0xa0, 0x11), (0x21, 0x20), (0xa1, 0x28), (0x21, 4), (0xa1, 2), (0x21, 1), (0xa1, 1)]
    {
        outb(port, value);
    }
    outb(0x21, 0xff);
    outb(0xa1, 0xff);
    // The APIC on, its spurious interrupts on their own vector, and a periodic timer.
    write(SPURIOUS_VECTOR, 0x100 | SPURIOUS as u32);
    write(TIMER_DIVIDE, 0x3);
    write(LVT_TIMER, TIMER as u32 | 1 << 17);
    write(TIMER_INITIAL, TIMER_COUNT);
}

#[unsafe(link_section = ".text.hot")]
pub fn end_of_interrupt() {
    write(EOI, 0);
}
