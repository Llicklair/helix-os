//! The keyboard and the mouse (hito N12; docs/ampliacion.md, D5 and D7). Each virtio-input device
//! on the PCI bus gets its own driver, each xHCI controller one for all its USB devices, and the
//! PC's i8042 controller one for its PS/2 keyboard: tasks in ring 3 (helix-user's virtio-input,
//! xhci and i8042), which send what their devices say on a channel only the kernel listens to
//! (input-protocol.rs). The kernel keeps it, as Linux's evdev does, for the Linux personality's
//! /dev/input/eventN: the virtio devices first, in their order on the bus, then the others as
//! they appear.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{Cap, DEVICE, Message, SEND};
use crate::person::{self, ALT, CTRL, KEY_H};

/// ampliacion.md, B1: Linux's codes of F1 and F2.
const KEY_F1: u16 = 59;
const KEY_F2: u16 = 60;
use crate::{ipc, pci, programs, sched, task, trap};

// Both sides include the same file, each using its half.
#[allow(dead_code)]
pub mod protocol {
    include!("../../input-protocol.rs");
}

use protocol::{HEADER, Identity, KEY_BITS, KEYS_PART, kind};

/// virtio-input (virtio 1.0, a modern device): QEMU's keyboard and tablet alike.
const VENDOR: u16 = 0x1af4;
const DEVICE_ID: u16 = 0x1052;
/// An xHCI controller: class 0C (serial bus), subclass 03 (USB), interface 30 (xHCI).
const XHCI_CLASS: [u8; 3] = [0x0c, 0x03, 0x30];
/// Events kept for a device nobody reads, at most: the oldest go first.
const MOST: usize = 1024;
/// A `struct input_event` of x86_64 Linux: the time (seconds, microseconds), type, code, value.
pub const EVENT: usize = 24;
/// What a timer tick lasts.
const NS_PER_TICK: u64 = 524_288;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
/// The buses of the devices that say what they are (EVIOCGID): USB's (D5) and the i8042's (D7).
pub const BUS_USB: u16 = 3;
pub const BUS_I8042: u16 = 0x11;

struct Device {
    channel: u16,
    /// Which of its driver's devices it is.
    number: u8,
    driver: u64,
    events: VecDeque<[u8; EVENT]>,
    waiting: Vec<u64>,
    /// It is there: a virtio one always, a USB or PS/2 one from its HELLO until it goes.
    present: bool,
    /// What its driver said it is (a USB or PS/2 one's): none for virtio-input's.
    identity: Option<Identity>,
    name: Vec<u8>,
    keys: [u8; KEY_BITS],
    /// The keys down now, and each absolute axis's last value, as its events said.
    down: [u8; KEY_BITS],
    abs: [i32; 64],
}

impl Device {
    fn new(channel: u16, number: u8, driver: u64, present: bool) -> Device {
        Device {
            channel,
            number,
            driver,
            events: VecDeque::new(),
            waiting: Vec::new(),
            present,
            identity: None,
            name: Vec::new(),
            keys: [0; KEY_BITS],
            down: [0; KEY_BITS],
            abs: [0; 64],
        }
    }
}

static DEVICES: Global<Vec<Device>> = Global::new(Vec::new());
/// The xHCI controllers' drivers: (channel, task).
static CONTROLLERS: Global<Vec<(u16, u64)>> = Global::new(Vec::new());
/// The drivers' channels, a bit each (there are 64 channels at most, ipc.rs).
static CHANNELS: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
/// Development (wakes.rs): each key on the serial port as it comes and as it is read.
pub static LOG_KEYS: AtomicBool = AtomicBool::new(false);
/// D7: the i8042 driver's task.
static PS2: AtomicU64 = AtomicU64::new(0);

fn devices() -> &'static mut Vec<Device> {
    unsafe { &mut *DEVICES.get() }
}

fn controllers() -> &'static mut Vec<(u16, u64)> {
    unsafe { &mut *CONTROLLERS.get() }
}

/// Mejora 14: the xHCI controllers whose driver the disk starts (storage.rs), as (device,
/// channel): that driver serves the USB stick, and says what its input devices say too.
static TAKEN: Global<Vec<(u16, u16)>> = Global::new(Vec::new());

fn taken(device: u16) -> bool {
    without_interrupts(|| unsafe { &*TAKEN.get() }.iter().any(|t| t.0 == device))
}

