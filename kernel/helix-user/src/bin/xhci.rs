//! A USB controller's driver (docs/ampliacion.md, D5): xHCI, by the eXtensible Host Controller
//! Interface specification 1.2, for keyboards, mice and other HID devices on its root ports, as a
//! task in ring 3, as the other drivers are. The kernel gives it, by a capability, its
//! controller: its configuration space, its registers (BAR 0) mapped here and pages for DMA. It
//! does not wait for interrupts: it looks at its event ring every few ticks and sleeps between.
//!
//! Each HID interface of a device is one evdev device for the kernel (input-protocol.rs): it
//! says what it is (NAME, KEYS, HELLO), then its events, as Linux's hid-input gives them
//! (xhci/hid.rs), and GONE when it is unplugged. Slot 0: to the kernel. Slot 1: the controller.
//! Started with ROGUE, it touches the byte after its controller's registers and is stopped there.
//!
//! Started with STICK (mejora 14, docs/nucleo.md), it also takes a USB stick, and serves its
//! second partition as the disk (xhci/stick.rs, with slots 2 to 4).
//!
//! Not here: hubs (only what is on a root port), other classes of device, isochronous transfers.
#![no_std]
#![no_main]

extern crate alloc;

#[path = "xhci/hid.rs"]
mod hid;
// Mejora 14: the system's own disk on a USB stick (started with STICK).
#[path = "xhci/stick.rs"]
mod stick;
// ampliacion.md, D8: a person's USB sticks (mass storage, Bulk-Only, SCSI).
#[path = "xhci/storage.rs"]
mod storage;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};

use helix_user::block::{self, WINDOW_PAGES};
use helix_user::heap::Heap;
use helix_user::input::{self, KEY_BITS};
use helix_user::irq::Interrupts;
use helix_user::{device_config, dma, exit, map_device, send, sleep_until, time, write, yield_now};

#[global_allocator]
static HEAP: Heap = Heap::new(0x1000_0000_0000);

const EVENTS: u64 = 0;
const DEVICE: u64 = 1;

/// Where its controller's registers go, its DMA pages, and the controller's scratchpads.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
const SCRATCH_AT: u64 = 0x61_0000_0000;

/// The most devices it keeps at once, and HID interfaces a device.
const MOST_DEVICES: usize = 8;
const MOST_HID: usize = 3;
/// Its DMA pages: the device context base addresses (DCBAA), with the scratchpads' list and the
/// event ring's segment table; the command ring; the event ring; the input context; a page for
/// what control transfers carry. Then two a device: its output context with its reports'
/// buffers, and its rings (endpoint 0's, and one for each HID interface, or the stick's two).
/// Then the stick's (xhci/stick.rs): a page for Bulk-Only's wrappers, and the window it reads
/// into, shared with the one it serves.
const P_BASE: usize = 0;
const P_COMMANDS: usize = 1;
const P_EVENTS: usize = 2;
const P_INPUT: usize = 3;
const P_CONTROL: usize = 4;
const P_DEVICES: usize = 5;
const P_BOT: usize = P_DEVICES + 2 * MOST_DEVICES;
const P_WINDOW: usize = P_BOT + 1;
/// And the pages the kernel's log is copied into, to be written on the stick (P2).
const P_LOG: usize = P_WINDOW + WINDOW_PAGES as usize;
const LOG_PAGES: usize = 8;
const DMA_PAGES: usize = P_LOG + LOG_PAGES;
const SCRATCH_LIST: u64 = 0x800;
const ERST: u64 = 0xc00;
/// A ring's TRBs on a device's ring page (the last of each is the link back).
const RING_TRBS: usize = 64;
/// Where a device's reports' buffers start on its first page, and the room for each interface.
const BUFFERS: u64 = 2048;
const BUFFERS_EACH: u64 = 640;
const MOST_BUFFERS: usize = 8;
/// Ticks between two looks at the event ring (a tick is about half a millisecond).
const LOOK_EVERY: u64 = 8;
const TICKS_PER_MS: u64 = 2;

// Capability registers.
const CAPLENGTH: u64 = 0x00;
const HCSPARAMS1: u64 = 0x04;
const HCSPARAMS2: u64 = 0x08;
const HCCPARAMS1: u64 = 0x10;
const DBOFF: u64 = 0x14;
const RTSOFF: u64 = 0x18;
// Operational registers.
const USBCMD: u64 = 0x00;
const USBSTS: u64 = 0x04;
const PAGESIZE: u64 = 0x08;
const CRCR: u64 = 0x18;
const DCBAAP: u64 = 0x30;
const CONFIG: u64 = 0x38;
const PORTS: u64 = 0x400;
// Interrupter 0's registers, in the runtime ones.
/// D3: its management (IP, write 1 to clear; IE) and moderation.
const IMAN: u64 = 0x20;
const IMAN_IP: u32 = 1;
const IMAN_IE: u32 = 1 << 1;
const ERSTSZ: u64 = 0x28;
const ERSTBA: u64 = 0x30;
const ERDP: u64 = 0x38;

const CMD_RUN: u32 = 1;
const CMD_RESET: u32 = 2;
/// D3: the controller's interrupts on (USBCMD), and its event-interrupt flag (USBSTS, write 1 to
/// clear).
const CMD_INTE: u32 = 1 << 2;
const STS_EINT: u32 = 1 << 3;
const STS_HALTED: u32 = 1;
const STS_NOT_READY: u32 = 1 << 11;

// PORTSC.
const PORT_CONNECTED: u32 = 1;
const PORT_ENABLED: u32 = 1 << 1;
const PORT_RESET: u32 = 1 << 4;
const PORT_POWER: u32 = 1 << 9;
const PORT_RESET_CHANGE: u32 = 1 << 21;
/// The bits that read as they are written (Linux's XHCI_PORT_RO | XHCI_PORT_RWS): writing
/// PORTSC with only these leaves the port as it is.
const PORT_KEEP: u32 = 1 | 1 << 3 | 0xf << 10 | 1 << 24 | 1 << 30 | 0xf << 5 | 1 << 9 | 3 << 14 | 7 << 25;
/// Its change bits, written 1 to clear.
const PORT_CHANGES: u32 = 0x7f << 17;

