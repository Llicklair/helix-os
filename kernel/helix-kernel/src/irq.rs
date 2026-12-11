//! D3 (docs/ampliacion.md): the devices' interrupts, MSI and MSI-X, for their drivers in ring 3.
//!
//! Device `n` of the PCI list has vector FIRST + n (the first COUNT devices: the rest poll, as
//! before). Its driver asks for it (`enable`, the IRQ_ENABLE call): the kernel turns the device's
//! MSI-X on, or writes its MSI, aimed at the boot CPU (pci.rs). With MSI-X, the driver writes its
//! table's entry itself, in the BAR it maps: the kernel gives it the message's address and data.
//! An interrupt (`fired`) marks its device and wakes its driver if it waits (`wait`, IRQ_WAIT).
//!
//! A driver waits with a deadline, one tick at most: an interrupt that never comes (a device
//! without them, one set wrong) costs it a tick per look, not its device. So nothing depends on
//! an interrupt coming: they only spare the driver its spinning (yield_now) between looks.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::trap::{TICKS, TrapFrame};
use crate::{apic, pci, sched, smp};

/// The devices' vectors: 0x50 to 0x7f, between the CPUs' own (0x40 to 0x42) and the kernel
/// threads' YIELD (0x81).
pub const FIRST: u64 = 0x50;
pub const COUNT: usize = 48;

static PENDING: [AtomicBool; COUNT] = [const { AtomicBool::new(false) }; COUNT];
/// The thread that waits for device `n`'s interrupt, plus one (0: none).
static WAITER: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];
/// How many came, each device's.
static FIRED: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];

/// Whether `vector` is a device's.
pub fn is_device(vector: u64) -> bool {
    (FIRST..FIRST + COUNT as u64).contains(&vector)
}

/// Device `n`'s interrupt came: it is marked, and its driver runs again if it waits.
pub fn fired(vector: u64) {
    apic::end_of_interrupt();
    let i = (vector - FIRST) as usize;
    PENDING[i].store(true, Ordering::Release);
    FIRED[i].fetch_add(1, Ordering::Relaxed);
    let waiter = WAITER[i].swap(0, Ordering::AcqRel);
    if waiter != 0 {
        sched::wake_task(waiter - 1);
    }
}

/// IRQ_ENABLE for device `n`: its interrupts on, aimed at the boot CPU. What the driver needs, in
/// one word: the vector (bits 0 to 7), the boot CPU's APIC id (8 to 15), and how (16 to 17: 1
/// MSI-X, the driver writes its table's entry; 2 MSI, done). Negative: the device has none, or
/// no vector is left for it.
pub fn enable(n: u16) -> i64 {
    if n as usize >= COUNT {
        return -24; // no vector left: it polls
    }
    let vector = FIRST + n as u64;
    let apic_id = smp::cpu(0).apic_id as u64;
    let address = 0xfee0_0000 | ((apic_id as u32 & 0xff) << 12);
    PENDING[n as usize].store(false, Ordering::Release);
    let kind = match pci::enable_interrupts(n, address, vector as u16) {
        Some(pci::Interrupts::MsiX) => 1,
        Some(pci::Interrupts::Msi) => 2,
        None => return -19, // no MSI nor MSI-X: it polls
    };
    if let Some(d) = pci::get(n) {
        kprintln!(
            "HELIX-KERNEL: irq: {:04x}:{:04x} interrupts on vector {vector:#x}, by {}",
            d.vendor,
            d.device,
            if kind == 1 { "MSI-X" } else { "MSI" }
        );
    }
    (vector | (apic_id & 0xff) << 8 | kind << 16) as i64
}

/// IRQ_WAIT for device `n`, no later than tick `until`: 1 if its interrupt came since the last
/// look, 0 at the deadline. Meanwhile the driver waits; woken, the call runs again.
pub fn wait(n: u16, until: u64, frame: *mut TrapFrame) -> Result<i64, *mut TrapFrame> {
    let i = n as usize;
    if i >= COUNT {
        return Ok(-24);
    }
    if PENDING[i].swap(false, Ordering::AcqRel) {
        return Ok(1);
    }
    if TICKS.load(Ordering::Relaxed) >= until {
        return Ok(0);
    }
    let (id, _) = sched::current_task();
    WAITER[i].store(id + 1, Ordering::Release);
    // An interrupt between the look above and this: it is not lost (it is taken now, and the
    // driver does not wait).
    if PENDING[i].swap(false, Ordering::AcqRel) {
        WAITER[i].store(0, Ordering::Release);
        return Ok(1);
    }
    Err(sched::wait_until(until, frame))
}

/// How many interrupts device `n` has had.
pub fn count(n: u16) -> u64 {
    FIRED.get(n as usize).map_or(0, |c| c.load(Ordering::Relaxed))
}