/// Mejora 14: the channel for what the input devices of xHCI controller `device` say, when its
/// driver is the disk's: made the first time, the same for a driver started again.
pub fn usb_channel(device: u16) -> Result<u16, &'static str> {
    without_interrupts(|| {
        let taken = unsafe { &mut *TAKEN.get() };
        if let Some(&(_, channel)) = taken.iter().find(|t| t.0 == device) {
            return Ok(channel);
        }
        let channel = ipc::create().ok_or("no room for another channel")?;
        CHANNELS.fetch_or(1 << (channel % 64), Ordering::Relaxed);
        taken.push((device, channel));
        Ok(channel)
    })
}

/// Mejora 14: that controller's driver, started (again) by the disk.
pub fn usb_driver(channel: u16, driver: u64) {
    without_interrupts(|| match controllers().iter_mut().find(|c| c.0 == channel) {
        Some(c) => c.1 = driver,
        None => controllers().push((channel, driver)),
    })
}

/// Starts a driver for every virtio-input device and every xHCI controller there is, once: how
/// many virtio-input devices there are (the USB ones come when their driver finds them).
pub fn start() -> Result<usize, &'static str> {
    if STARTED.swap(true, Ordering::Relaxed) {
        return Ok(drivers().len());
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
        without_interrupts(|| devices().push(Device::new(channel, 0, driver, true)));
        CHANNELS.fetch_or(1 << (channel % 64), Ordering::Relaxed);
    }
    // ampliacion.md, D7: the PC's PS/2 keyboard, if its controller is there.
    if pci::i8042_present() {
        let channel = ipc::create().ok_or("no room for another channel")?;
        CHANNELS.fetch_or(1 << (channel % 64), Ordering::Relaxed);
        let driver = task::spawn(
            "i8042",
            programs::I8042,
            0,
            false,
            &[Cap { channel, rights: SEND }, Cap { channel: pci::LEGACY_I8042, rights: DEVICE }],
        )?;
        PS2.store(driver, Ordering::Relaxed);
    }
    // A controller whose driver the disk started (mejora 14) has its driver already.
    for n in pci::find_all_class(XHCI_CLASS).into_iter().filter(|n| !taken(*n)) {
        let channel = ipc::create().ok_or("no room for another channel")?;
        CHANNELS.fetch_or(1 << (channel % 64), Ordering::Relaxed);
        // ampliacion.md, D8: the first controller's driver serves a USB stick too, with the
        // channels of media.rs: its requests, its answers and its notices.
        let mut caps = Vec::from([Cap { channel, rights: SEND }, Cap { channel: n, rights: DEVICE }]);
        if controllers().is_empty()
            && let Some((to, from, notices)) = crate::media::channels()
        {
            caps.extend([
                Cap { channel: to, rights: crate::ipc::RECEIVE },
                Cap { channel: from, rights: SEND },
                Cap { channel: notices, rights: SEND },
            ]);
        }
        let driver = task::spawn("xhci", programs::XHCI, 0, false, &caps)?;
        without_interrupts(|| controllers().push((channel, driver)));
    }
    Ok(drivers().len())
}

/// An xHCI driver started to misbehave (as N5.1): with its controller and nothing else, it
/// touches the first byte after its registers.
pub fn rogue_usb() -> Result<u64, &'static str> {
    let n = pci::find_class(XHCI_CLASS).ok_or("no xHCI controller")?;
    let none = Cap { channel: 0, rights: 0 };
    task::spawn("xhci", programs::XHCI, protocol::start::ROGUE, false, &[none, Cap { channel: n, rights: DEVICE }])
}

/// D7: an i8042 driver started to misbehave: with its two ports and nothing else, it runs an
/// `in` of a port itself, which ring 3 may not.
pub fn rogue_ps2() -> Result<u64, &'static str> {
    let none = Cap { channel: 0, rights: 0 };
    task::spawn(
        "i8042",
        programs::I8042,
        protocol::start::ROGUE,
        false,
        &[none, Cap { channel: pci::LEGACY_I8042, rights: DEVICE }],
    )
}

/// D7: the i8042 driver's task (0: none).
pub fn ps2_driver() -> u64 {
    PS2.load(Ordering::Relaxed)
}

/// The virtio-input drivers' tasks.
pub fn drivers() -> Vec<u64> {
    without_interrupts(|| devices().iter().filter(|d| d.identity.is_none() && d.present).map(|d| d.driver).collect())
}

/// The xHCI drivers' tasks.
pub fn usb_drivers() -> Vec<u64> {
    without_interrupts(|| controllers().iter().map(|c| c.1).collect())
}

