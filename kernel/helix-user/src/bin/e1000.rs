//! A network card's driver for Intel's e1000 family (docs/ampliacion.md, D2): the 82540EM QEMU
//! gives a PC by default, the 82545EM, and the 82574L (e1000e) of q35, by Intel's 8254x
//! developer's manual, with the legacy descriptors all three have. A task in ring 3, as
//! virtio-net is (hito N15): the kernel gives it its card by a capability, its registers (BAR 0)
//! mapped here and pages for DMA whose physical addresses it is told. It does not wait for
//! interrupts: it polls its two rings and those `net` fills, and sleeps a tick whenever a look
//! found nothing to do.
//!
//! It shares with `net` the same pages, rings and buffers as virtio-net (net-protocol.rs), on the
//! same slots, so the stack does not know which card it has. Slot 0: the channel to `net`.
//! Slot 1: the card. Slot 2: the kernel's control channel (FAIL_AFTER), looked at once a pass.
//! A buffer keeps its frame HEADER bytes in, where virtio-net's header goes: the card sends
//! from there, and a received frame, which the card writes at the buffer's start, is moved
//! there before `net` sees it.
#![no_std]
#![no_main]

extern crate alloc;

#[path = "e1000/pch.rs"]
mod pch;

use core::sync::atomic::{Ordering, fence};

use helix_user::heap::Heap;

use helix_user::net::{self, FRAME_MAX, HEADER, RX_BUFFERS, SHARED_PAGES, TX_BUFFERS, control, start};
use helix_user::{
    device_config, dma, error, exit, map_device, share, sleep_until, time, try_receive, write, yield_now,
};

#[global_allocator]
static HEAP: Heap = Heap::new(0x1000_0000_0000);

const NET: u64 = 0;
const DEVICE: u64 = 1;
const CONTROL: u64 = 2;

/// Where its card's registers go, and its DMA pages: the receive ring, the send ring, then the
/// pages shared with `net`.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
const RX_RING_PAGE: usize = 0;
const TX_RING_PAGE: usize = 1;
const SHARED: usize = 2;
const DMA_PAGES: usize = SHARED + SHARED_PAGES as usize;
const _: () = assert!(DMA_PAGES <= 64); // what one `dma` call gives at most

/// Each ring's descriptors (16 bytes each, a multiple of 8): every buffer fits in one, with one
/// left empty, as the card needs to tell a full ring from an empty one.
const RING: u32 = 32;
const _: () = assert!(RX_BUFFERS < RING && TX_BUFFERS < RING && RING <= 256);

// The PCI ids: Intel, and the cards of the family it knows.
const INTEL: u16 = 0x8086;
const CARDS: [u16; 3] = [0x100e, 0x100f, 0x10d3];

// Registers (8254x manual, 13.4).
const CTRL: u64 = 0x0000;
const STATUS: u64 = 0x0008;
const EERD: u64 = 0x0014;
const ICR: u64 = 0x00c0;
const IMC: u64 = 0x00d8;
const RCTL: u64 = 0x0100;
const TCTL: u64 = 0x0400;
const TIPG: u64 = 0x0410;
const RDBAL: u64 = 0x2800;
const RDBAH: u64 = 0x2804;
const RDLEN: u64 = 0x2808;
const RDH: u64 = 0x2810;
const RDT: u64 = 0x2818;
const TDBAL: u64 = 0x3800;
const TDBAH: u64 = 0x3804;
const TDLEN: u64 = 0x3808;
const TDH: u64 = 0x3810;
const TDT: u64 = 0x3818;
const MTA: u64 = 0x5200;
const RAL0: u64 = 0x5400;
const RAH0: u64 = 0x5404;

const CTRL_ASDE: u32 = 1 << 5;
const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;
const CTRL_LRST: u32 = 1 << 3;
const CTRL_ILOS: u32 = 1 << 7;
const CTRL_VME: u32 = 1 << 30;
const CTRL_PHY_RST: u32 = 1 << 31;
const STATUS_LU: u32 = 1 << 1;
/// ampliacion.md, R1: timer ticks between looks at the link (about 50 ms).
const LINK_EVERY: u64 = 100;
const RAH_AV: u32 = 1 << 31;
// Receive: on, broadcasts taken, 2048-byte buffers (BSIZE 00), the CRC stripped.
const RCTL_EN: u32 = 1 << 1;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;
// Send: on, short frames padded, the collision threshold and distance of full duplex.
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT: u32 = 0x0f << 4;
const TCTL_COLD: u32 = 0x40 << 12;
const TIPG_COPPER: u32 = 10 | 8 << 10 | 6 << 20;

