//! The local APIC: the timer that lets the kernel take the CPU back from a thread that
//! never gives it up. The old PIC is set aside: remapped, so that its spurious interrupts
//! land on known vectors (39, 47), and masked.
//!
//! Mejora 14: the timer's count is measured, not taken for granted (clock.rs): a tick is
//! NS_PER_TICK on any PC.

use crate::arch::{outb, rdmsr};
use crate::linux::NS_PER_TICK;
use crate::trap::{SPURIOUS, TIMER};
use crate::{clock, memory};

const APIC_BASE_MSR: u32 = 0x1b;
const EOI: usize = 0xb0;
const SPURIOUS_VECTOR: usize = 0xf0;
const LVT_TIMER: usize = 0x320;
const TIMER_INITIAL: usize = 0x380;
const TIMER_CURRENT: usize = 0x390;
const TIMER_DIVIDE: usize = 0x3e0;

/// Counts of the APIC timer between interrupts, divided by 16, when the PIT cannot say: QEMU's
/// (it counts at 1 GHz, so this is a tick every NS_PER_TICK).
const QEMU_TIMER_COUNT: u32 = 0x8000;

fn register(offset: usize) -> *mut u32 {
    let base = rdmsr(APIC_BASE_MSR) & 0xffff_f000;
    unsafe { memory::virt(base).add(offset) as *mut u32 }
}

fn write(offset: usize, value: u32) {
    unsafe { register(offset).write_volatile(value) }
}

fn read(offset: usize) -> u32 {
    unsafe { register(offset).read_volatile() }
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
    // How fast it counts here, against the PIT, with the timer masked and counting down once.
    let start = || {
        write(LVT_TIMER, 1 << 16);
        write(TIMER_INITIAL, u32::MAX);
    };
    let count = match clock::measure(start, || read(TIMER_CURRENT)) {
        Some(m) => {
            kprintln!(
                "HELIX-KERNEL: clock: against the PIT, the APIC timer counts {} times a second and the TSC {} (the three measures {} counts apart)",
                m.apic_hz,
                m.tsc_hz,
                m.spread
            );
            (m.apic_hz / 16 * NS_PER_TICK / 1_000_000_000) as u32
        }
        None => {
            kprintln!("HELIX-KERNEL: clock: the PIT did not count; the APIC timer is taken to count as QEMU's");
            QEMU_TIMER_COUNT
        }
    };
    write(LVT_TIMER, TIMER as u32 | 1 << 17);
    write(TIMER_INITIAL, count);
}

#[unsafe(link_section = ".text.hot")]
pub fn end_of_interrupt() {
    write(EOI, 0);
}