/// Whether device `n` is there (/dev/input/eventN opens).
pub fn exists(n: usize) -> bool {
    without_interrupts(|| devices().get(n).is_some_and(|d| d.present))
}

/// Whether device `n` was there and went (its reads give ENODEV).
pub fn gone(n: usize) -> bool {
    without_interrupts(|| devices().get(n).is_some_and(|d| !d.present))
}

/// The USB devices there now: (their number, name), in their order.
pub fn usb_devices() -> Vec<(usize, Vec<u8>)> {
    devices_of(BUS_USB)
}

/// The devices of `bus` there now (BUS_USB, BUS_I8042): (their number, name), in their order.
pub fn devices_of(bus: u16) -> Vec<(usize, Vec<u8>)> {
    without_interrupts(|| {
        devices()
            .iter()
            .enumerate()
            .filter(|(_, d)| d.present && d.identity.is_some_and(|i| i.bus == bus))
            .map(|(n, d)| (n, d.name.clone()))
            .collect()
    })
}

/// What device `n` is, if its driver said it: its identity and its name.
pub fn identity(n: usize) -> Option<(Identity, Vec<u8>)> {
    without_interrupts(|| devices().get(n).and_then(|d| Some((d.identity?, d.name.clone()))))
}

/// Device `n`'s keys (EVIOCGBIT of EV_KEY), or its keys down now (EVIOCGKEY).
pub fn keys(n: usize, down: bool) -> [u8; KEY_BITS] {
    without_interrupts(|| devices().get(n).map_or([0; KEY_BITS], |d| if down { d.down } else { d.keys }))
}

/// The last value of device `n`'s absolute axis `code`.
pub fn abs_value(n: usize, code: u16) -> i32 {
    without_interrupts(|| devices().get(n).and_then(|d| d.abs.get(code as usize).copied()).unwrap_or(0))
}

/// Each device's events kept and nobody has read, and the tasks that wait for them.
pub fn queued() -> Vec<(usize, usize)> {
    without_interrupts(|| devices().iter().map(|d| (d.events.len(), d.waiting.len())).collect())
}

/// Whether the kernel takes the messages sent to `channel`: a driver's events. In line, on
/// the way of every send.
#[inline(always)]
pub fn listens(channel: u16) -> bool {
    CHANNELS.load(Ordering::Relaxed) & (1 << (channel % 64)) != 0
}

