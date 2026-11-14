//! The local APIC: the timer that lets the kernel take the CPU back from a thread that
//! never gives it up. The old PIC is set aside: remapped, so that its spurious interrupts
//! land on known vectors (39, 47), and masked.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{cycles, outb, rdmsr};
use crate::memory;
use crate::trap::{SPURIOUS, TICKS, TIMER};

const APIC_BASE_MSR: u32 = 0x1b;
const EOI: usize = 0xb0;
const SPURIOUS_VECTOR: usize = 0xf0;
const LVT_TIMER: usize = 0x320;
const TIMER_INITIAL: usize = 0x380;
const TIMER_CURRENT: usize = 0x390;
const TIMER_DIVIDE: usize = 0x3e0;

/// Hito N13 (2026-11-14): the ticks follow the TSC. A timer interrupt that comes while the last
/// one is still pending, or while interrupts are off (a line to the serial port, under emulation,
/// is milliseconds), is lost, and a clock that counts interrupts falls behind: in the desktop's
/// boot with the trace, eight times. Linux keeps its time by its clocksource (the TSC) for this.
/// The TSC's cycles per tick are measured at boot against the APIC timer's own count, and each
/// interrupt sets the ticks to what the TSC says has passed since tick 0.
static TSC_PER_TICK: AtomicU64 = AtomicU64::new(0);
static TSC_ZERO: AtomicU64 = AtomicU64::new(0);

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
    // The APIC on, its spurious interrupts on their own vector.
    write(SPURIOUS_VECTOR, 0x100 | SPURIOUS as u32);
    write(TIMER_DIVIDE, 0x3);
    // The TSC against the timer: the timer masked, once, from its highest count, for 16 ticks.
    write(LVT_TIMER, TIMER as u32 | 1 << 16);
    write(TIMER_INITIAL, u32::MAX);
    let (start, c0) = (read(TIMER_CURRENT), cycles());
    let mut now = start;
    while start - now < 16 * TIMER_COUNT {
        now = read(TIMER_CURRENT);
    }
    let c1 = cycles();
    TSC_PER_TICK.store(((c1 - c0) * TIMER_COUNT as u64 / (start - now) as u64).max(1), Ordering::Relaxed);
    // And the periodic timer, from tick 0.
    write(LVT_TIMER, TIMER as u32 | 1 << 17);
    write(TIMER_INITIAL, TIMER_COUNT);
    TSC_ZERO.store(cycles(), Ordering::Relaxed);
}

fn read(offset: usize) -> u32 {
    unsafe { register(offset).read_volatile() }
}

/// A timer interrupt: the ticks become what the TSC says has passed since tick 0, and at least one
/// more than they were (a clock that counts the interrupts, if the measure was off).
#[inline(never)]
pub fn tick() {
    let was = TICKS.load(Ordering::Relaxed);
    let per = TSC_PER_TICK.load(Ordering::Relaxed);
    let due = if per == 0 { 0 } else { cycles().wrapping_sub(TSC_ZERO.load(Ordering::Relaxed)) / per };
    TICKS.store(due.max(was + 1), Ordering::Relaxed);
}

#[unsafe(link_section = ".text.hot")]
pub fn end_of_interrupt() {
    write(EOI, 0);
}