// TRB types.
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_DISABLE_SLOT: u32 = 10;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_EVALUATE_CONTEXT: u32 = 13;
const TRB_RESET_ENDPOINT: u32 = 14;
const TRB_SET_DEQUEUE: u32 = 16;
const TRB_TRANSFER: u32 = 32;
const TRB_COMMAND_DONE: u32 = 33;
const TRB_PORT_CHANGE: u32 = 34;
// TRB flags.
const TRB_TOGGLE: u32 = 1 << 1;
const TRB_SHORT_OK: u32 = 1 << 2;
const TRB_CHAIN: u32 = 1 << 4;
const TRB_IOC: u32 = 1 << 5;
const TRB_IMMEDIATE: u32 = 1 << 6;
const TRB_IN: u32 = 1 << 16;
// Completion codes.
const SUCCESS: u8 = 1;
const SHORT_PACKET: u8 = 13;
const TIMED_OUT: u8 = 0;

// USB requests and descriptors.
const GET_DESCRIPTOR: u8 = 6;
const SET_CONFIGURATION: u8 = 9;
const SET_IDLE: u8 = 0x0a;
const DESC_DEVICE: u16 = 1;
const DESC_CONFIG: u16 = 2;
const DESC_STRING: u16 = 3;
const DESC_REPORT: u16 = 0x22;
const CLASS_HID: u8 = 3;

fn read32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn write32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}
fn read64(at: u64) -> u64 {
    read32(at) as u64 | (read32(at + 4) as u64) << 32
}
fn write64(at: u64, v: u64) {
    write32(at, v as u32);
    write32(at + 4, (v >> 32) as u32);
}

fn say(text: &str) {
    write(&format!("xhci: {text}\n"));
}

fn fail(why: &str) -> ! {
    say(why);
    exit(1)
}

/// Waits about `ms` milliseconds.
fn wait_ms(ms: u64) {
    sleep_until(time() + ms * TICKS_PER_MS + 1);
}

/// Waits up to `ms` milliseconds for `done`: whether it came.
fn wait_for(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = time() + ms * TICKS_PER_MS;
    while !done() {
        if time() > end {
            return done();
        }
        yield_now();
    }
    true
}

/// A transfer or command ring: TRBs the driver writes and the controller reads, its last one
/// a link back to its first that toggles the cycle bit.
struct Ring {
    virt: u64,
    phys: u64,
    size: usize,
    next: usize,
    cycle: u32,
}

impl Ring {
    fn new(virt: u64, phys: u64, size: usize) -> Ring {
        unsafe { core::ptr::write_bytes(virt as *mut u8, 0, size * 16) };
        Ring { virt, phys, size, next: 0, cycle: 1 }
    }

    /// Writes one TRB, its control word (with the cycle bit, which gives it away) last: where it is.
    fn push(&mut self, parameter: u64, status: u32, control: u32) -> u64 {
        let at = self.virt + self.next as u64 * 16;
        let phys = self.phys + self.next as u64 * 16;
        write64(at, parameter);
        write32(at + 8, status);
        fence(Ordering::SeqCst);
        write32(at + 12, control | self.cycle);
        self.next += 1;
        if self.next == self.size - 1 {
            // A link in the middle of a chained transfer is part of it (xHCI 4.11.5.1).
            let link = self.virt + self.next as u64 * 16;
            write64(link, self.phys);
            write32(link + 8, 0);
            fence(Ordering::SeqCst);
            write32(link + 12, TRB_LINK << 10 | TRB_TOGGLE | (control & TRB_CHAIN) | self.cycle);
            self.next = 0;
            self.cycle ^= 1;
        }
        phys
    }

    /// Where the controller should go on from (Set TR Dequeue Pointer), with its cycle state.
    fn dequeue(&self) -> u64 {
        (self.phys + self.next as u64 * 16) | self.cycle as u64
    }
}

#[derive(Clone, Copy)]
struct Trb {
    parameter: u64,
    status: u32,
    control: u32,
}

impl Trb {
    fn kind(&self) -> u32 {
        self.control >> 10 & 0x3f
    }
    fn code(&self) -> u8 {
        (self.status >> 24) as u8
    }
    fn slot(&self) -> u8 {
        (self.control >> 24) as u8
    }
    fn endpoint(&self) -> u8 {
        (self.control >> 16 & 0x1f) as u8
    }
}

/// A HID interface: its endpoint, ring and buffers, and what it says.
struct Hid {
    /// Its number for the kernel.
    number: u8,
    dci: u8,
    ring: Ring,
    max_packet: u32,
    /// Its buffers, here and for the controller.
    buffers: (u64, u64),
    count: usize,
    /// The transfers given to the controller, oldest first: where each TRB is, and its buffer.
    pending: Vec<(u64, usize)>,
    /// Errors in a row on its endpoint, and the reports it gave.
    errors: u32,
    reports: u64,
    device: hid::Device,
}

/// A device, at its place among MOST_DEVICES (which says its pages).
struct Usb {
    slot: u8,
    port: u8,
    ep0: Ring,
    hids: Vec<Hid>,
}

/// What a device's descriptors say of one HID interface.
struct HidInterface {
    number: u8,
    /// Its HID descriptor's bcdHID: evdev's version of it, as Linux's usbhid gives it.
    version: u16,
    report_length: u16,
    endpoint: u8,
    max_packet: u32,
    interval: u8,
}