// Descriptors' bits: done, end of packet; and a send's command (end of packet, insert the FCS,
// report its status).
const DD: u8 = 1;
const EOP: u8 = 2;
const CMD_EOP: u8 = 1;
const CMD_IFCS: u8 = 2;
const CMD_RS: u8 = 8;

// The send ring's registers lie as the receive ring's do, from their base.
const _: () = assert!(TDBAH - TDBAL == RDBAH - RDBAL && TDLEN - TDBAL == RDLEN - RDBAL);
const _: () = assert!(TDH - TDBAL == RDH - RDBAL && TDT - TDBAL == RDT - RDBAL);

/// What a descriptor holds when it holds no buffer.
const NO_BUFFER: u32 = u32::MAX;

fn read32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn write32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}
fn write8(at: u64, v: u8) {
    unsafe { (at as *mut u8).write_volatile(v) }
}
fn write16(at: u64, v: u16) {
    unsafe { (at as *mut u16).write_volatile(v) }
}
fn write64(at: u64, v: u64) {
    write32(at, v as u32);
    write32(at + 4, (v >> 32) as u32);
}
fn read8(at: u64) -> u8 {
    unsafe { (at as *const u8).read_volatile() }
}
fn read16(at: u64) -> u16 {
    unsafe { (at as *const u16).read_volatile() }
}

fn fail(why: &str) -> ! {
    write(why);
    exit(1)
}

/// Touches the byte nobody has: the kernel stops it here.
fn trespass(beyond: u64) -> ! {
    let byte = unsafe { (beyond as *const u8).read_volatile() };
    exit(byte as u64)
}

/// The card's registers, mapped: where they are, the first byte after them, and whether it is an
/// I219 (mejora 14, e1000/pch.rs).
fn registers() -> (u64, u64, bool) {
    let mut config = [0u8; 256];
    if device_config(DEVICE, &mut config) != 256 {
        fail("e1000: no card");
    }
    let vendor = u16::from_le_bytes([config[0], config[1]]);
    let device = u16::from_le_bytes([config[2], config[3]]);
    let i219 = pch::CARDS.contains(&device);
    if vendor != INTEL || !(CARDS.contains(&device) || i219) {
        fail("e1000: the device is not a card of the e1000 family it knows");
    }
    let size = map_device(DEVICE, 0, DEVICE_AT);
    if size <= 0 {
        fail("e1000: cannot map the card's registers");
    }
    (DEVICE_AT, DEVICE_AT + size as u64, i219)
}

/// One ring of descriptors: its page here, its tail register, and which buffer each descriptor
/// holds. `next` is the next descriptor to look at for the card's work, `tail` the next to fill.
struct Ring {
    at: u64,
    tail_register: u64,
    next: u32,
    tail: u32,
    holds: [u32; RING as usize],
}

impl Ring {
    fn new(at: u64, tail_register: u64) -> Ring {
        Ring { at, tail_register, next: 0, tail: 0, holds: [NO_BUFFER; RING as usize] }
    }

    fn desc(&self, n: u32) -> u64 {
        self.at + n as u64 * 16
    }

    /// Room for one more: one descriptor always stays empty.
    fn has_room(&self) -> bool {
        (self.tail + 1) % RING != self.next
    }

    fn held(&self) -> bool {
        self.next != self.tail
    }

    /// The card's tail moves to where the driver filled up to.
    fn publish(&self) {
        fence(Ordering::SeqCst);
        write32(self.tail_register, self.tail);
    }
}

struct Driver {
    registers: u64,
    beyond: u64,
    rx: Ring,
    tx: Ring,
    /// The shared pages here (the control page first), and every DMA page on the bus.
    shared: u64,
    phys: [u64; DMA_PAGES],
    /// Which buffers the card holds, a bit each: what `net` hands back or asks to send is
    /// believed only for buffers that are its own.
    rx_device: u64,
    tx_device: u64,
    received: u64,
    sent: u64,
    dropped: u64,
    /// Frames handed to the card to send, and after how many to stop (0 is never).
    handed: u64,
    fail_after: u64,
    /// R1: the bytes of the frames received and handed to send.
    rx_bytes: u64,
    tx_bytes: u64,
}

