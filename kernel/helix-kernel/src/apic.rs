//! The local APIC: the timer that lets the kernel take the CPU back from a thread that
//! never gives it up. The old PIC is set aside: remapped, so that its spurious interrupts
//! land on known vectors (39, 47), and masked. Mejora 13: each CPU's id, the interrupts that
//! start the other CPUs (INIT and start-up), each CPU's own timer, and the interrupts by which
//! one wakes another (trap::WAKE). For mejora 14's PC: in xAPIC mode (the memory window) or in
//! x2APIC mode (MSRs), whichever the firmware left.
//!
//! Mejora 14: the timer's count is measured, not taken for granted (timebase.rs): a tick is
//! NS_PER_TICK on any PC.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::{self, Global, cycles, outb, rdmsr, wrmsr};
use crate::linux::NS_PER_TICK;
use crate::trap::{SPURIOUS, TICKS, TIMER};
use crate::{memory, timebase};

pub const APIC_BASE_MSR: u32 = 0x1b;
/// IA32_APIC_BASE's EN (the local APIC on) and EXTD (in x2APIC mode). The kernel does not need
/// x2APIC mode, but a firmware may leave it on (mejora 14's PC): then the registers are MSRs
/// (0x800 + offset / 16) and the memory window is gone, so every access below goes by the mode.
const ENABLE: u64 = 1 << 11;
pub const X2APIC: u64 = 1 << 10;
const X2APIC_MSRS: u32 = 0x800;
const X2APIC_ICR: u32 = 0x830;
/// The mode of every CPU's local APIC: the boot CPU's, as the firmware left it (`learn_mode`) or
/// as the dev switch put it (`init`); each other CPU is put in the same as it starts
/// (`match_mode`).
static X2: AtomicBool = AtomicBool::new(false);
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

/// Counts of the APIC timer between interrupts, divided by 16, when the PIT cannot say: QEMU's
/// (it counts at 1 GHz, so this is a tick every NS_PER_TICK).
const QEMU_TIMER_COUNT: u32 = 0x8000;
/// Mejora 14: the counts of a tick on this machine, measured once by the boot CPU against the
/// PIT (`init`), for every CPU's timer and for `wait`.
static TIMER_COUNT: AtomicU32 = AtomicU32::new(QEMU_TIMER_COUNT);
/// Hito N13 (2026-11-14): the ticks follow the TSC. A timer interrupt that comes while the last
/// one is still pending, or while interrupts are off (a line to the serial port, under emulation,
/// is milliseconds), is lost, and a clock that counts interrupts falls behind: in the desktop's
/// boot with the trace, eight times. Linux keeps its time by its clocksource (the TSC) for this.
/// The TSC's cycles per tick are measured at boot against the APIC timer's own count (once that
/// count is known: mejora 14), and each of the boot CPU's timer interrupts sets the ticks to what
/// the TSC says has passed since tick 0.
static TSC_PER_TICK: AtomicU64 = AtomicU64::new(0);
static TSC_ZERO: AtomicU64 = AtomicU64::new(0);

/// The memory window's address: where the firmware left it, which is where QEMU and every PC
/// the kernel knows have it (the MADT says the same). Read once, by the boot CPU.
static WINDOW: Global<u64> = Global::new(0xfee0_0000);

/// Where register `offset` is in the APIC's memory window; `None` in x2APIC mode.
fn register(offset: usize) -> Option<*mut u32> {
    (!X2.load(Ordering::Relaxed)).then(|| unsafe { memory::virt(*WINDOW.get()).add(offset) as *mut u32 })
}

fn write(offset: usize, value: u32) {
    match register(offset) {
        Some(at) => unsafe { at.write_volatile(value) },
        None => wrmsr(X2APIC_MSRS + (offset >> 4) as u32, value as u64),
    }
}

fn read(offset: usize) -> u32 {
    match register(offset) {
        Some(at) => unsafe { at.read_volatile() },
        None => rdmsr(X2APIC_MSRS + (offset >> 4) as u32) as u32,
    }
}

/// On the boot CPU, before anything else of its APIC (smp::init): the mode the firmware left
/// it in, and where its window is; IA32_APIC_BASE as the firmware left it.
pub fn learn_mode() -> u64 {
    let base = rdmsr(APIC_BASE_MSR);
    X2.store(base & X2APIC != 0, Ordering::Relaxed);
    unsafe { *WINDOW.get() = base & 0x000f_ffff_ffff_f000 };
    base
}

