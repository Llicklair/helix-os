//! The keyboard and the mouse (hito N12). Each virtio-input device on the PCI bus gets its own
//! driver, a task in ring 3 (helix-user's virtio-input), which sends what its device says on a
//! channel only the kernel listens to. The kernel keeps it, as Linux's evdev does, for the Linux
//! personality's /dev/input/eventN, N the device's place on the bus among them.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{Cap, DEVICE, Message, SEND};
use crate::{ipc, pci, programs, sched, task, trap};

/// virtio-input (virtio 1.0, a modern device): QEMU's keyboard and tablet alike.
const VENDOR: u16 = 0x1af4;
const DEVICE_ID: u16 = 0x1052;
/// Events kept for a device nobody reads, at most: the oldest go first.
const MOST: usize = 1024;
/// A `struct input_event` of x86_64 Linux: the time (seconds, microseconds), type, code, value.
pub const EVENT: usize = 24;
/// What a timer tick lasts.
const NS_PER_TICK: u64 = 524_288;

struct Device {
    channel: u16,
    driver: u64,
    events: VecDeque<[u8; EVENT]>,
    waiting: Vec<u64>,
}

static DEVICES: Global<Vec<Device>> = Global::new(Vec::new());
/// The drivers' channels, a bit each (there are 64 channels at most, ipc.rs).
static CHANNELS: AtomicU64 = AtomicU64::new(0);

fn devices() -> &'static mut Vec<Device> {
    unsafe { &mut *DEVICES.get() }
}

/// Starts a driver for every virtio-input device there is, once: how many there are.
pub fn start() -> Result<usize, &'static str> {
    if !devices().is_empty() {
        return Ok(devices().len());
    }
    for n in pci::find_all(VENDOR, DEVICE_ID) {
        let channel = ipc::create().ok_or("no room for another channel")?;
        let driver = task::spawn(
            "virtio-input",
            programs::VIRTIO_INPUT,
            devices().len() as u64,
            false,
            &[Cap { channel, rights: SEND }, Cap { channel: n, rights: DEVICE }],
        )?;
        without_interrupts(|| devices().push(Device { channel, driver, events: VecDeque::new(), waiting: Vec::new() }));
        CHANNELS.fetch_or(1 << (channel % 64), Ordering::Relaxed);
    }
    Ok(devices().len())
}

pub fn count() -> usize {
    without_interrupts(|| devices().len())
}

/// The drivers' tasks.
pub fn drivers() -> Vec<u64> {
    without_interrupts(|| devices().iter().map(|d| d.driver).collect())
}

/// Whether the kernel takes the messages sent to `channel`: a driver's events. In line, on
/// the way of every send.
#[inline(always)]
pub fn listens(channel: u16) -> bool {
    CHANNELS.load(Ordering::Relaxed) & (1 << (channel % 64)) != 0
}

/// A driver's message: its first byte says how many events follow, each 8 bytes as virtio
/// gives them (type, code, value). They get the time now, and whoever waits runs.
pub fn deliver(channel: u16, m: &Message) {
    let ticks = trap::TICKS.load(Ordering::Relaxed);
    let ns = ticks * NS_PER_TICK;
    let (sec, usec) = (ns / 1_000_000_000, ns % 1_000_000_000 / 1000);
    without_interrupts(|| {
        let Some(d) = devices().iter_mut().find(|d| d.channel == channel) else { return };
        let n = (m.data[0] as usize).min((m.len.saturating_sub(8)) / 8);
        for e in m.data[8..8 + n * 8].chunks_exact(8) {
            let mut record = [0u8; EVENT];
            record[0..8].copy_from_slice(&sec.to_le_bytes());
            record[8..16].copy_from_slice(&usec.to_le_bytes());
            record[16..24].copy_from_slice(e);
            if d.events.len() == MOST {
                d.events.pop_front();
            }
            d.events.push_back(record);
        }
        for id in d.waiting.drain(..) {
            sched::wake_task(id);
        }
    })
}

/// Whether device `n` has events waiting.
pub fn ready(n: usize) -> bool {
    without_interrupts(|| devices().get(n).is_some_and(|d| !d.events.is_empty()))
}

/// Takes up to `most` whole events of device `n`, oldest first.
pub fn take(n: usize, most: usize) -> Vec<u8> {
    without_interrupts(|| {
        let mut out = Vec::new();
        if let Some(d) = devices().get_mut(n) {
            while out.len() / EVENT < most
                && let Some(e) = d.events.pop_front()
            {
                out.extend_from_slice(&e);
            }
        }
        out
    })
}

/// Task `id` waits for device `n`'s next events.
pub fn wait(n: usize, id: u64) {
    without_interrupts(|| {
        if let Some(d) = devices().get_mut(n)
            && !d.waiting.contains(&id)
        {
            d.waiting.push(id);
        }
    })
}
