//! A keyboard's or a mouse's driver (hito N12): QEMU's virtio-input (virtio-keyboard-pci,
//! virtio-tablet-pci), by the virtio 1.0 specification (OASIS, 5.8), as a task in ring 3, as
//! the disk's driver is. It does not wait for interrupts: it looks at its event queue every few
//! ticks and sleeps in between.
//!
//! Slot 0: what the device says, to the kernel, which keeps it as /dev/input/eventN. Each
//! message: a byte with how many events follow (up to 7), 7 bytes unused, then the events, 8
//! bytes each as virtio gives them (type, code and value, little-endian). Slot 1: the device.
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use helix_user::{device_config, dma, exit, map_device, send, sleep_until, time, write, yield_now};

const EVENTS: u64 = 0;
const DEVICE: u64 = 1;

/// Where its device's registers go (one BAR every 16 MiB), and its DMA page.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
/// The event queue's size, and where its parts are in the DMA page: descriptors, the
/// available ring, the used ring, then a buffer of 8 bytes for each descriptor.
const QUEUE_SIZE: u16 = 64;
const AVAIL: u64 = 0x400;
const USED: u64 = 0x800;
const BUFFERS: u64 = 0xc00;
/// Ticks between two looks at the queue (a tick is about half a millisecond).
const LOOK_EVERY: u64 = 8;

// The common configuration (virtio 1.0, 4.1.4.3).
const DEVICE_FEATURE_SELECT: u64 = 0x00;
const DEVICE_FEATURE: u64 = 0x04;
const DRIVER_FEATURE_SELECT: u64 = 0x08;
const DRIVER_FEATURE: u64 = 0x0c;
const DEVICE_STATUS: u64 = 0x14;
const QUEUE_SELECT: u64 = 0x16;
const QUEUE_SIZE_REG: u64 = 0x18;
const QUEUE_ENABLE: u64 = 0x1c;
const QUEUE_NOTIFY_OFF: u64 = 0x1e;
const QUEUE_DESC: u64 = 0x20;
const QUEUE_DRIVER: u64 = 0x28;
const QUEUE_DEVICE: u64 = 0x30;

const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const FEATURES_OK: u8 = 8;
const DEVICE_WRITES: u16 = 2;

fn read8(at: u64) -> u8 {
    unsafe { (at as *const u8).read_volatile() }
}
fn read16(at: u64) -> u16 {
    unsafe { (at as *const u16).read_volatile() }
}
fn read32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn write8(at: u64, v: u8) {
    unsafe { (at as *mut u8).write_volatile(v) }
}
fn write16(at: u64, v: u16) {
    unsafe { (at as *mut u16).write_volatile(v) }
}
fn write32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}
fn write64(at: u64, v: u64) {
    write32(at, v as u32);
    write32(at + 4, (v >> 32) as u32);
}

fn fail(why: &str) -> ! {
    write(why);
    exit(1)
}