struct Xhci {
    op: u64,
    run: u64,
    doorbells: u64,
    ports: u8,
    context: u64,
    virt: [u64; DMA_PAGES],
    phys: [u64; DMA_PAGES],
    commands: Ring,
    /// The event ring: where the driver is in it, and the cycle state it expects.
    event_next: usize,
    event_cycle: u32,
    devices: [Option<Usb>; MOST_DEVICES],
    /// A port changed: look at all of them.
    rescan: bool,
    /// Ports whose device was let go (not HID, or it failed), until it is unplugged.
    let_go: Vec<u8>,
    /// Endpoints (slot, DCI) that stopped on an error, to go on.
    halted: Vec<(u8, u8)>,
    next_number: u8,
    /// D8: whether it was given the channels of a stick's file server (storage.rs), the stick it
    /// serves, its window for DMA, and the next stick's number.
    storage_lane: bool,
    stick: Option<storage::Stick>,
    window: Option<[u64; helix_user::block::WINDOW_PAGES as usize]>,
    next_stick: u32,
    /// Mejora 14: whether it takes a USB stick (STICK), the stick once it is set up, and the
    /// first byte after its registers (N5.5: where a driver stopped mid-request touches).
    /// (Named apart from D8's `stick`, which is a person's stick under /media: this one is the
    /// system's own disk, and only in mejora 14's boot from the stick.)
    takes_stick: bool,
    system_stick: Option<stick::Stick>,
    beyond: u64,
    /// D3: the controller's interrupts (interrupter 0), if it sends them.
    interrupts: Interrupts,
}

/// The bits of PORTSC to write to leave port `p` as it is, besides `bits`.
fn port_write(regs: u64, bits: u32) {
    let now = read32(regs);
    write32(regs, now & PORT_KEEP | bits);
}

/// UTF-16LE (a string descriptor's) as UTF-8.
fn utf16(bytes: &[u8]) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]]));
    char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect()
}

