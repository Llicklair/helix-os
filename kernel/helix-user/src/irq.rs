//! D3 (docs/ampliacion.md): a device's interrupts, from its driver's side (the kernel's is
//! helix-kernel/src/irq.rs). The driver asks for them once (`Interrupts::enable`); with MSI-X it
//! writes its table's entry itself (`write_msix_entry`), where the capability says
//! (`msix_table`). Then it waits for its device with `Interrupts::wait`: for the interrupt, one
//! tick at most, so that one that never comes costs a tick, not the device; and, if the device
//! has none, giving its turn up, as every driver did before D3.

use crate::{call, map_device, syscall, time, yield_now};

/// What the kernel gave: a vector aimed at a CPU, by MSI-X or MSI; or nothing, and the driver
/// polls.
#[derive(Clone, Copy, Debug)]
pub struct Interrupts {
    slot: u64,
    vector: u8,
    apic: u8,
    kind: u8,
    /// The message is in place (MSI-X: entry 0 written; MSI: always): the device may be aimed at it.
    ready: bool,
    /// The driver set its device to send them (MSI-X: its entry written; virtio: its queue's
    /// vector taken): until then, `wait` polls.
    on: bool,
}

impl Interrupts {
    /// The device in `slot`'s interrupts, if the kernel and the device give them.
    pub fn enable(slot: u64) -> Interrupts {
        let r = unsafe { syscall(call::IRQ_ENABLE, slot, 0, 0) };
        if r < 0 {
            return Interrupts { slot, vector: 0, apic: 0, kind: 0, ready: false, on: false };
        }
        let kind = ((r >> 16) & 3) as u8;
        Interrupts { slot, vector: r as u8, apic: (r >> 8) as u8, kind, ready: kind == 2, on: false }
    }

    /// `enable`, and with MSI-X entry 0 of the device's table written, its BAR mapped where the
    /// drivers map BARs (`bar_at`) unless `mapped` says the driver has it already. A table that
    /// cannot be mapped (the kernel refuses a BAR that shares its page) is no reason to fail: then
    /// none, and the driver polls.
    pub fn with_entry_zero(slot: u64, config: &[u8; 256], mapped: impl Fn(usize) -> bool) -> Interrupts {
        let mut i = Interrupts::enable(slot);
        if i.kind == 1 {
            let table = msix_table(config).filter(|&(bar, _, _)| bar < 6).and_then(|(bar, offset, _)| {
                (mapped(bar) || map_device(slot, bar as u64, bar_at(bar)) > 0).then_some(bar_at(bar) + offset)
            });
            if let Some(table) = table {
                write_msix_entry(table, 0, i.message());
                i.ready = true;
            }
        }
        i
    }

    /// Whether the device may be aimed at the message now (MSI-X: entry 0; MSI: its own).
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// Whether the device sends them by MSI-X, whose entry the driver writes.
    pub fn msix(&self) -> bool {
        self.kind == 1
    }

    /// Whether the kernel set them up wholly (MSI).
    pub fn msi(&self) -> bool {
        self.kind == 2
    }

    /// The message an MSI-X entry carries: its address (the CPU's local APIC) and its data (the
    /// vector).
    pub fn message(&self) -> (u32, u32) {
        (0xfee0_0000 | (self.apic as u32) << 12, self.vector as u32)
    }

    /// The device sends them now (the driver set it up): `wait` waits for them.
    pub fn set_on(&mut self, on: bool) {
        self.on = on && self.ready;
    }

    pub fn on(&self) -> bool {
        self.on
    }

    /// Waits for the device's interrupt until tick `until`, at most; without interrupts, sleeps
    /// until then (a driver that looks every few ticks, as before D3).
    pub fn wait_until(&self, until: u64) {
        if self.on {
            unsafe { syscall(call::IRQ_WAIT, self.slot, until, 0) };
        } else {
            crate::sleep_until(until);
        }
    }

    /// Waits for the device: its interrupt, one tick at most; without interrupts, the turn given up.
    pub fn wait(&self) {
        if self.on {
            unsafe { syscall(call::IRQ_WAIT, self.slot, time() + 1, 0) };
        } else {
            yield_now();
        }
    }
}

/// Where the drivers map BAR `bar` of their device (helix-kernel's storage::driver_bar_at): 16 MiB
/// of addresses each, from 0x50_0000_0000.
pub fn bar_at(bar: usize) -> u64 {
    0x50_0000_0000 + bar as u64 * (16 << 20)
}

/// Where a device's MSI-X table is, from its configuration space (capability 0x11): its BAR, its
/// offset in it, and how many entries it has.
pub fn msix_table(config: &[u8; 256]) -> Option<(usize, u64, u16)> {
    if config[0x06] & 0x10 == 0 {
        return None;
    }
    let mut at = config[0x34] as usize & !3;
    for _ in 0..48 {
        if !(0x40..=248).contains(&at) {
            return None;
        }
        if config[at] == 0x11 {
            let control = u16::from_le_bytes([config[at + 2], config[at + 3]]);
            let table = u32::from_le_bytes(config[at + 4..at + 8].try_into().unwrap());
            return Some(((table & 7) as usize, (table & !7) as u64, (control & 0x7ff) + 1));
        }
        at = config[at + 1] as usize & !3;
    }
    None
}

/// Entry `i` of the MSI-X table mapped at `table`: the message written, then unmasked (PCI 3.0,
/// 6.8.2: address, upper address, data, vector control).
pub fn write_msix_entry(table: u64, i: usize, (address, data): (u32, u32)) {
    let entry = table + i as u64 * 16;
    unsafe {
        core::ptr::write_volatile(entry as *mut u32, address);
        core::ptr::write_volatile((entry + 4) as *mut u32, 0);
        core::ptr::write_volatile((entry + 8) as *mut u32, data);
        core::ptr::write_volatile((entry + 12) as *mut u32, 0);
    }
}
