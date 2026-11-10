//! The local APIC: the timer that lets the kernel take the CPU back from a thread that
//! never gives it up. The old PIC is set aside: remapped, so that its spurious interrupts
//! land on known vectors (39, 47), and masked. Mejora 13: each CPU's id, the interrupts that
//! start the other CPUs (INIT and start-up), each CPU's own timer, and the interrupts by which
//! one wakes another (trap::WAKE).

use crate::arch::{outb, rdmsr};
use crate::memory;
use crate::trap::{SPURIOUS, TIMER};

const APIC_BASE_MSR: u32 = 0x1b;
const ID: usize = 0x20;
const EOI: usize = 0xb0;
const SPURIOUS_VECTOR: usize = 0xf0;
const LVT_TIMER: usize = 0x320;
const TIMER_INITIAL: usize = 0x380;
const TIMER_CURRENT: usize = 0x390;
const TIMER_DIVIDE: usize = 0x3e0;
/// The interrupt command register: the destination's APIC id in the high half (bits 24 to 31),
/// and writing the low half sends.
const ICR_LOW: usize = 0x300;
const ICR_HIGH: usize = 0x310;
const ICR_PENDING: u32 = 1 << 12;
/// INIT, asserted: the CPU resets and waits for a start-up IPI.
const ICR_INIT: u32 = 0x4500;
/// Start-up, asserted: the CPU starts in real mode at the page the vector (bits 0 to 7) names.
const ICR_STARTUP: u32 = 0x4600;
/// An interrupt, asserted, with the vector in bits 0 to 7.
const ICR_FIXED: u32 = 0x4000;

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

fn read(offset: usize) -> u32 {
    unsafe { register(offset).read_volatile() }
}

/// The local APIC id of the CPU that asks.
pub fn id() -> u32 {
    read(ID) >> 24
}

/// Sends an interrupt between CPUs (`command`, the ICR's low half) to the CPU with local APIC id
/// `to`, and waits until the APIC has delivered it.
fn send(to: u32, command: u32) {
    while read(ICR_LOW) & ICR_PENDING != 0 {
        core::hint::spin_loop();
    }
    write(ICR_HIGH, to << 24);
    write(ICR_LOW, command);
    while read(ICR_LOW) & ICR_PENDING != 0 {
        core::hint::spin_loop();
    }
}

/// INIT to the CPU `to`: it resets and waits for a start-up IPI.
pub fn send_init(to: u32) {
    send(to, ICR_INIT);
}

/// A start-up IPI to the CPU `to`: it starts in real mode at physical `page << 12`.
pub fn send_startup(to: u32, page: u8) {
    send(to, ICR_STARTUP | page as u32);
}

/// An interrupt with `vector` to the CPU `to` (fixed delivery, asserted).
pub fn send_vector(to: u32, vector: u8) {
    send(to, ICR_FIXED | vector as u32);
}

/// Waits `periods` periods of this CPU's timer, busy (`wait`).
pub fn delay(periods: u32) {
    wait(periods, || false);
}

/// Waits, with interrupts off and before the scheduler runs, until `done` or `periods` periods of
/// this CPU's timer have gone by (one tick each: ~0.5 ms under QEMU, `TIMER_COUNT`), watching its
/// count go round; whether `done` came. A wait that misses a round (a slow poll) is only longer.
pub fn wait(periods: u32, done: impl Fn() -> bool) -> bool {
    let (mut seen, mut last) = (0, read(TIMER_CURRENT));
    loop {
        if done() {
            return true;
        }
        if seen >= periods {
            return false;
        }
        let now = read(TIMER_CURRENT);
        if now > last {
            seen += 1; // it reloaded: one more period
        }
        last = now;
        core::hint::spin_loop();
    }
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
    init_cpu();
}

/// The local APIC of the CPU that calls it on, its spurious interrupts on their own vector, and
/// a periodic timer: the boot CPU's in `init`, each other one's as it starts (mejora 13).
pub fn init_cpu() {
    write(SPURIOUS_VECTOR, 0x100 | SPURIOUS as u32);
    write(TIMER_DIVIDE, 0x3);
    write(LVT_TIMER, TIMER as u32 | 1 << 17);
    timer(true);
}

/// This CPU's timer on (from a whole period) or stopped. Mejora 13: another CPU stops its own
/// while it waits with nothing to run (a WAKE wakes it): under emulation every interrupt and its
/// end take the emulator's global lock, which the CPUs that do run need too.
pub fn timer(on: bool) {
    write(TIMER_INITIAL, if on { TIMER_COUNT } else { 0 });
}

#[unsafe(link_section = ".text.hot")]
pub fn end_of_interrupt() {
    write(EOI, 0);
}
