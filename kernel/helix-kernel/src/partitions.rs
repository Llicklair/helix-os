//! ampliacion.md, I1: what a virtio-blk disk has on it, and the volumes of a disk with Hélix's
//! partitions. The kernel reads no disk format (docs/nucleo.md, "Qué entra en el anillo 0"): the
//! driver reads the disk's first sectors and its GPT in ring 3 (gpt.rs), and says what it found
//! (PROBED). Here the kernel only decides with that:
//! - a disk with a partition of Hélix's system type is the system's: the system volume is that
//!   partition, and the data volume, the first partition of Hélix's data type on the same disk.
//!   One driver serves both file servers, each in its own part, as the kernel tells it (LAYOUT),
//!   and tells again whenever the system's keeper starts it again;
//! - without one, as before (V1): the disk whole, and a second virtio-blk as the data volume, if it
//!   has helixfs on it and no GPT. Otherwise it is left, its driver running, for /dev/helix/disks
//!   (disks.rs).
//!
//! A child of storage.rs: it sees its insides.

use alloc::vec::Vec;

use super::{
    DATA, Disk, SYSTEM, block, channel, data_device, new_disk, new_disk_on, serve_volume, spawn_driver, volume,
};
use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, Cap, MESSAGE, Message, SEND};
use crate::{sched, trap};

pub use block::Probed as Probe;

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// How long the kernel waits for a driver to say what its disk has.
const PROBE_WAIT: u64 = 10 * SECOND;

/// A disk no volume took, its driver running (it served the whole disk to whoever asks, or waits
/// for a LAYOUT if it has Hélix's partitions), for /dev/helix/disks.
pub struct Spare {
    pub device: u16,
    pub to_driver: u16,
    pub from_driver: u16,
    pub reports: u16,
    pub driver: u64,
    pub probe: Probe,
}

/// What each disk's driver said it found, by its device.
static PROBES: Global<Vec<(u16, Probe)>> = Global::new(Vec::new());
static SPARES: Global<Vec<Spare>> = Global::new(Vec::new());
/// The system's disk, when it has partitions: whom its driver serves, how many, and the data
/// volume's answers channel (granted to the driver with the LAYOUT).
static LAYOUT: Global<Option<([block::Client; 2], usize, u16)>> = Global::new(None);
/// N19: whether the LAYOUT has the kernel as the driver's third client (a disk with two slots).
static KERNEL_CLIENT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// N21: in the rescue, the system's disk, whose driver serves only the kernel (u32::MAX: none).
static RESCUE_DEVICE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);

/// N21: the system's disk in the rescue, which no volume took.
pub fn rescue_device() -> Option<u16> {
    let device = RESCUE_DEVICE.load(core::sync::atomic::Ordering::Relaxed);
    (device != u32::MAX).then_some(device as u16)
}

/// What every probe found so far: (device, probe).
pub fn probes() -> Vec<(u16, Probe)> {
    without_interrupts(|| unsafe { (*PROBES.get()).clone() })
}

/// The disks no volume took, for disks.rs to serve (once: they are its from then on).
pub fn take_spares() -> Vec<Spare> {
    without_interrupts(|| core::mem::take(unsafe { &mut *SPARES.get() }))
}

/// The system's disk, if it has Hélix's partitions: the parts its volumes are (first sector,
/// sectors), the system's and the data volume's ((0, 0) if it has none).
pub fn parts() -> Option<[(u64, u64); 2]> {
    let (clients, count, _) = layout()?;
    let part = |c: &block::Client| (c.first, c.sectors);
    Some([part(&clients[0]), if count == 2 { part(&clients[1]) } else { (0, 0) }])
}

fn layout() -> Option<([block::Client; 2], usize, u16)> {
    without_interrupts(|| unsafe { *LAYOUT.get() })
}

/// What `d`'s driver found, once it says it (10 s at most).
fn heard(d: &Disk) -> Option<Probe> {
    let until = trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) + PROBE_WAIT;
    while trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) < until {
        while let Some(m) = ipc::pop(d.reports) {
            if let Some(p) = block::read_probed(&m.data[..m.len]) {
                without_interrupts(|| unsafe { (*PROBES.get()).push((d.device, p)) });
                return Some(p);
            }
        }
        sched::sleep(1);
    }
    None
}