/// Where the common configuration and the notifications are, as the device's capabilities in
/// its configuration space say (virtio 1.0, 4.1.4): (common, notify, its multiplier).
fn layout() -> (u64, u64, u32) {
    let mut config = [0u8; 256];
    if device_config(DEVICE, &mut config) != 256 {
        fail("virtio-input: no device");
    }
    let u32_at = |at: usize| u32::from_le_bytes(config[at..at + 4].try_into().unwrap());
    let mut mapped = [false; 6];
    let mut map = |bar: usize| -> u64 {
        if bar >= 6 {
            fail("virtio-input: a capability names no BAR");
        }
        if !mapped[bar] {
            if map_device(DEVICE, bar as u64, DEVICE_AT + bar as u64 * (16 << 20)) <= 0 {
                fail("virtio-input: cannot map the device's registers");
            }
            mapped[bar] = true;
        }
        DEVICE_AT + bar as u64 * (16 << 20)
    };
    let (mut common, mut notify, mut multiplier) = (0, 0, 0);
    let mut at = if config[0x06] & 0x10 != 0 { config[0x34] as usize & !3 } else { 0 };
    let mut seen = 0;
    while at >= 0x40 && at + 16 <= 256 && seen < 48 {
        if config[at] == 0x09 {
            let (kind, bar, offset) = (config[at + 3], config[at + 4] as usize, u32_at(at + 8) as u64);
            match kind {
                1 => common = map(bar) + offset,
                2 => {
                    notify = map(bar) + offset;
                    multiplier = u32_at(at + 16);
                }
                _ => {}
            }
        }
        at = config[at + 1] as usize & !3;
        seen += 1;
    }
    if common == 0 || notify == 0 {
        fail("virtio-input: not a virtio 1.0 device");
    }
    (common, notify, multiplier)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(_number: u64) -> ! {
    let (common, notify, multiplier) = layout();
    write8(common + DEVICE_STATUS, 0);
    while read8(common + DEVICE_STATUS) != 0 {
        yield_now();
    }
    let mut phys = [0u64; 1];
    if dma(DEVICE, DMA_AT, &mut phys) != 1 {
        fail("virtio-input: no page for DMA");
    }
    let (queue, page) = (DMA_AT, phys[0]);
    write8(common + DEVICE_STATUS, ACKNOWLEDGE);
    write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER);
    write32(common + DEVICE_FEATURE_SELECT, 1);
    if read32(common + DEVICE_FEATURE) & 1 == 0 {
        fail("virtio-input: the device does not offer virtio 1.0");
    }
    write32(common + DRIVER_FEATURE_SELECT, 0);
    write32(common + DRIVER_FEATURE, 0);
    write32(common + DRIVER_FEATURE_SELECT, 1);
    write32(common + DRIVER_FEATURE, 1); // VIRTIO_F_VERSION_1
    write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK);
    if read8(common + DEVICE_STATUS) & FEATURES_OK == 0 {
        fail("virtio-input: the device refused the features");
    }
    // Queue 0 is the event queue: every descriptor is a buffer the device writes an event to,
    // all given to it from the start.
    write16(common + QUEUE_SELECT, 0);
    if read16(common + QUEUE_SIZE_REG) < QUEUE_SIZE {
        fail("virtio-input: the device's queue is too small");
    }
    write16(common + QUEUE_SIZE_REG, QUEUE_SIZE);
    for d in 0..QUEUE_SIZE as u64 {
        let at = queue + d * 16;
        write64(at, page + BUFFERS + d * 8);
        write32(at + 8, 8);
        write16(at + 12, DEVICE_WRITES);
        write16(at + 14, 0);
        write16(queue + AVAIL + 4 + d * 2, d as u16);
    }
    write16(queue + AVAIL, 1); // no interrupts: the driver looks
    write16(queue + AVAIL + 2, QUEUE_SIZE);
    write64(common + QUEUE_DESC, page);
    write64(common + QUEUE_DRIVER, page + AVAIL);
    write64(common + QUEUE_DEVICE, page + USED);
    write16(common + QUEUE_ENABLE, 1);
    let notify_at = notify + read16(common + QUEUE_NOTIFY_OFF) as u64 * multiplier as u64;
    write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK);
    write16(notify_at, 0);
    let (mut last_used, mut next_avail) = (0u16, QUEUE_SIZE);
    loop {
        let idx = read16(queue + USED + 2);
        if idx == last_used {
            sleep_until(time() + LOOK_EVERY);
            continue;
        }
        fence(Ordering::SeqCst);
        let mut message = [0u8; 64];
        let mut n = 0;
        while last_used != idx {
            let id = read32(queue + USED + 4 + (last_used % QUEUE_SIZE) as u64 * 8) as u64 % QUEUE_SIZE as u64;
            for b in 0..8 {
                message[8 + n * 8 + b] = read8(queue + BUFFERS + id * 8 + b as u64);
            }
            n += 1;
            write16(queue + AVAIL + 4 + (next_avail % QUEUE_SIZE) as u64 * 2, id as u16);
            next_avail = next_avail.wrapping_add(1);
            last_used = last_used.wrapping_add(1);
            if n == 7 || last_used == idx {
                message[0] = n as u8;
                send(EVENTS, &message[..8 + n * 8]);
                message = [0u8; 64];
                n = 0;
            }
        }
        fence(Ordering::SeqCst);
        write16(queue + AVAIL + 2, next_avail);
        fence(Ordering::SeqCst);
        write16(notify_at, 0);
    }
}
