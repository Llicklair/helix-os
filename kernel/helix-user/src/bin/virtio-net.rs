//! The network card's driver (hito N15): QEMU's virtio-net (virtio-net-pci, modern only), by
//! the virtio 1.0 specification (OASIS, 5.1), as a task in ring 3, as the disk's driver is. It
//! does not wait for interrupts: it polls its two queues and the rings `net` fills, and sleeps
//! a tick whenever a look found nothing to do.
//!
//! Slot 0: the channel to `net`, which gets READY with the pages they share (net-protocol.rs):
//! the control page, the receive buffers and the send buffers, all of them DMA pages the device
//! reads and writes. Frames never go as messages: the device writes received frames into the
//! receive buffers, reads the frames to send from the send buffers, and the control page's rings
//! say which buffer is whose. Slot 1: the device. Slot 2: the kernel's control channel, looked at
//! once a pass, without waiting.
//!
//! Started with ROGUE, it touches the byte after its device's registers, which is nobody's, and
//! is stopped there; with FAIL_AFTER n (its argument, or the kernel's FAIL_AFTER message), it
//! does the same right after it hands the device its n-th frame to send from then (R1: a
//! driver stopped in the middle of a download).
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use helix_user::net::{self, BUFFER, FRAME_MAX, HEADER, RX_BUFFERS, SHARED_PAGES, TX_BUFFERS, control, start};
use helix_user::{
    device_config, dma, error, exit,
    irq::{self, Interrupts},
    map_device, share, sleep_until, time, try_receive, write, yield_now,
};

const NET: u64 = 0;
const DEVICE: u64 = 1;
const CONTROL: u64 = 2;

/// Where its device's registers go (one BAR every 16 MiB), and its DMA pages.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
/// The receive queue's page, the send queue's page, then the pages shared with `net`.
const RX_QUEUE_PAGE: usize = 0;
const TX_QUEUE_PAGE: usize = 1;
const SHARED: usize = 2;
const DMA_PAGES: usize = SHARED + SHARED_PAGES as usize;
/// Each queue's size, and where its parts are in its page: descriptors, the available ring,
/// the used ring.
const QUEUE_SIZE: u16 = 32;
const AVAIL: u64 = 0x400;
const USED: u64 = 0x800;

// Every buffer has a descriptor of its own whenever the device holds it, so the free lists never
// run dry; and which buffers the device holds fits in a u64.
const _: () = assert!(QUEUE_SIZE.is_power_of_two() && QUEUE_SIZE <= 64);
const _: () = assert!(RX_BUFFERS <= QUEUE_SIZE as u32 && TX_BUFFERS <= QUEUE_SIZE as u32);
const _: () = assert!(DMA_PAGES <= 64); // what one `dma` call gives at most

// The PCI ids of a modern virtio network card (virtio 1.0, 4.1.2.1).
const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_NET: u16 = 0x1041;

// The common configuration (virtio 1.0, 4.1.4.3).
const DEVICE_FEATURE_SELECT: u64 = 0x00;
const DEVICE_FEATURE: u64 = 0x04;
const DRIVER_FEATURE_SELECT: u64 = 0x08;
const DRIVER_FEATURE: u64 = 0x0c;
/// D3: the device's MSI-X vector for changes of its configuration, and the selected queue's.
const MSIX_CONFIG: u64 = 0x10;
const QUEUE_MSIX_VECTOR: u64 = 0x1a;
const NO_VECTOR: u16 = 0xffff;
const DEVICE_STATUS: u64 = 0x14;
const CONFIG_GENERATION: u64 = 0x15;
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

/// The one network feature taken (virtio 1.0, 5.1.3): the device's MAC address is in its
/// configuration. No checksum offload, no GSO, no mergeable buffers, no control queue.
const F_MAC: u32 = 1 << 5;
/// ampliacion.md, R1: the device says whether it has a link (its configuration's `status`,
/// VIRTIO_NET_S_LINK_UP), if it offers this; if not, it always has one.
const F_STATUS: u32 = 1 << 16;
const S_LINK_UP: u16 = 1;
/// Timer ticks between looks at the link (about 50 ms).
const LINK_EVERY: u64 = 100;