/// What a probe says a disk has, in words.
fn what(p: &Probe) -> &'static str {
    if p.found & block::found::EMPTY != 0 {
        "it is empty"
    } else if p.found & block::found::GPT != 0 {
        "it has a GPT"
    } else if p.found & block::found::HELIXFS == 0 {
        "it has no helixfs"
    } else {
        "it has helixfs"
    }
}

/// Starts the disks, the system's on virtio-blk `device` (storage::start).
pub(super) fn start(device: u16) -> Result<(), &'static str> {
    let mut d = new_disk(device)?;
    d.driver = spawn_driver(&d, block::start::SELF_TEST | block::start::PROBE)?;
    let probe = heard(&d);
    if let Some(p) = probe.filter(|p| p.system.1 != 0) {
        return partitioned(d, p);
    }
    if probe.is_none() {
        kprintln!("HELIX-KERNEL: disk: the driver said nothing of the disk in 10 s: taken whole, as before");
    }
    serve_volume(SYSTEM, d, true)?;
    // V1: a second virtio-blk is the data volume, /home.
    if let Some(data) = data_device(device) {
        match second(data) {
            Ok(true) => kprintln!("HELIX-KERNEL: disk: the data volume, /home, on the second virtio-blk"),
            Ok(false) => {}
            Err(why) => kprintln!("HELIX-KERNEL: disk: the data volume did not start: {why}"),
        }
    }
    Ok(())
}

/// The second virtio-blk: the data volume if it has helixfs and no GPT (or if its driver says
/// nothing); otherwise left for /dev/helix/disks. Whether it is the data volume.
fn second(device: u16) -> Result<bool, &'static str> {
    let mut d = new_disk(device)?;
    d.driver = spawn_driver(&d, block::start::PROBE)?;
    match heard(&d) {
        Some(p) if p.found & block::found::HELIXFS == 0 || p.found & block::found::GPT != 0 => {
            kprintln!(
                "HELIX-KERNEL: disk: the second virtio-blk is not a data volume ({}): left for /dev/helix/disks",
                what(&p)
            );
            let spare = Spare {
                device,
                to_driver: d.to_driver,
                from_driver: d.from_driver,
                reports: d.reports,
                driver: d.driver,
                probe: p,
            };
            without_interrupts(|| unsafe { (*SPARES.get()).push(spare) });
            Ok(false)
        }
        _ => serve_volume(DATA, d, true).map(|_| true),
    }
}

/// N19: after a PROBED that says `found::MORE`, the PROBED_MORE: slot B's partition and the boot
/// partition (5 s at most; anything else on the channel stays, in its order).
fn more(reports: u16) -> Option<((u64, u64), (u64, u64))> {
    let until = trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) + 5 * SECOND;
    while trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) < until {
        let mut others = Vec::new();
        let mut found = None;
        while let Some(m) = ipc::pop(reports) {
            match block::read_probed_more(&m.data[..m.len]) {
                Some(f) if found.is_none() => found = Some(f),
                _ => others.push(m),
            }
        }
        for m in others {
            ipc::push(reports, m);
        }
        if found.is_some() {
            return found;
        }
        sched::sleep(1);
    }
    None
}