/// The MAC address: in the first receive address register, which the card loads from its
/// EEPROM at reset; else from the EEPROM itself, by EERD (the 82540's layout).
fn mac_address(registers: u64) -> [u8; 6] {
    let (low, high) = (read32(registers + RAL0), read32(registers + RAH0));
    if high & RAH_AV != 0 {
        let l = low.to_le_bytes();
        let h = high.to_le_bytes();
        return [l[0], l[1], l[2], l[3], h[0], h[1]];
    }
    let mut mac = [0u8; 6];
    for word in 0..3u32 {
        write32(registers + EERD, word << 8 | 1);
        let mut turns = 0u32;
        let value = loop {
            let v = read32(registers + EERD);
            if v & 1 << 4 != 0 {
                break (v >> 16) as u16;
            }
            turns += 1;
            if turns > 1_000_000 {
                fail("e1000: the EEPROM did not answer");
            }
        };
        mac[word as usize * 2..word as usize * 2 + 2].copy_from_slice(&value.to_le_bytes());
    }
    mac
}

impl Driver {
    /// Resets the card, takes its MAC address, sets up both rings on fresh DMA pages, gives the
    /// card every receive buffer and turns receiving and sending on (8254x manual, 14).
    fn start(registers: u64, beyond: u64, fail_after: u64, i219: bool) -> (Driver, [u8; 6]) {
        write32(registers + IMC, u32::MAX);
        // Mejora 14: an I219 gets its PHY out of ULP and its MAC reset its own way (e1000/pch.rs).
        let before = if i219 {
            pch::reset(registers, |s| {
                write(s);
            })
        } else {
            None
        };
        if !i219 {
            write32(registers + CTRL, read32(registers + CTRL) | CTRL_RST);
        }
        let mut turns = 0u32;
        while read32(registers + CTRL) & CTRL_RST != 0 {
            turns += 1;
            if turns > 1_000_000 {
                fail("e1000: the card did not come out of its reset");
            }
            yield_now();
        }
        // No interrupts: the driver polls. Any the reset left pending go.
        write32(registers + IMC, u32::MAX);
        let _ = read32(registers + ICR);
        // Reset first, then memory for it: the kernel lets go of the pages a driver before this
        // one had only now, when the card can no longer write to them.
        let mut phys = [0u64; DMA_PAGES];
        if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
            fail("e1000: no pages for DMA");
        }
        let page = |n: usize| DMA_AT + n as u64 * 4096;
        for n in 0..SHARED {
            unsafe { core::ptr::write_bytes(page(n) as *mut u8, 0, 4096) };
        }
        let ctrl = read32(registers + CTRL) & !(CTRL_LRST | CTRL_PHY_RST | CTRL_ILOS | CTRL_VME);
        write32(registers + CTRL, ctrl | CTRL_SLU | CTRL_ASDE);
        // An I219 has no EERD: RAR0, else what RAR0 held before its reset.
        let mac = if i219 && read32(registers + RAH0) & RAH_AV == 0 {
            before.unwrap_or_else(|| fail("e1000: the I219 has no MAC address in RAR0"))
        } else {
            mac_address(registers)
        };
        // The card takes its own address, broadcasts, and no multicast.
        let l = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
        let h = u16::from_le_bytes([mac[4], mac[5]]) as u32;
        write32(registers + RAL0, l);
        write32(registers + RAH0, h | RAH_AV);
        for i in 0..128 {
            write32(registers + MTA + i * 4, 0);
        }
        let rx = Ring::new(page(RX_RING_PAGE), registers + RDT);
        let tx = Ring::new(page(TX_RING_PAGE), registers + TDT);
        for (ring, base) in [(RX_RING_PAGE, RDBAL), (TX_RING_PAGE, TDBAL)] {
            write32(registers + base, phys[ring] as u32);
            write32(registers + base + (RDBAH - RDBAL), (phys[ring] >> 32) as u32);
            write32(registers + base + (RDLEN - RDBAL), RING * 16);
            write32(registers + base + (RDH - RDBAL), 0);
            write32(registers + base + (RDT - RDBAL), 0);
        }
        let mut driver = Driver {
            registers,
            beyond,
            rx,
            tx,
            shared: page(SHARED),
            phys,
            rx_device: 0,
            tx_device: 0,
            received: 0,
            sent: 0,
            dropped: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            handed: 0,
            fail_after,
        };
        for buffer in 0..RX_BUFFERS {
            driver.give_rx(buffer);
        }
        driver.rx.publish();
        write32(registers + RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);
        write32(registers + TIPG, TIPG_COPPER);
        write32(registers + TCTL, TCTL_EN | TCTL_PSP | TCTL_CT | TCTL_COLD);
        (driver, mac)
    }

    /// Where `offset` of the shared pages is on the bus: buffers never cross a page.
    fn bus(&self, offset: usize) -> u64 {
        self.phys[SHARED + offset / 4096] + (offset % 4096) as u64
    }

    /// Receive buffer `buffer` goes to the card, which writes a frame at its start.
    fn give_rx(&mut self, buffer: u32) {
        let n = self.rx.tail;
        let desc = self.rx.desc(n);
        write64(desc, self.bus(net::rx_buffer(buffer)));
        write64(desc + 8, 0); // length, checksum, status, errors and special, all zero
        self.rx.holds[n as usize] = buffer;
        self.rx.tail = (n + 1) % RING;
        self.rx_device |= 1 << buffer;
    }

    /// One look at everything, as virtio-net's: received frames to `net`, buffers `net` is done
    /// with back to the card, frames `net` sends to the card, sent frames' buffers back to
    /// `net`. Says whether there was anything to do.
    fn pass(&mut self) -> bool {
        let base = self.shared as usize;
        let mut work = false;
        // Received: the descriptors the card is done with, in order.
        let mut gave_back = false;
        while self.rx.held() {
            let n = self.rx.next;
            let desc = self.rx.desc(n);
            let status = read8(desc + 12);
            if status & DD == 0 {
                break;
            }
            fence(Ordering::SeqCst); // the descriptor is read after the status that shows it
            work = true;
            let (len, errors) = (read16(desc + 8) as usize, read8(desc + 13));
            let buffer = self.rx.holds[n as usize];
            self.rx.holds[n as usize] = NO_BUFFER;
            self.rx.next = (n + 1) % RING;
            if buffer == NO_BUFFER {
                continue;
            }
            self.rx_device &= !(1 << buffer);
            self.received += 1;
            self.rx_bytes += len as u64;
            let whole = status & EOP != 0 && errors == 0 && (14..=FRAME_MAX).contains(&len);
            if whole {
                // Where `net` reads it: HEADER bytes in, as after virtio-net's header.
                let at = self.shared + net::rx_buffer(buffer) as u64;
                unsafe { core::ptr::copy(at as *const u8, (at + HEADER as u64) as *mut u8, len) };
            }
            if !whole || !net::RX_READY.push(base, buffer << 16 | len as u32) {
                self.dropped += 1;
                self.give_rx(buffer);
                gave_back = true;
            }
        }
        while self.rx.has_room() {
            let Some(buffer) = net::RX_FREE.pop(base) else { break };
            work = true;
            if buffer < RX_BUFFERS && self.rx_device & 1 << buffer == 0 {
                self.give_rx(buffer);
                gave_back = true;
            }
        }
        if gave_back {
            self.rx.publish();
        }
        // To send.
        let mut handed = false;
        while self.tx.has_room() {
            let Some(entry) = net::TX_READY.pop(base) else { break };
            work = true;
            let (buffer, length) = (entry >> 16, (entry & 0xffff) as usize);
            if buffer >= TX_BUFFERS || self.tx_device & 1 << buffer != 0 {
                continue; // not `net`'s to send
            }
            if length == 0 || length > FRAME_MAX {
                net::TX_FREE.push(base, buffer);
                continue;
            }
            let n = self.tx.tail;
            let desc = self.tx.desc(n);
            write64(desc, self.bus(net::tx_buffer(buffer) + HEADER));
            write16(desc + 8, length as u16);
            write8(desc + 10, 0);
            write8(desc + 11, CMD_EOP | CMD_IFCS | CMD_RS);
            write8(desc + 12, 0);
            write8(desc + 13, 0);
            write16(desc + 14, 0);
            self.tx.holds[n as usize] = buffer;
            self.tx.tail = (n + 1) % RING;
            self.tx_device |= 1 << buffer;
            handed = true;
            self.handed += 1;
            self.tx_bytes += length as u64;
            if self.handed == self.fail_after {
                // Stopped in the middle of traffic: the card has been told to send it.
                self.tx.publish();
                trespass(self.beyond);
            }
        }
        if handed {
            self.tx.publish();
        }
        // Sent: their buffers back to `net`.
        while self.tx.held() {
            let n = self.tx.next;
            let desc = self.tx.desc(n);
            if read8(desc + 12) & DD == 0 {
                break;
            }
            work = true;
            let buffer = self.tx.holds[n as usize];
            self.tx.holds[n as usize] = NO_BUFFER;
            self.tx.next = (n + 1) % RING;
            if buffer == NO_BUFFER {
                continue;
            }
            self.tx_device &= !(1 << buffer);
            self.sent += 1;
            // Never full: there are fewer send buffers than places in the ring.
            net::TX_FREE.push(base, buffer);
        }
        if work {
            self.counters();
        }
        work
    }

    fn counters(&self) {
        let at = self.shared + control::COUNTERS as u64;
        // One aligned store each, so that `net` never reads half a counter.
        for (i, v) in [self.received, self.sent, self.dropped].into_iter().enumerate() {
            unsafe { ((at + i as u64 * 8) as *mut u64).write_volatile(v) };
        }
        for (place, v) in [(control::RX_BYTES, self.rx_bytes), (control::TX_BYTES, self.tx_bytes)] {
            unsafe { ((self.shared + place as u64) as *mut u64).write_volatile(v) };
        }
    }

    fn link_up(&self) -> bool {
        read32(self.registers + STATUS) & STATUS_LU != 0
    }

    /// R1: whether the card has a link now, on the control page.
    fn link(&self) {
        unsafe { ((self.shared + control::LINK as u64) as *mut u32).write_volatile(self.link_up() as u32) };
    }
}