impl Xhci {
    /// Takes the controller from the firmware, resets it, and gives it its rings and contexts.
    fn start(takes_stick: bool) -> Xhci {
        let mut config = [0u8; 256];
        if device_config(DEVICE, &mut config) != 256 {
            fail("no controller");
        }
        if config[0x0b] != 0x0c || config[0x0a] != 0x03 || config[0x09] != 0x30 {
            fail("the device is not an xHCI controller");
        }
        let size = map_device(DEVICE, 0, DEVICE_AT);
        if size <= 0 {
            fail("cannot map the controller's registers");
        }
        let regs = DEVICE_AT;
        // D3: the controller's interrupts: MSI-X entry 0 (or its MSI), for interrupter 0. Never
        // a reason to fail: without them, it polls.
        let mut interrupts = Interrupts::with_entry_zero(DEVICE, &config, |bar| bar == 0);
        let cap = |at: u64| read32(regs + at);
        let op = regs + (cap(CAPLENGTH) & 0xff) as u64;
        let run = regs + (cap(RTSOFF) & !0x1f) as u64;
        let doorbells = regs + (cap(DBOFF) & !3) as u64;
        // HCIVERSION is the high half of the first word (read whole: a controller may take only
        // 32-bit reads).
        let version = cap(CAPLENGTH) >> 16;
        let (params1, params2, cparams1) = (cap(HCSPARAMS1), cap(HCSPARAMS2), cap(HCCPARAMS1));
        let slots = (params1 & 0xff).min(255) as u8;
        let ports = (params1 >> 24) as u8;
        let scratchpads = ((params2 >> 21 & 0x1f) << 5 | params2 >> 27) as usize;
        let context: u64 = if cparams1 & 1 << 2 != 0 { 64 } else { 32 };
        if read32(op + PAGESIZE) & 1 == 0 {
            fail("the controller does not take 4 KiB pages");
        }
        hand_over(regs, (cparams1 >> 16) as u64 * 4);

        // Stopped and reset first, then memory for it: the kernel lets go of the pages a driver
        // before this one had only now, when the controller can no longer write to them.
        write32(op + USBCMD, read32(op + USBCMD) & !CMD_RUN);
        if !wait_for(100, || read32(op + USBSTS) & STS_HALTED != 0) {
            fail("the controller did not stop");
        }
        write32(op + USBCMD, CMD_RESET);
        if !wait_for(1000, || read32(op + USBCMD) & CMD_RESET == 0 && read32(op + USBSTS) & STS_NOT_READY == 0) {
            fail("the controller did not reset");
        }
        let mut phys = [0u64; DMA_PAGES];
        if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
            fail("no pages for DMA");
        }
        let mut virt = [0u64; DMA_PAGES];
        for (i, v) in virt.iter_mut().enumerate() {
            *v = DMA_AT + i as u64 * 4096;
        }
        if cparams1 & 1 == 0 && phys.iter().any(|p| *p >> 32 != 0) {
            fail("the controller takes 32-bit addresses only, and its pages are above 4 GiB");
        }
        let base = virt[P_BASE];
        if scratchpads > 0 {
            let mut pages = [0u64; 64];
            if scratchpads > pages.len() || dma(DEVICE, SCRATCH_AT, &mut pages[..scratchpads]) != scratchpads as i64 {
                fail(&format!("cannot give the controller its {scratchpads} scratchpads"));
            }
            for (i, p) in pages[..scratchpads].iter().enumerate() {
                write64(base + SCRATCH_LIST + i as u64 * 8, *p);
            }
            write64(base, phys[P_BASE] + SCRATCH_LIST);
        }
        write32(op + CONFIG, slots as u32);
        write64(op + DCBAAP, phys[P_BASE]);
        let commands = Ring::new(virt[P_COMMANDS], phys[P_COMMANDS], 256);
        write64(op + CRCR, phys[P_COMMANDS] | 1);
        // One segment of 256 events; its table goes last, which starts the ring.
        write64(base + ERST, phys[P_EVENTS]);
        write32(base + ERST + 8, 256);
        write32(run + ERSTSZ, 1);
        write64(run + ERDP, phys[P_EVENTS]);
        write64(run + ERSTBA, phys[P_BASE] + ERST);
        // D3: interrupter 0 interrupts (IE), and the controller does (INTE), if the message is in
        // place; otherwise neither, and the driver polls.
        interrupts.set_on(interrupts.ready());
        if interrupts.on() {
            write32(run + IMAN, IMAN_IE | IMAN_IP);
        }
        write32(op + USBCMD, CMD_RUN | if interrupts.on() { CMD_INTE } else { 0 });
        if !wait_for(100, || read32(op + USBSTS) & STS_HALTED == 0) {
            fail("the controller did not start");
        }
        for p in 0..ports as u64 {
            let portsc = op + PORTS + p * 16;
            if read32(portsc) & PORT_POWER == 0 {
                port_write(portsc, PORT_POWER);
            }
        }
        let id = |at: usize| u16::from_le_bytes([config[at], config[at + 1]]);
        say(&format!(
            "controller {:04x}:{:04x}, xHCI {}.{}, {ports} ports, {slots} slots, contexts of {context} bytes, {scratchpads} scratchpads",
            id(0),
            id(2),
            version >> 8,
            version >> 4 & 0xf
        ));
        Xhci {
            op,
            run,
            doorbells,
            ports,
            context,
            virt,
            phys,
            commands,
            event_next: 0,
            event_cycle: 1,
            devices: Default::default(),
            rescan: true,
            let_go: Vec::new(),
            halted: Vec::new(),
            next_number: 0,
            // D8: no capability in the slot of the stick's requests gives BAD_CAP.
            storage_lane: helix_user::try_receive(storage::REQUESTS, &mut [0u8; 64]).len != helix_user::error::BAD_CAP,
            stick: None,
            window: None,
            next_stick: 1,
            takes_stick,
            system_stick: None,
            beyond: DEVICE_AT + size as u64,
            interrupts,
        }
    }

    /// D3: waits for the controller's next interrupt, `until` at most (without interrupts, as
    /// before: sleeping until then). Its flags are cleared first, so that the next event
    /// interrupts again (xHCI 1.2, 4.17.2: IP and EINT, written 1).
    fn wait_until(&self, until: u64) {
        if self.interrupts.on() {
            write32(self.op + USBSTS, STS_EINT);
            write32(self.run + IMAN, IMAN_IE | IMAN_IP);
        }
        self.interrupts.wait_until(until);
    }

    /// D3: as `wait_until`, a tick at most; without interrupts, the turn given up, as before.
    fn wait_a_little(&self) {
        if self.interrupts.on() {
            self.wait_until(time() + 1);
        } else {
            yield_now();
        }
    }

    fn portsc(&self, port: u8) -> u64 {
        self.op + PORTS + (port as u64 - 1) * 16
    }

    /// The next event, if there is one.
    fn next_event(&mut self) -> Option<Trb> {
        let at = self.virt[P_EVENTS] + self.event_next as u64 * 16;
        let control = read32(at + 12);
        if control & 1 != self.event_cycle {
            return None;
        }
        fence(Ordering::SeqCst);
        let trb = Trb { parameter: read64(at), status: read32(at + 8), control };
        self.event_next += 1;
        if self.event_next == 256 {
            self.event_next = 0;
            self.event_cycle ^= 1;
        }
        // Where it is now, and the handler's busy bit cleared.
        write64(self.run + ERDP, (self.phys[P_EVENTS] + self.event_next as u64 * 16) | 1 << 3);
        Some(trb)
    }

    /// Waits up to `ms` for the event `wanted` says it is; every other one that comes is dealt
    /// with meanwhile.
    fn wait_event(&mut self, ms: u64, wanted: impl Fn(&Trb) -> bool) -> Option<Trb> {
        let end = time() + ms * TICKS_PER_MS;
        loop {
            while let Some(trb) = self.next_event() {
                if wanted(&trb) {
                    return Some(trb);
                }
                self.other(trb);
            }
            if time() > end {
                return None;
            }
            self.wait_a_little();
        }
    }

    /// A command, done: its completion code and its slot.
    fn command(&mut self, parameter: u64, control: u32) -> (u8, u8) {
        let at = self.commands.push(parameter, 0, control);
        write32(self.doorbells, 0);
        match self.wait_event(2000, |t| t.kind() == TRB_COMMAND_DONE && t.parameter == at) {
            Some(t) => (t.code(), t.slot()),
            None => (TIMED_OUT, 0),
        }
    }

    /// The input context, empty, with these contexts to add.
    fn input_context(&mut self, add: u32) -> u64 {
        let ctx = self.virt[P_INPUT];
        unsafe { core::ptr::write_bytes(ctx as *mut u8, 0, 4096) };
        write32(ctx + 4, add);
        ctx
    }

    /// The context of DCI `dci` in the input context: 0 the slot's, 1 endpoint 0's, and so on.
    fn input_at(&self, dci: u64) -> u64 {
        self.virt[P_INPUT] + (dci + 1) * self.context
    }

    /// A control transfer on endpoint 0 of device `d`, with what it carries in the control page:
    /// done, or its completion code.
    fn control(&mut self, d: usize, kind: u8, request: u8, value: u16, index: u16, length: u16) -> Result<(), u8> {
        let input = kind & 0x80 != 0;
        let usb = self.devices[d].as_mut().expect("a device");
        let setup =
            kind as u64 | (request as u64) << 8 | (value as u64) << 16 | (index as u64) << 32 | (length as u64) << 48;
        let transfer = if length == 0 {
            0
        } else if input {
            3
        } else {
            2
        };
        usb.ep0.push(setup, 8, TRB_SETUP << 10 | TRB_IMMEDIATE | transfer << 16);
        if length > 0 {
            usb.ep0.push(self.phys[P_CONTROL], length as u32, TRB_DATA << 10 | if input { TRB_IN } else { 0 });
        }
        let status_in = length == 0 || !input;
        usb.ep0.push(0, 0, TRB_STATUS << 10 | TRB_IOC | if status_in { TRB_IN } else { 0 });
        let slot = usb.slot;
        write32(self.doorbells + slot as u64 * 4, 1);
        let done = self.wait_event(1000, |t| t.kind() == TRB_TRANSFER && t.slot() == slot && t.endpoint() == 1);
        match done.map(|t| t.code()) {
            Some(SUCCESS | SHORT_PACKET) => Ok(()),
            code => {
                let code = code.unwrap_or(TIMED_OUT);
                self.recover(d, 1);
                Err(code)
            }
        }
    }

    /// An endpoint that stopped on an error goes on from the end of its ring.
    fn recover(&mut self, d: usize, dci: u8) {
        let Some(usb) = self.devices[d].as_ref() else { return };
        let slot = usb.slot;
        let dequeue = if dci == 1 {
            usb.ep0.dequeue()
        } else {
            match usb.hids.iter().find(|h| h.dci == dci) {
                Some(h) => h.ring.dequeue(),
                None => return,
            }
        };
        let target = (dci as u32) << 16 | (slot as u32) << 24;
        self.command(0, TRB_RESET_ENDPOINT << 10 | target);
        self.command(dequeue, TRB_SET_DEQUEUE << 10 | target);
    }

    /// The first `n` bytes of the control page.
    fn control_bytes(&self, n: usize) -> Vec<u8> {
        let mut out = alloc::vec![0u8; n.min(4096)];
        for (i, b) in out.iter_mut().enumerate() {
            *b = unsafe { ((self.virt[P_CONTROL] + i as u64) as *const u8).read_volatile() };
        }
        out
    }

    fn descriptor(&mut self, d: usize, kind: u8, which: u16, index: u16, length: u16) -> Result<Vec<u8>, u8> {
        unsafe { core::ptr::write_bytes(self.virt[P_CONTROL] as *mut u8, 0, 4096) };
        self.control(d, kind, GET_DESCRIPTOR, which, index, length)?;
        Ok(self.control_bytes(length as usize))
    }

    /// String descriptor `index` in language `language`, or none.
    fn string(&mut self, d: usize, index: u8, language: u16) -> Option<String> {
        if index == 0 {
            return None;
        }
        let s = self.descriptor(d, 0x80, DESC_STRING << 8 | index as u16, language, 255).ok()?;
        let n = (s[0] as usize).min(s.len());
        (n >= 2 && s[1] == 3).then(|| utf16(&s[2..n]))
    }

    /// Everything that is not what the driver waits for: reports, ports that changed.
    fn other(&mut self, trb: Trb) {
        match trb.kind() {
            TRB_PORT_CHANGE => self.rescan = true,
            TRB_TRANSFER => self.transfer(trb),
            _ => {}
        }
    }

    /// A report of a HID interface, or an error on its endpoint.
    fn transfer(&mut self, trb: Trb) {
        let (slot, dci) = (trb.slot(), trb.endpoint());
        let Some(d) = self.devices.iter().position(|u| u.as_ref().is_some_and(|u| u.slot == slot)) else { return };
        let usb = self.devices[d].as_mut().unwrap();
        let Some(h) = usb.hids.iter_mut().position(|h| h.dci == dci) else { return };
        let hid = &mut usb.hids[h];
        if !matches!(trb.code(), SUCCESS | SHORT_PACKET) {
            // Its endpoint stopped: it goes on from the main loop, not from here, where a command
            // may be waited for.
            say(&format!("slot {slot}, endpoint {dci}: completion code {}", trb.code()));
            hid.pending.clear();
            hid.errors += 1;
            if !self.halted.contains(&(slot, dci)) {
                self.halted.push((slot, dci));
            }
            return;
        }
        hid.errors = 0;
        let Some(k) = hid.pending.iter().position(|p| p.0 == trb.parameter) else {
            say(&format!("slot {slot}, endpoint {dci}: an event of a transfer it did not give ({:#x})", trb.parameter));
            return;
        };
        let (_, buffer) = hid.pending.remove(k);
        let length = hid.max_packet.saturating_sub(trb.status & 0xff_ffff) as usize;
        let at = hid.buffers.0 + (buffer as u64) * hid.max_packet as u64;
        let mut report = [0u8; 640];
        for (i, b) in report[..length].iter_mut().enumerate() {
            *b = unsafe { ((at + i as u64) as *const u8).read_volatile() };
        }
        let events = hid.device.report(&report[..length]);
        if hid.reports == 0 {
            say(&format!("device {}: its first report, {length} bytes: {} events", hid.number, events.len()));
        }
        hid.reports += 1;
        let number = hid.number;
        // The buffer goes back to the controller.
        let trb_at = hid.ring.push(hid.buffers.1 + buffer as u64 * hid.max_packet as u64, hid.max_packet, NORMAL_IN);
        hid.pending.push((trb_at, buffer));
        write32(self.doorbells + slot as u64 * 4, dci as u32);
        for chunk in events.chunks(input::MOST_EVENTS) {
            let mut m = [0u8; 64];
            input::events_header(&mut m, number, chunk.len());
            for (i, (kind, code, value)) in chunk.iter().enumerate() {
                let at = input::HEADER + i * input::EVENT;
                m[at..at + 2].copy_from_slice(&kind.to_le_bytes());
                m[at + 2..at + 4].copy_from_slice(&code.to_le_bytes());
                m[at + 4..at + 8].copy_from_slice(&value.to_le_bytes());
            }
            send(EVENTS, &m[..input::HEADER + chunk.len() * input::EVENT]);
        }
    }

    /// Gives every buffer of HID interface `h` of device `d` to the controller.
    fn queue(&mut self, d: usize, h: usize) {
        let usb = self.devices[d].as_mut().unwrap();
        let slot = usb.slot;
        let hid = &mut usb.hids[h];
        for b in 0..hid.count {
            let at = hid.ring.push(hid.buffers.1 + b as u64 * hid.max_packet as u64, hid.max_packet, NORMAL_IN);
            hid.pending.push((at, b));
        }
        write32(self.doorbells + slot as u64 * 4, hid.dci as u32);
    }

    /// The endpoints that stopped on an error go on, if their device is still there; one that
    /// fails too often in a row is left stopped.
    fn go_on(&mut self) {
        while let Some((slot, dci)) = self.halted.pop() {
            let Some(d) = self.devices.iter().position(|u| u.as_ref().is_some_and(|u| u.slot == slot)) else {
                continue;
            };
            let usb = self.devices[d].as_ref().unwrap();
            if read32(self.portsc(usb.port)) & PORT_CONNECTED == 0 {
                continue;
            }
            let Some(h) = usb.hids.iter().position(|h| h.dci == dci) else { continue };
            if usb.hids[h].errors > 16 {
                say(&format!("slot {slot}, endpoint {dci}: left stopped after {} errors", usb.hids[h].errors));
                continue;
            }
            self.recover(d, dci);
            self.queue(d, h);
        }
    }

    /// Looks at every port: what was plugged in is set up, what went is forgotten.
    fn scan(&mut self) {
        self.rescan = false;
        for port in 1..=self.ports {
            let portsc = self.portsc(port);
            let status = read32(portsc);
            if status & PORT_CHANGES != 0 {
                port_write(portsc, status & PORT_CHANGES);
            }
            let known = self.devices.iter().position(|u| u.as_ref().is_some_and(|u| u.port == port));
            let connected = status & PORT_CONNECTED != 0;
            if !connected {
                self.let_go.retain(|p| *p != port);
            }
            match (connected, known) {
                (true, None) if !self.let_go.contains(&port) => {
                    if !self.plugged(port) {
                        self.let_go.push(port);
                    }
                }
                (false, Some(d)) => self.unplugged(d),
                _ => {}
            }
        }
    }

    fn unplugged(&mut self, d: usize) {
        self.stick_gone(d);
        let Some(usb) = self.devices[d].take() else { return };
        if self.system_stick.as_ref().is_some_and(|s| s.slot == usb.slot) {
            // The disk went: nothing can be served any more.
            fail("the stick was unplugged");
        }
        self.command(0, TRB_DISABLE_SLOT << 10 | (usb.slot as u32) << 24);
        write64(self.virt[P_BASE] + usb.slot as u64 * 8, 0);
        for h in &usb.hids {
            send(EVENTS, &input::gone(h.number));
        }
        say(&format!("port {}: unplugged (slot {})", usb.port, usb.slot));
    }

    /// A device on port `port`: reset, addressed, its descriptors read, and its HID interfaces
    /// configured: whether it is kept. One that is not HID is let go.
    fn plugged(&mut self, port: u8) -> bool {
        let Some(place) = (0..MOST_DEVICES).find(|p| self.devices[*p].is_none()) else {
            say(&format!("port {port}: no room for another device"));
            return false;
        };
        let portsc = self.portsc(port);
        // Reset (a USB 2 port is enabled only so; a USB 3 one gets a hot reset).
        port_write(portsc, PORT_RESET);
        if !wait_for(500, || read32(portsc) & PORT_RESET_CHANGE != 0) {
            say(&format!("port {port}: its reset did not end"));
            return false;
        }
        port_write(portsc, PORT_RESET_CHANGE);
        wait_ms(10);
        let status = read32(portsc);
        if status & PORT_ENABLED == 0 || status & PORT_CONNECTED == 0 {
            say(&format!("port {port}: not enabled after its reset"));
            return false;
        }
        let speed = (status >> 10 & 0xf) as u8;
        let (code, slot) = self.command(0, TRB_ENABLE_SLOT << 10);
        if code != SUCCESS || slot == 0 {
            say(&format!("port {port}: no slot (completion code {code})"));
            return false;
        }
        let out = self.virt[P_DEVICES + 2 * place];
        let rings = self.virt[P_DEVICES + 2 * place + 1];
        let rings_phys = self.phys[P_DEVICES + 2 * place + 1];
        unsafe { core::ptr::write_bytes(out as *mut u8, 0, 4096) };
        write64(self.virt[P_BASE] + slot as u64 * 8, self.phys[P_DEVICES + 2 * place]);
        let ep0 = Ring::new(rings, rings_phys, RING_TRBS);
        let ep0_at = ep0.phys;
        self.devices[place] = Some(Usb { slot, port, ep0, hids: Vec::new() });
        match self.set_up(place, port, speed, ep0_at) {
            Ok(said) => {
                say(&format!("port {port}: {said}"));
                true
            }
            Err(why) => {
                say(&format!("port {port}: {why}; let go"));
                self.devices[place] = None;
                self.command(0, TRB_DISABLE_SLOT << 10 | (slot as u32) << 24);
                write64(self.virt[P_BASE] + slot as u64 * 8, 0);
                false
            }
        }
    }

    fn set_up(&mut self, d: usize, port: u8, speed: u8, ep0_at: u64) -> Result<String, String> {
        let slot = self.devices[d].as_ref().unwrap().slot;
        let target = (slot as u32) << 24;
        let mut packet: u32 = match speed {
            1 | 2 => 8,
            3 => 64,
            _ => 512,
        };
        // Address Device: the slot's context and endpoint 0's.
        self.input_context(0b11);
        let (slot_ctx, ep0_ctx) = (self.input_at(0), self.input_at(1));
        write32(slot_ctx, (speed as u32) << 20 | 1 << 27);
        write32(slot_ctx + 4, (port as u32) << 16);
        write32(ep0_ctx + 4, 3 << 1 | 4 << 3 | packet << 16);
        write64(ep0_ctx + 8, ep0_at | 1);
        write32(ep0_ctx + 16, 8);
        let (code, _) = self.command(self.phys[P_INPUT], TRB_ADDRESS_DEVICE << 10 | target);
        if code != SUCCESS {
            return Err(format!("Address Device failed (completion code {code})"));
        }
        // Its endpoint 0's packet size, then the whole device descriptor.
        let first =
            self.descriptor(d, 0x80, DESC_DEVICE << 8, 0, 8).map_err(|c| format!("no device descriptor ({c})"))?;
        let told = if speed >= 4 { 1u32 << first[7].min(15) } else { first[7] as u32 };
        if told != packet && told >= 8 {
            packet = told;
            self.input_context(0b10);
            write32(self.input_at(1) + 4, 3 << 1 | 4 << 3 | packet << 16);
            let (code, _) = self.command(self.phys[P_INPUT], TRB_EVALUATE_CONTEXT << 10 | target);
            if code != SUCCESS {
                return Err(format!("Evaluate Context failed (completion code {code})"));
            }
        }
        let dev =
            self.descriptor(d, 0x80, DESC_DEVICE << 8, 0, 18).map_err(|c| format!("no device descriptor ({c})"))?;
        let u16_at = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let (vendor, product) = (u16_at(&dev, 8), u16_at(&dev, 10));
        let head = self.descriptor(d, 0x80, DESC_CONFIG << 8, 0, 9).map_err(|c| format!("no configuration ({c})"))?;
        let total = u16_at(&head, 2).clamp(9, 4096);
        let config =
            self.descriptor(d, 0x80, DESC_CONFIG << 8, 0, total).map_err(|c| format!("no configuration ({c})"))?;
        let interfaces = hid_interfaces(&config, speed);
        // Mejora 14: not HID, but the stick, if this driver takes one and has none yet.
        if interfaces.is_empty()
            && self.takes_stick
            && self.system_stick.is_none()
            && let Some(f) = stick::interface(&config)
        {
            return self.set_up_stick(d, port, speed, &config, f);
        }
        // D8: a person's USB stick (any other, or every one when this driver takes none).
        if let Some(found) = storage::interface(&config) {
            return self.stick_set_up(d, port, speed, vendor, product, &config, found);
        }
        if interfaces.is_empty() {
            return Err(format!("{vendor:04x}:{product:04x}, of class {:02x}, has no HID interface", dev[4]));
        }
        // Its name as Linux's usbhid makes it: the maker's, then the product's.
        let language = self.descriptor(d, 0x80, DESC_STRING << 8, 0, 4).ok().map_or(0x0409, |s| u16_at(&s, 2));
        let maker = self.string(d, dev[14], language);
        let made = self.string(d, dev[15], language);
        let name = match (maker, made) {
            (Some(a), Some(b)) => format!("{a} {b}"),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => format!("HID {vendor:04x}:{product:04x}"),
        };
        self.control(d, 0x00, SET_CONFIGURATION, config[5] as u16, 0, 0)
            .map_err(|c| format!("Set Configuration failed ({c})"))?;

        // Each HID interface: its report descriptor, then an endpoint for its reports.
        let mut said = format!("{name:?} ({vendor:04x}:{product:04x}), speed {speed}, slot {slot}");
        let mut hids = Vec::new();
        for (i, f) in interfaces.iter().take(MOST_HID).enumerate() {
            let bytes = match self.descriptor(d, 0x81, DESC_REPORT << 8, f.number as u16, f.report_length.min(4096)) {
                Ok(b) => b,
                Err(c) => {
                    said += &format!("; interface {}: no report descriptor ({c})", f.number);
                    continue;
                }
            };
            let device = match hid::parse(&bytes) {
                Ok(dev) if dev.useful() => dev,
                Ok(_) => continue,
                Err(why) => {
                    said += &format!("; interface {}: {why}", f.number);
                    continue;
                }
            };
            if f.max_packet as u64 > BUFFERS_EACH || f.max_packet == 0 {
                said += &format!("; interface {}: reports of {} bytes", f.number, f.max_packet);
                continue;
            }
            // Idle 0: a report only when something changes (as usbhid asks; some refuse it).
            let _ = self.control(d, 0x21, SET_IDLE, 0, f.number as u16, 0);
            let dci = (f.endpoint & 0xf) * 2 + 1;
            let page = P_DEVICES + 2 * d;
            let ring = Ring::new(
                self.virt[page + 1] + (i as u64 + 1) * 1024,
                self.phys[page + 1] + (i as u64 + 1) * 1024,
                RING_TRBS,
            );
            let at = BUFFERS + i as u64 * BUFFERS_EACH;
            let count = ((BUFFERS_EACH / f.max_packet as u64) as usize).min(MOST_BUFFERS);
            let number = self.next_number;
            self.next_number = self.next_number.wrapping_add(1);
            said += &format!("; interface {} as device {number}", f.number);
            hids.push((
                Hid {
                    number,
                    dci,
                    ring,
                    max_packet: f.max_packet,
                    buffers: (self.virt[page] + at, self.phys[page] + at),
                    count,
                    pending: Vec::new(),
                    errors: 0,
                    reports: 0,
                    device,
                },
                f.interval,
                f.version,
            ));
        }
        if hids.is_empty() {
            return Err(said + ": nothing it says is taken");
        }
        // Configure Endpoint: one interrupt endpoint (IN) for each.
        let add = hids.iter().fold(1u32, |a, (h, _, _)| a | 1 << h.dci);
        let last = hids.iter().map(|(h, _, _)| h.dci).max().unwrap();
        self.input_context(add);
        write32(self.input_at(0), (speed as u32) << 20 | (last as u32) << 27);
        write32(self.input_at(0) + 4, (port as u32) << 16);
        for (h, interval, _) in &hids {
            let ctx = self.input_at(h.dci as u64);
            write32(ctx, (*interval as u32) << 16);
            write32(ctx + 4, 3 << 1 | 7 << 3 | h.max_packet << 16);
            write64(ctx + 8, h.ring.phys | 1);
            write32(ctx + 16, h.max_packet | h.max_packet << 16);
        }
        let (code, _) = self.command(self.phys[P_INPUT], TRB_CONFIGURE_ENDPOINT << 10 | target);
        if code != SUCCESS {
            return Err(format!("{said}: Configure Endpoint failed (completion code {code})"));
        }
        // The kernel is told what each is, and then its reports are asked for.
        for (h, _, version) in hids {
            let (m, n) = input::name(h.number, name.as_bytes());
            send(EVENTS, &m[..n]);
            send(EVENTS, &input::keys(h.number, 0, &h.device.keys));
            send(EVENTS, &input::keys(h.number, 1, &h.device.keys));
            send(EVENTS, &input::hello(h.number, &h.device.identity(vendor, product, version)));
            let usb = self.devices[d].as_mut().unwrap();
            usb.hids.push(h);
            let k = usb.hids.len() - 1;
            self.queue(d, k);
        }
        Ok(said)
    }
}