/// The system's disk has Hélix's partitions: the system volume is its system partition, and the
/// data volume its data partition, both served by `d`'s driver.
fn partitioned(d: Disk, mut p: Probe) -> Result<(), &'static str> {
    let (device, to_driver, reports, driver) = (d.device, d.to_driver, d.reports, d.driver);
    // N19: two slots. The system volume is the slot the loader booted this kernel from; the seal
    // this kernel carries decides whether its file server serves it (fs.rs). The kernel is the
    // driver's third client, for the slots' state and the slot not in use (slots.rs).
    if p.found & block::found::MORE != 0 {
        match more(reports) {
            Some((system2, esp)) if system2.1 != 0 && esp.1 != 0 => {
                let slots = [p.system, system2];
                let slot = crate::slots::booted().unwrap_or(0);
                p.system = slots[slot as usize];
                crate::slots::found(to_driver, reports, esp, slots);
                KERNEL_CLIENT.store(true, core::sync::atomic::Ordering::Relaxed);
                kprintln!(
                    "HELIX-KERNEL: disk: two slots of Hélix's system, A at sector {} and B at sector {}: slot {} is this kernel's",
                    slots[0].0,
                    slots[1].0,
                    crate::slots::protocol::letter(slot)
                );
            }
            _ => kprintln!("HELIX-KERNEL: disk: the driver said there were two slots, but not where: slot A only"),
        }
    }
    // N21: the rescue mounts no slot nor the data volume: the driver serves only the kernel, which
    // reads the state, the slots and their kernels for the rescue (slots.rs, disks.rs).
    if crate::slots::rescue() {
        if !KERNEL_CLIENT.load(core::sync::atomic::Ordering::Relaxed) {
            return Err("the rescue, and the system's disk has no two slots");
        }
        RESCUE_DEVICE.store(device as u32, core::sync::atomic::Ordering::Relaxed);
        without_interrupts(|| unsafe { *LAYOUT.get() = Some(([block::Client::default(); 2], 0, u16::MAX)) });
        tell(to_driver);
        let _ = (d, driver);
        kprintln!(
            "HELIX-KERNEL: disk: the rescue: no slot and no data volume mounted; the driver serves the kernel only"
        );
        return Ok(());
    }
    kprintln!(
        "HELIX-KERNEL: disk: Hélix's partitions, found by their types: the system at sector {}, {} sectors; the data volume {}",
        p.system.0,
        p.system.1,
        if p.data.1 != 0 { alloc::format!("at sector {}, {} sectors", p.data.0, p.data.1) } else { "not there".into() }
    );
    serve_volume(SYSTEM, d, true)?;
    let system_fs = volume(SYSTEM).map_or(0, |v| v.fs);
    let mut clients = [
        block::Client { task: system_fs, first: p.system.0, sectors: p.system.1, read_only: true },
        block::Client::default(),
    ];
    let (mut count, mut answers) = (1, u16::MAX);
    if p.data.1 != 0 {
        let started = channel().and_then(|from_driver| {
            let mut data = new_disk_on(device, to_driver, from_driver, reports)?;
            data.driver = driver;
            serve_volume(DATA, data, false)?;
            Ok(from_driver)
        });
        match started {
            Ok(from_driver) => {
                let data_fs = volume(DATA).map_or(0, |v| v.fs);
                clients[1] = block::Client { task: data_fs, first: p.data.0, sectors: p.data.1, read_only: false };
                (count, answers) = (2, from_driver);
                kprintln!("HELIX-KERNEL: disk: the data volume, /home, on the same disk's data partition");
            }
            Err(why) => kprintln!("HELIX-KERNEL: disk: the data volume did not start: {why}"),
        }
    }
    without_interrupts(|| unsafe { *LAYOUT.get() = Some((clients, count, answers)) });
    tell(to_driver);
    Ok(())
}

/// Tells the system's driver whom it serves (the LAYOUT), with the data volume's answers channel.
fn tell(to_driver: u16) {
    let Some((clients, count, answers)) = layout() else { return };
    let data = block::layout_with(&clients[..count], KERNEL_CLIENT.load(core::sync::atomic::Ordering::Relaxed));
    let cap = (count == 2).then_some(Cap { channel: answers, rights: SEND });
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    if !ipc::push(to_driver, message) {
        kprintln!("HELIX-KERNEL: disk: the driver's queue is full: its LAYOUT did not go");
    }
    sched::wake(to_driver);
}

/// What the keeper adds to the start of volume `v`'s driver: on a disk with partitions, that it
/// waits for its LAYOUT.
pub(super) fn restart_bits(v: usize) -> u64 {
    if v == SYSTEM && layout().is_some() { block::start::LAYOUT } else { 0 }
}

/// The keeper started volume `v`'s driver again, as task `id`: on a disk with partitions, the
/// data volume's driver is it too, and it is told again whom it serves.
pub(super) fn restarted(v: usize, id: u64) {
    let Some((_, count, _)) = layout().filter(|_| v == SYSTEM) else { return };
    if count == 2
        && let Some(data) = volume(DATA)
    {
        without_interrupts(|| data.driver = id);
    }
    if let Some(system) = volume(SYSTEM) {
        tell(system.to_driver);
    }
}