/// On another CPU that just started, before anything else of its APIC: the boot CPU's mode. A
/// firmware puts every CPU in the same one, and INIT keeps it; this is for one that did not (and
/// for the dev switch). From xAPIC to x2APIC is one write; back, through off (the only way the
/// manual allows).
pub fn match_mode() {
    let base = rdmsr(APIC_BASE_MSR);
    let want = X2.load(Ordering::Relaxed);
    if (base & X2APIC != 0) == want {
        return;
    }
    if want {
        wrmsr(APIC_BASE_MSR, base | ENABLE | X2APIC);
    } else {
        wrmsr(APIC_BASE_MSR, base & !(ENABLE | X2APIC));
        wrmsr(APIC_BASE_MSR, (base & !X2APIC) | ENABLE);
    }
}

/// Whether the local APICs are in x2APIC mode.
pub fn x2apic() -> bool {
    X2.load(Ordering::Relaxed)
}

/// Whether this CPU can be put in x2APIC mode (CPUID 1, ECX bit 21).
pub fn can_x2apic() -> bool {
    arch::cpuid(1)[2] & 1 << 21 != 0
}

/// The local APIC id of the CPU that asks: in x2APIC mode the whole register is the id.
pub fn id() -> u32 {
    if x2apic() { read(ID) } else { read(ID) >> 24 }
}

/// Sends an interrupt between CPUs (`command`, the ICR's low half) to the CPU with local APIC id
/// `to`, and waits until the APIC has delivered it. In x2APIC mode it is one write of the 64-bit
/// ICR, with the 32-bit id in its high half, and there is nothing to wait for.
fn send(to: u32, command: u32) {
    if x2apic() {
        wrmsr(X2APIC_ICR, (to as u64) << 32 | command as u64);
        return;
    }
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
    // The dev switch (a boot file `x2apic`, kernel/m13.sh with X2APIC=1): the boot CPU put in
    // x2APIC mode, as mejora 14's firmware may leave it, to try that way under QEMU. The others
    // follow as they start (`match_mode`).
    if !x2apic() && crate::files::get("x2apic").is_some() {
        if can_x2apic() {
            wrmsr(APIC_BASE_MSR, rdmsr(APIC_BASE_MSR) | ENABLE | X2APIC);
            X2.store(true, Ordering::Relaxed);
            kprintln!("HELIX-KERNEL: apic: x2APIC mode, by the dev switch (boot file `x2apic`)");
        } else {
            kprintln!("HELIX-KERNEL: apic: the dev switch asks for x2APIC mode, and this CPU has none");
        }
    }
    // Mejora 14: how fast the timer counts here, against the PIT, on the boot CPU, with the timer
    // masked and counting down once; every CPU's tick is then NS_PER_TICK (timebase.rs).
    write(SPURIOUS_VECTOR, 0x100 | SPURIOUS as u32);
    write(TIMER_DIVIDE, 0x3);
    let start = || {
        write(LVT_TIMER, 1 << 16);
        write(TIMER_INITIAL, u32::MAX);
    };
    let count = match timebase::measure(start, || read(TIMER_CURRENT)) {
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
    TIMER_COUNT.store(count, Ordering::Relaxed);
    // Hito N13: the TSC against the timer, masked, once, from its highest count, for 16 ticks.
    write(LVT_TIMER, TIMER as u32 | 1 << 16);
    write(TIMER_INITIAL, u32::MAX);
    let (begin, c0) = (read(TIMER_CURRENT), cycles());
    let mut now = begin;
    while begin - now < 16 * count {
        now = read(TIMER_CURRENT);
    }
    let c1 = cycles();
    TSC_PER_TICK.store(((c1 - c0) * count as u64 / (begin - now) as u64).max(1), Ordering::Relaxed);
    // And the periodic timer, from tick 0.
    init_cpu();
    TSC_ZERO.store(cycles(), Ordering::Relaxed);
}

/// A timer interrupt of the boot CPU (the only one that counts time): the ticks become what the
/// TSC says has passed since tick 0, and at least one more than they were (a clock that counts
/// the interrupts, if the measure was off). Hito N13.
#[inline(never)]
pub fn tick() {
    let was = TICKS.load(Ordering::Relaxed);
    let per = TSC_PER_TICK.load(Ordering::Relaxed);
    let due = if per == 0 { 0 } else { cycles().wrapping_sub(TSC_ZERO.load(Ordering::Relaxed)) / per };
    TICKS.store(due.max(was + 1), Ordering::Relaxed);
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
    write(TIMER_INITIAL, if on { TIMER_COUNT.load(Ordering::Relaxed) } else { 0 });
}

#[unsafe(link_section = ".text.hot")]
pub fn end_of_interrupt() {
    write(EOI, 0);
}