/// Its one line: "e1000: ready, MAC xx:xx:xx:xx:xx:xx, link up, start N".
fn say_ready(mac: &[u8; 6], up: bool, number: u32) {
    struct Line {
        buf: [u8; 80],
        len: usize,
    }
    impl core::fmt::Write for Line {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let n = s.len().min(self.buf.len() - self.len);
            self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
            self.len += n;
            Ok(())
        }
    }
    let mut line = Line { buf: [0; 80], len: 0 };
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "e1000: ready, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, link {}, start {number}",
            mac[0],
            mac[1],
            mac[2],
            mac[3],
            mac[4],
            mac[5],
            if up { "up" } else { "down" }
        ),
    );
    write(core::str::from_utf8(&line.buf[..line.len]).unwrap_or("e1000: ready"));
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let (registers, beyond, i219) = registers();
    if arg & start::ROGUE != 0 {
        // Not its own, and not its card's: it is stopped here.
        trespass(beyond);
    }
    let number = (arg & start::NUMBER) as u32;
    let fail_after = (arg & start::FAIL_AFTER) >> start::FAIL_AFTER_SHIFT;
    let (mut driver, mac) = Driver::start(registers, beyond, fail_after, i219);
    let shared = driver.shared;
    for (i, &b) in mac.iter().enumerate() {
        write8(shared + control::MAC as u64 + i as u64, b);
    }
    // The fourth counter, restarts seen: the keeper counts this driver's starts.
    unsafe { ((shared + control::COUNTERS as u64 + 24) as *mut u64).write_volatile(number as u64) };
    // R1: the link, on the control page before `net` sees it.
    driver.link();
    for buffer in 0..TX_BUFFERS {
        net::TX_FREE.push(shared as usize, buffer);
    }
    loop {
        match share(NET, &net::ready(number), shared, SHARED_PAGES, true) {
            0 => break,
            error::AGAIN => sleep_until(time() + 1), // `net` has not taken its messages yet
            _ => fail("e1000: cannot share its pages with net"),
        }
    }
    say_ready(&mac, driver.link_up(), number);
    driver.link();
    let mut look = time() + LINK_EVERY;
    let mut message = [0u8; 64];
    loop {
        if time() >= look {
            driver.link();
            look = time() + LINK_EVERY;
        }
        // The kernel's FAIL_AFTER (R1): counted from the frames handed so far.
        let got = try_receive(CONTROL, &mut message);
        if got.len >= 0
            && let Some(count) = net::read_fail_after(&message[..got.len as usize])
            && count > 0
        {
            driver.fail_after = driver.handed + count as u64;
        }
        if driver.pass() {
            yield_now();
        } else {
            sleep_until(time() + 1);
        }
    }
}