// Descriptor flags (virtio 1.0, 2.4.5), and the rings' flags (2.4.6, 2.4.8).
const DEVICE_WRITES: u16 = 2;
const NO_INTERRUPT: u16 = 1;
const NO_NOTIFY: u16 = 1;

/// What a free descriptor holds.
const NO_BUFFER: u32 = u32::MAX;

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

/// Where each structure the device has is, as its capabilities in the configuration space
/// say (virtio 1.0, 4.1.4).
struct Layout {
    common: u64,
    notify: u64,
    notify_multiplier: u32,
    device: u64,
    /// The first byte after the common configuration's BAR, which is nobody's.
    beyond: u64,
    /// D3: the device's MSI-X table, where it is mapped, if it has one.
    msix_table: Option<u64>,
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

fn layout() -> Layout {
    let mut config = [0u8; 256];
    if device_config(DEVICE, &mut config) != 256 {
        fail("virtio-net: no device");
    }
    let u16_at = |at: usize| u16::from_le_bytes([config[at], config[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes(config[at..at + 4].try_into().unwrap());
    if u16_at(0) != VIRTIO_VENDOR || u16_at(2) != VIRTIO_NET {
        fail("virtio-net: the device is not a modern virtio network card");
    }
    // Each BAR a capability names, mapped once: (where, its size).
    let mut mapped = [0u64; 6];
    let mut map = |bar: usize| -> (u64, u64) {
        if bar >= 6 {
            fail("virtio-net: a capability names no BAR");
        }
        if mapped[bar] == 0 {
            let size = map_device(DEVICE, bar as u64, DEVICE_AT + bar as u64 * (16 << 20));
            if size <= 0 {
                fail("virtio-net: cannot map the device's registers");
            }
            mapped[bar] = size as u64;
        }
        (DEVICE_AT + bar as u64 * (16 << 20), mapped[bar])
    };
    let (mut common, mut notify, mut multiplier, mut device, mut beyond) = (0, 0, 0, 0, 0);
    // The capability list: status bit 4 says it is there, at 0x34.
    let mut at = if config[0x06] & 0x10 != 0 { config[0x34] as usize & !3 } else { 0 };
    let mut seen = 0;
    while at >= 0x40 && at + 16 <= 256 && seen < 48 {
        if config[at] == 0x09 {
            let (kind, bar, offset) = (config[at + 3], config[at + 4] as usize, u32_at(at + 8) as u64);
            match kind {
                1 => {
                    let (base, size) = map(bar);
                    common = base + offset;
                    beyond = base + size;
                }
                2 => {
                    notify = map(bar).0 + offset;
                    multiplier = u32_at(at + 16);
                }
                4 => device = map(bar).0 + offset,
                _ => {}
            }
        }
        at = config[at + 1] as usize & !3;
        seen += 1;
    }
    if common == 0 || notify == 0 || device == 0 {
        fail("virtio-net: not a virtio 1.0 device");
    }
    // D3: its MSI-X table, as virtio-blk's: mapped if it can be, and never a reason to fail.
    let msix_table = irq::msix_table(&config).filter(|&(bar, _, _)| bar < 6).and_then(|(bar, offset, _)| {
        let at = DEVICE_AT + bar as u64 * (16 << 20);
        let mapped = mapped[bar] != 0 || map_device(DEVICE, bar as u64, at) > 0;
        mapped.then_some(at + offset)
    });
    Layout { common, notify, notify_multiplier: multiplier, device, beyond, msix_table }
}

/// One virtqueue (virtio 1.0, 2.4), and which buffer each of its descriptors holds. Every
/// buffer goes in one descriptor of its own, never chained.
struct Queue {
    /// Its number, its page here, and where its notifications go.
    index: u16,
    at: u64,
    notify_at: u64,
    next_avail: u16,
    last_used: u16,
    /// Descriptors put in the available ring and not yet shown to the device.
    added: bool,
    /// The free descriptors, a stack.
    free: [u16; QUEUE_SIZE as usize],
    free_count: usize,
    /// The buffer each descriptor holds while the device has it (NO_BUFFER when free).
    holds: [u32; QUEUE_SIZE as usize],
}

impl Queue {
    /// Sets up queue `index` on the DMA page at `at`, `phys` on the bus (virtio 1.0, 4.1.5.1.3);
    /// D3: its interrupts on MSI-X entry 0 if `interrupts` (and whether the device took it).
    fn new(layout: &Layout, index: u16, at: u64, phys: u64, interrupts: bool) -> (Queue, bool) {
        let common = layout.common;
        write16(common + QUEUE_SELECT, index);
        if read16(common + QUEUE_SIZE_REG) < QUEUE_SIZE {
            fail("virtio-net: the device's queue is too small");
        }
        write16(common + QUEUE_SIZE_REG, QUEUE_SIZE);
        write64(common + QUEUE_DESC, phys);
        write64(common + QUEUE_DRIVER, phys + AVAIL);
        write64(common + QUEUE_DEVICE, phys + USED);
        // D3: its interrupts on entry 0, if asked and the device takes it; otherwise none, and the
        // driver polls.
        let taken = interrupts && {
            write16(common + QUEUE_MSIX_VECTOR, 0);
            read16(common + QUEUE_MSIX_VECTOR) == 0
        };
        write16(at + AVAIL, if taken { 0 } else { NO_INTERRUPT });
        let notify_at = layout.notify + read16(common + QUEUE_NOTIFY_OFF) as u64 * layout.notify_multiplier as u64;
        write16(common + QUEUE_ENABLE, 1);
        let mut free = [0u16; QUEUE_SIZE as usize];
        for (d, f) in free.iter_mut().enumerate() {
            *f = d as u16;
        }
        let queue = Queue {
            index,
            at,
            notify_at,
            next_avail: 0,
            last_used: 0,
            added: false,
            free,
            free_count: QUEUE_SIZE as usize,
            holds: [NO_BUFFER; QUEUE_SIZE as usize],
        };
        (queue, taken)
    }

    fn has_room(&self) -> bool {
        self.free_count > 0
    }

    /// Gives the device `buffer`: `len` bytes at `phys`, with `flags`. Only with room.
    fn add(&mut self, buffer: u32, phys: u64, len: u32, flags: u16) {
        self.free_count -= 1;
        let d = self.free[self.free_count];
        self.holds[d as usize] = buffer;
        let desc = self.at + d as u64 * 16;
        write64(desc, phys);
        write32(desc + 8, len);
        write16(desc + 12, flags);
        write16(desc + 14, 0);
        write16(self.at + AVAIL + 4 + (self.next_avail % QUEUE_SIZE) as u64 * 2, d);
        self.next_avail = self.next_avail.wrapping_add(1);
        self.added = true;
    }

    /// The next buffer the device is done with, and how many bytes it wrote into it.
    fn take(&mut self) -> Option<(u32, u32)> {
        loop {
            if read16(self.at + USED + 2) == self.last_used {
                return None;
            }
            fence(Ordering::SeqCst); // the element is read after the index that shows it
            let element = self.at + USED + 4 + (self.last_used % QUEUE_SIZE) as u64 * 8;
            let (d, len) = (read32(element) as usize, read32(element + 4));
            self.last_used = self.last_used.wrapping_add(1);
            // A descriptor the device was not given is not believed.
            let Some(&buffer) = self.holds.get(d).filter(|&&b| b != NO_BUFFER) else { continue };
            self.holds[d] = NO_BUFFER;
            self.free[self.free_count] = d as u16;
            self.free_count += 1;
            return Some((buffer, len));
        }
    }

    /// Shows the device what was added, and tells it unless it said it is looking already
    /// (virtio 1.0, 2.4.7.2: the used ring's flags, read after the index is written).
    fn publish(&mut self) {
        if !self.added {
            return;
        }
        self.added = false;
        fence(Ordering::SeqCst);
        write16(self.at + AVAIL + 2, self.next_avail);
        fence(Ordering::SeqCst);
        if read16(self.at + USED) & NO_NOTIFY == 0 {
            write16(self.notify_at, self.index);
        }
    }
}

struct Driver {
    beyond: u64,
    rx: Queue,
    tx: Queue,
    /// The shared pages here (the control page first), and every DMA page on the bus.
    shared: u64,
    phys: [u64; DMA_PAGES],
    /// Which buffers the device holds, a bit each: what `net` hands back or asks to send is
    /// believed only for buffers that are its own.
    rx_device: u64,
    tx_device: u64,
    /// Frames the device received (dropped ones too), frames it has sent, and received frames
    /// `net` never saw (no room in RX_READY).
    received: u64,
    sent: u64,
    dropped: u64,
    /// Frames handed to the device to send, and after how many to stop (0 is never).
    handed: u64,
    fail_after: u64,
    /// R1: the bytes of the frames received and handed to send; the device's configuration,
    /// where its `status` is, if it gives one (F_STATUS).
    rx_bytes: u64,
    tx_bytes: u64,
    device: u64,
    status: bool,
    /// D3: its interrupts (for what it receives), if the device sends them.
    interrupts: Interrupts,
}

impl Driver {
    /// Resets the device, says what it is, takes virtio 1.0 and the MAC address only, sets up
    /// both queues on fresh DMA pages, gives the device every receive buffer and tells it the
    /// driver is ready (virtio 1.0, 3.1.1 and 5.1.5). Gives the MAC address too.
    fn start(layout: Layout, fail_after: u64) -> (Driver, [u8; 6]) {
        let common = layout.common;
        write8(common + DEVICE_STATUS, 0);
        while read8(common + DEVICE_STATUS) != 0 {
            yield_now();
        }
        // Reset first, then memory for it: the kernel lets go of the pages a driver before
        // this one had only now, when the device can no longer write to them.
        let mut phys = [0u64; DMA_PAGES];
        if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
            fail("virtio-net: no pages for DMA");
        }
        write8(common + DEVICE_STATUS, ACKNOWLEDGE);
        write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER);
        write32(common + DEVICE_FEATURE_SELECT, 1);
        if read32(common + DEVICE_FEATURE) & 1 == 0 {
            fail("virtio-net: the device does not offer virtio 1.0");
        }
        write32(common + DEVICE_FEATURE_SELECT, 0);
        let offered = read32(common + DEVICE_FEATURE);
        if offered & F_MAC == 0 {
            fail("virtio-net: the device gives no MAC address");
        }
        let status = offered & F_STATUS != 0;
        write32(common + DRIVER_FEATURE_SELECT, 0);
        write32(common + DRIVER_FEATURE, F_MAC | if status { F_STATUS } else { 0 });
        write32(common + DRIVER_FEATURE_SELECT, 1);
        write32(common + DRIVER_FEATURE, 1); // VIRTIO_F_VERSION_1
        write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK);
        if read8(common + DEVICE_STATUS) & FEATURES_OK == 0 {
            fail("virtio-net: the device refused the features");
        }
        // Six bytes are more than one read: read again if the device changed them meanwhile
        // (virtio 1.0, 4.1.4.3.1).
        let mac = loop {
            let before = read8(common + CONFIG_GENERATION);
            let mut mac = [0u8; 6];
            for (i, b) in mac.iter_mut().enumerate() {
                *b = read8(layout.device + i as u64);
            }
            if read8(common + CONFIG_GENERATION) == before {
                break mac;
            }
        };
        let page = |n: usize| DMA_AT + n as u64 * 4096;
        // D3: the device's interrupts, for what it receives: the kernel turns MSI-X on and the
        // driver writes entry 0 of its table; what it sends stays polled. Without them, it polls.
        let mut interrupts = Interrupts::enable(DEVICE);
        let table = layout.msix_table.filter(|_| interrupts.msix());
        if let Some(table) = table {
            irq::write_msix_entry(table, 0, interrupts.message());
            write16(common + MSIX_CONFIG, NO_VECTOR);
        }
        // Queue 0 is receiveq1, queue 1 transmitq1 (virtio 1.0, 5.1.2).
        let (rx, on) = Queue::new(&layout, 0, page(RX_QUEUE_PAGE), phys[RX_QUEUE_PAGE], table.is_some());
        interrupts.set_on(on);
        let (tx, _) = Queue::new(&layout, 1, page(TX_QUEUE_PAGE), phys[TX_QUEUE_PAGE], false);
        let mut driver = Driver {
            beyond: layout.beyond,
            rx,
            tx,
            shared: page(SHARED),
            phys,
            rx_device: 0,
            tx_device: 0,
            received: 0,
            sent: 0,
            dropped: 0,
            handed: 0,
            fail_after,
            rx_bytes: 0,
            tx_bytes: 0,
            device: layout.device,
            status,
            interrupts,
        };
        for buffer in 0..RX_BUFFERS {
            driver.give_rx(buffer);
        }
        write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK);
        // Notifying is for after DRIVER_OK (virtio 1.0, 3.1.1).
        driver.rx.publish();
        (driver, mac)
    }