/// A Normal TRB for a report: done or short, it says so.
const NORMAL_IN: u32 = TRB_NORMAL << 10 | TRB_IOC | TRB_SHORT_OK;

/// The HID interfaces of a configuration descriptor (alternate setting 0), each with its first
/// interrupt IN endpoint and its interval as the controller counts it (xHCI 6.2.3.6, as Linux's
/// xhci_get_endpoint_interval). The HID descriptor may come before its endpoints or after them.
fn hid_interfaces(config: &[u8], speed: u8) -> Vec<HidInterface> {
    let mut out: Vec<HidInterface> = Vec::new();
    let mut current: Option<HidInterface> = None;
    let done = |f: Option<HidInterface>, out: &mut Vec<HidInterface>| {
        if let Some(f) = f
            && f.report_length > 0
            && f.endpoint != 0
        {
            out.push(f);
        }
    };
    let mut at = 0;
    while at + 2 <= config.len() {
        let (n, kind) = (config[at] as usize, config[at + 1]);
        if n < 2 || at + n > config.len() {
            break;
        }
        let d = &config[at..at + n];
        match kind {
            4 if n >= 9 => {
                done(current.take(), &mut out);
                if d[3] == 0 && d[5] == CLASS_HID {
                    current = Some(HidInterface {
                        number: d[2],
                        version: 0,
                        report_length: 0,
                        endpoint: 0,
                        max_packet: 0,
                        interval: 0,
                    });
                }
            }
            0x21 if n >= 9 => {
                if let Some(f) = current.as_mut() {
                    f.version = u16::from_le_bytes([d[2], d[3]]);
                    f.report_length = u16::from_le_bytes([d[7], d[8]]);
                }
            }
            5 if n >= 7 => {
                if let Some(f) = current.as_mut()
                    && f.endpoint == 0
                    && d[2] & 0x80 != 0
                    && d[3] & 3 == 3
                {
                    f.endpoint = d[2];
                    f.max_packet = u16::from_le_bytes([d[4], d[5]]) as u32 & 0x7ff;
                    f.interval = if speed >= 3 {
                        d[6].clamp(1, 16) - 1
                    } else {
                        let frames = 8 * d[6].max(1) as u32;
                        ((31 - frames.leading_zeros()) as u8).clamp(3, 10)
                    };
                }
            }
            _ => {}
        }
        at += n;
    }
    done(current, &mut out);
    out
}

