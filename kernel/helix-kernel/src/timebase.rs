//! The kernel's time base on any PC (mejora 14): how fast the local APIC's timer and the TSC
//! count, measured once at boot against the PIT, whose rate every PC has (1 193 182 Hz). QEMU
//! counts the APIC timer at 1 GHz; this PC counts it at its own crystal's rate. Nothing is
//! taken for granted: the tick (NS_PER_TICK, about 0.5 ms) is that many APIC counts here.
//! (clock.rs is another thing: the clock put in time by the network, ampliacion.md S2.)
//!
//! And the PC's own clock, the RTC of the CMOS, read in seconds: what P1 measures the kernel's
//! minute against.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{cycles as rdtsc, inb, outb};

/// The PIT's input clock, in Hz.
const PIT_HZ: u64 = 1_193_182;
/// One measure: 50 ms of the PIT (59 659 of its counts).
const PIT_COUNTS: u64 = PIT_HZ / 20;

/// What the measure found, in counts a second (0 before it).
static APIC_HZ: AtomicU64 = AtomicU64::new(0);
static TSC_HZ: AtomicU64 = AtomicU64::new(0);

/// What one boot's measure found.
pub struct Measured {
    pub apic_hz: u64,
    pub tsc_hz: u64,
    /// The three measures, in APIC counts each, to say how far apart they were.
    pub spread: u64,
}

/// Measures the APIC timer (counting down from `start` by `read_current`, divided by 16) and
/// the TSC over 50 ms of the PIT's channel 2, three times; the smallest of each. With
/// interrupts off, before the APIC timer runs. None if the PIT never counted (some PCs gate
/// its clock off).
pub fn measure(start: impl Fn(), read_current: impl Fn() -> u32) -> Option<Measured> {
    let mut apic = [0u64; 3];
    let mut tsc = [0u64; 3];
    for i in 0..3 {
        // Channel 2 by its gate (port 61h, bit 0), the speaker off (bit 1); mode 0, binary.
        outb(0x61, inb(0x61) & !0x03);
        outb(0x43, 0xb0);
        outb(0x42, PIT_COUNTS as u8);
        outb(0x42, (PIT_COUNTS >> 8) as u8);
        start();
        let t0 = rdtsc();
        outb(0x61, (inb(0x61) & !0x02) | 0x01);
        // OUT2 (port 61h, bit 5) goes high at the end of the count: wait for it, but not for
        // more than about a second of a TSC that counts at no more than 10 GHz.
        while inb(0x61) & 0x20 == 0 {
            if rdtsc() - t0 > 10_000_000_000 {
                return None;
            }
        }
        let t1 = rdtsc();
        let counted = u32::MAX - read_current();
        outb(0x61, inb(0x61) & !0x01);
        apic[i] = counted as u64 * 16;
        tsc[i] = t1 - t0;
    }
    let apic_counts = *apic.iter().min().unwrap();
    let measured = Measured {
        apic_hz: apic_counts * PIT_HZ / PIT_COUNTS,
        tsc_hz: tsc.iter().min().unwrap() * PIT_HZ / PIT_COUNTS,
        spread: apic.iter().max().unwrap() - apic_counts,
    };
    APIC_HZ.store(measured.apic_hz, Ordering::Relaxed);
    TSC_HZ.store(measured.tsc_hz, Ordering::Relaxed);
    Some(measured)
}

/// What the measure found: the APIC timer's and the TSC's counts a second (0 before it).
pub fn rates() -> (u64, u64) {
    (APIC_HZ.load(Ordering::Relaxed), TSC_HZ.load(Ordering::Relaxed))
}

fn cmos(register: u8) -> u8 {
    outb(0x70, register);
    inb(0x71)
}

/// The RTC's time of day, in seconds since midnight, read when it is not updating, twice the
/// same (the MC146818's way).
pub fn rtc_seconds() -> u64 {
    let read = || {
        while cmos(0x0a) & 0x80 != 0 {
            core::hint::spin_loop();
        }
        (cmos(0x00), cmos(0x02), cmos(0x04))
    };
    let mut now = read();
    loop {
        let again = read();
        if again == now {
            break;
        }
        now = again;
    }
    let binary = cmos(0x0b) & 0x04 != 0;
    let twelve = cmos(0x0b) & 0x02 == 0;
    let value = |v: u8| if binary { v as u64 } else { (v >> 4) as u64 * 10 + (v & 0xf) as u64 };
    let (seconds, minutes) = (value(now.0), value(now.1));
    // A 12-hour clock says PM in the hour's top bit.
    let pm = twelve && now.2 & 0x80 != 0;
    let hours = value(now.2 & 0x7f) % if twelve { 12 } else { 24 } + if pm { 12 } else { 0 };
    hours * 3600 + minutes * 60 + seconds
}