/// A driver's message (input-protocol.rs): events, which get the time now and wake whoever
/// waits, or what one of its devices is, or that it went.
pub fn deliver(channel: u16, m: &Message) {
    let ticks = trap::TICKS.load(Ordering::Relaxed);
    let ns = ticks * NS_PER_TICK;
    let (sec, usec) = (ns / 1_000_000_000, ns % 1_000_000_000 / 1000);
    let len = m.len.min(m.data.len());
    if len < HEADER {
        return;
    }
    let (what, number) = (m.data[1], m.data[2]);
    let mut closed = false;
    // ampliacion.md, B1: Ctrl+Alt+F1 or F2, the console to bring to the front (once out of here).
    let mut console = None;
    without_interrupts(|| {
        let found = devices().iter().position(|d| d.channel == channel && d.number == number);
        let d = match (found, what) {
            (Some(i), _) => &mut devices()[i],
            // A USB device says what it is before its first event.
            (None, kind::NAME | kind::KEYS | kind::HELLO) => {
                devices().push(Device::new(channel, number, m.from, false));
                devices().last_mut().unwrap()
            }
            (None, _) => return,
        };
        match what {
            kind::EVENTS => {
                if !d.present {
                    return;
                }
                let n = (m.data[0] as usize).min((len - HEADER) / 8);
                for e in m.data[HEADER..HEADER + n * 8].chunks_exact(8) {
                    let (kind, code) = (u16::from_le_bytes([e[0], e[1]]), u16::from_le_bytes([e[2], e[3]]));
                    let value = i32::from_le_bytes([e[4], e[5], e[6], e[7]]);
                    // ampliacion.md, P1: the person's console has every key while it is open, and
                    // Ctrl+Alt+H opens it; no program sees any of them.
                    if person::is_open() {
                        // U2: the console also takes the keys let go (Shift, for a password).
                        if kind == EV_KEY && person::key_event(code, value) {
                            closed = true;
                        }
                        continue;
                    }
                    let held = |keys: [u16; 2]| keys.iter().any(|&k| d.down[k as usize / 8] & 1 << (k % 8) != 0);
                    if kind == EV_KEY && code == KEY_H && value == 1 && held(CTRL) && held(ALT) {
                        person::open();
                        continue;
                    }
                    // ampliacion.md, B1: the consoles, as Linux's virtual terminals; no program
                    // sees these keys.
                    if kind == EV_KEY
                        && (code == KEY_F1 || code == KEY_F2)
                        && value != 0
                        && held(CTRL)
                        && held(ALT)
                        && crate::consoles::enabled()
                    {
                        console =
                            Some(if code == KEY_F1 { crate::consoles::DESKTOP } else { crate::consoles::TERMINAL });
                        continue;
                    }
                    if kind == EV_KEY && (code as usize) < KEY_BITS * 8 {
                        let (byte, bit) = (code as usize / 8, 1 << (code % 8));
                        if value != 0 { d.down[byte] |= bit } else { d.down[byte] &= !bit }
                    } else if kind == EV_ABS && code < 64 {
                        d.abs[code as usize] = value;
                    }
                    // The trace (TRACE=1): when a key or a button reaches the kernel.
                    #[cfg(feature = "trace")]
                    if kind == EV_KEY {
                        kprintln!("T input {number} key {code} {value} @{}ms", ticks * NS_PER_TICK / 1_000_000);
                    }
                    // Development (wakes.rs): the same, in that boot.
                    if kind == EV_KEY && LOG_KEYS.load(Ordering::Relaxed) {
                        kprintln!("WAKES {} key {code} {value} reached the kernel", ticks * NS_PER_TICK / 1_000_000);
                    }
                    let mut record = [0u8; EVENT];
                    record[0..8].copy_from_slice(&sec.to_le_bytes());
                    record[8..16].copy_from_slice(&usec.to_le_bytes());
                    record[16..24].copy_from_slice(e);
                    if d.events.len() == MOST {
                        d.events.pop_front();
                    }
                    d.events.push_back(record);
                }
            }
            kind::NAME => d.name = m.data[HEADER..len].to_vec(),
            kind::KEYS => {
                let at = (m.data[3] as usize).min(1) * KEYS_PART;
                if len >= HEADER + KEYS_PART {
                    d.keys[at..at + KEYS_PART].copy_from_slice(&m.data[HEADER..HEADER + KEYS_PART]);
                }
            }
            kind::HELLO => {
                d.identity = protocol::read_hello(&m.data);
                d.present = d.identity.is_some();
            }
            kind::GONE => {
                d.present = false;
                d.events.clear();
            }
            _ => return,
        }
        for id in d.waiting.drain(..) {
            sched::wake_task(id);
        }
        if closed {
            let_keys_go(sec, usec);
        }
    });
    if let Some(n) = console {
        crate::consoles::switch(n);
    }
}

/// ampliacion.md, B1: the front console changed: what nobody read of any device was the other
/// one's, and goes.
pub fn drop_unread() {
    without_interrupts(|| {
        for d in devices().iter_mut() {
            d.events.clear();
        }
    })
}

/// The person's console closed (P1): every key a program saw go down and not up yet goes up
/// now, as if let go, so that no program thinks Ctrl or Alt is still held.
fn let_keys_go(sec: u64, usec: u64) {
    for d in devices().iter_mut().filter(|d| d.present) {
        let mut any = false;
        for code in 0..(KEY_BITS * 8) as u16 {
            let (byte, bit) = (code as usize / 8, 1 << (code % 8));
            if d.down[byte] & bit == 0 {
                continue;
            }
            d.down[byte] &= !bit;
            d.events.push_back(record(sec, usec, EV_KEY, code, 0));
            any = true;
        }
        if any {
            d.events.push_back(record(sec, usec, EV_SYN, 0, 0));
            for id in d.waiting.drain(..) {
                sched::wake_task(id);
            }
        }
    }
}

fn record(sec: u64, usec: u64, kind: u16, code: u16, value: i32) -> [u8; EVENT] {
    let mut r = [0u8; EVENT];
    r[0..8].copy_from_slice(&sec.to_le_bytes());
    r[8..16].copy_from_slice(&usec.to_le_bytes());
    r[16..18].copy_from_slice(&kind.to_le_bytes());
    r[18..20].copy_from_slice(&code.to_le_bytes());
    r[20..24].copy_from_slice(&value.to_le_bytes());
    r
}

/// Whether device `n` has events waiting, or went (a read says so at once).
pub fn ready(n: usize) -> bool {
    without_interrupts(|| devices().get(n).is_some_and(|d| !d.events.is_empty() || !d.present))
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