/// USB Legacy Support (xHCI 7.1): the system's firmware lets go of the controller.
fn hand_over(regs: u64, first: u64) {
    let mut at = first;
    let mut seen = 0;
    while at != 0 && seen < 64 {
        let cap = read32(regs + at);
        if cap & 0xff == 1 {
            write32(regs + at, cap | 1 << 24);
            if !wait_for(1000, || read32(regs + at) & 1 << 16 == 0) {
                say("the firmware did not let go of the controller: taken anyway");
            }
            // Its SMIs off, and the ones that came cleared.
            let control = read32(regs + at + 4);
            write32(regs + at + 4, control & (7 << 1 | 0xff << 5 | 7 << 17) | 7 << 29);
        }
        let next = (cap >> 8 & 0xff) as u64 * 4;
        at = if next == 0 { 0 } else { at + next };
        seen += 1;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    if arg & input::start::ROGUE != 0 {
        // Not its own, and not its controller's: it is stopped here.
        let size = map_device(DEVICE, 0, DEVICE_AT);
        if size <= 0 {
            fail("cannot map the controller's registers");
        }
        let byte = unsafe { ((DEVICE_AT + size as u64) as *const u8).read_volatile() };
        exit(byte as u64);
    }
    let mut x = Xhci::start(arg & block::start::STICK != 0);
    // D8: a stick's requests come one after the other: for a while after one, it looks again at once.
    let mut busy = 0;
    loop {
        if x.rescan {
            x.scan();
        }
        if !x.halted.is_empty() {
            x.go_on();
        }
        let mut any = false;
        while let Some(trb) = x.next_event() {
            any = true;
            x.other(trb);
        }
        if x.serve_blocks() {
            any = true;
            busy = time() + 2 * TICKS_PER_MS;
        }
        // Mejora 14: the stick, opened once it is there, its requests answered, and the
        // kernel's log saved on it (P2).
        x.open_and_serve(arg);
        any |= x.serve();
        any |= x.save_log();
        if !any && !x.rescan {
            if time() < busy {
                x.wait_a_little();
            } else {
                // D3: until an event (its interrupt), LOOK_EVERY at most, as before.
                x.wait_until(time() + LOOK_EVERY);
            }
        }
    }
}

const _: () = assert!(DMA_PAGES <= 64); // what one `dma` call gives at most
const _: () = assert!(KEY_BITS == 96);