    /// Where `offset` of the shared pages is on the bus: buffers never cross a page.
    fn bus(&self, offset: usize) -> u64 {
        self.phys[SHARED + offset / 4096] + (offset % 4096) as u64
    }

    /// Receive buffer `buffer` goes to the device, for it to write a frame into.
    fn give_rx(&mut self, buffer: u32) {
        self.rx_device |= 1 << buffer;
        self.rx.add(buffer, self.bus(net::rx_buffer(buffer)), BUFFER as u32, DEVICE_WRITES);
    }

    /// One look at everything: received frames to `net`, buffers `net` is done with back to
    /// the device, frames `net` sends to the device, sent frames' buffers back to `net`. Says
    /// whether there was anything to do.
    fn pass(&mut self) -> bool {
        let base = self.shared as usize;
        let mut work = false;
        while let Some((buffer, len)) = self.rx.take() {
            work = true;
            self.rx_device &= !(1 << buffer);
            self.received += 1;
            self.rx_bytes += (len as u64).saturating_sub(HEADER as u64);
            let whole = (HEADER as u32..=BUFFER as u32).contains(&len);
            if !whole || !net::RX_READY.push(base, buffer << 16 | (len - HEADER as u32)) {
                self.dropped += 1;
                self.give_rx(buffer);
            }
        }
        while self.rx.has_room() {
            let Some(buffer) = net::RX_FREE.pop(base) else { break };
            work = true;
            if buffer < RX_BUFFERS && self.rx_device & 1 << buffer == 0 {
                self.give_rx(buffer);
            }
        }
        self.rx.publish();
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
            // A zero header: no checksum to fill in, no segmentation (virtio 1.0, 5.1.6.2).
            let at = net::tx_buffer(buffer);
            write64(self.shared + at as u64, 0);
            write32(self.shared + at as u64 + 8, 0);
            self.tx_device |= 1 << buffer;
            self.tx.add(buffer, self.bus(at), (HEADER + length) as u32, 0);
            self.handed += 1;
            self.tx_bytes += length as u64;
            if self.handed == self.fail_after {
                // Stopped in the middle of traffic: the device has been told to send it.
                self.tx.publish();
                trespass(self.beyond);
            }
        }
        self.tx.publish();
        while let Some((buffer, _)) = self.tx.take() {
            work = true;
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

    /// R1: whether the device has a link now, on the control page.
    fn link(&self) {
        let up = !self.status || unsafe { ((self.device + 6) as *const u16).read_volatile() } & S_LINK_UP != 0;
        write32(self.shared + control::LINK as u64, up as u32);
    }
}

/// Its one line: "virtio-net: ready, MAC xx:xx:xx:xx:xx:xx, start N".
fn say_ready(mac: &[u8; 6], number: u32) {
    struct Line {
        buf: [u8; 64],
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
    let mut line = Line { buf: [0; 64], len: 0 };
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "virtio-net: ready, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, start {number}",
            mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
        ),
    );
    write(core::str::from_utf8(&line.buf[..line.len]).unwrap_or("virtio-net: ready"));
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let layout = layout();
    if arg & start::ROGUE != 0 {
        // Not its own, and not its device's: it is stopped here.
        trespass(layout.beyond);
    }
    let number = (arg & start::NUMBER) as u32;
    let fail_after = (arg & start::FAIL_AFTER) >> start::FAIL_AFTER_SHIFT;
    let (mut driver, mac) = Driver::start(layout, fail_after);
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
            _ => fail("virtio-net: cannot share its pages with net"),
        }
    }
    say_ready(&mac, number);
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
        } else if driver.interrupts.on() {
            // D3: until a frame comes (its interrupt), a tick at most, as below.
            driver.interrupts.wait();
        } else {
            sleep_until(time() + 1);
        }
    }
}
