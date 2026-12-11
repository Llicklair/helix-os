//! The disk's driver (hito N5): QEMU's virtio-blk, by the virtio 1.0 specification (OASIS),
//! as a task in ring 3. The kernel gives it, by a capability, its device: its configuration
//! space, its registers mapped here and pages for DMA whose physical addresses it is told.
//! It does not wait for interrupts: it polls its queue, giving its turn up meanwhile.
//!
//! Slot 0: requests asked of it. Slot 1: its answers, and READY (with its window, the pages it
//! reads into and writes from, shared to read and write). Slot 2: the device. Slot 3: its
//! report to the kernel. Started with SELF_TEST, it first reads the whole disk (N5.1, N5.6);
//! with ROGUE, it touches the byte after its device's registers, which is nobody's, and is
//! stopped there.
//!
//! Mejora 7: it writes (VIRTIO_BLK_T_OUT) and flushes (VIRTIO_BLK_T_FLUSH, with
//! VIRTIO_BLK_F_FLUSH), and its READY says whether the device can be written at all
//! (VIRTIO_BLK_F_RO).
//!
//! ampliacion.md, I1: started with PROBE, it first reads the disk's first 34 sectors and the
//! device's serial number, and tells the kernel what is there (PROBED: empty, a GPT, helixfs, and
//! where Hélix's system and data partitions are; the GPT is read with gpt.rs, here in ring 3, as
//! the kernel reads no disk format). With a partition of Hélix's system, it waits for the kernel's
//! LAYOUT, and serves one or two clients, each its own part of the disk with a window of its own:
//! the system's file server and the data volume's, on one disk. A request is told apart by its
//! sender, which the kernel sets and nobody can forge; each is counted from its client's first
//! sector, and may not leave its part. Without such a partition it serves as before: one client,
//! the whole disk, whoever asks.
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use helix_user::block::{self, Client, SECTOR, WINDOW_PAGES, WINDOW_SECTORS, start};
use helix_user::gpt;
use helix_user::irq::{self, Interrupts};
use helix_user::sha256::Sha256;
use helix_user::{cycles, device_config, dma, exit, map_device, receive, send, share, write, yield_now};

const REQUESTS: u64 = 0;
const ANSWERS: u64 = 1;
const DEVICE: u64 = 2;
const REPORTS: u64 = 3;

/// Where its device's registers go (one BAR every 16 MiB), and its DMA pages.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
/// The queue's page, the request's page, then the window.
const QUEUE_PAGE: usize = 0;
const REQUEST_PAGE: usize = 1;
const WINDOW: usize = 2;
const DMA_PAGES: usize = WINDOW + WINDOW_PAGES as usize;
/// I1: the second client's window, after the first's DMA pages.
const SECOND_AT: u64 = DMA_AT + DMA_PAGES as u64 * 4096;
/// N19: the kernel's window (its third client), after the second's.
const THIRD_AT: u64 = SECOND_AT + WINDOW_PAGES * 4096;
const QUEUE_SIZE: u16 = 64;
/// I1: a client that is whoever asks (one client, as before).
const ANYONE: u64 = u64::MAX;

// The common configuration (virtio 1.0, 4.1.4.3).
const DEVICE_FEATURE_SELECT: u64 = 0x00;
const DEVICE_FEATURE: u64 = 0x04;
const DRIVER_FEATURE_SELECT: u64 = 0x08;
const DRIVER_FEATURE: u64 = 0x0c;
/// D3: the device's MSI-X vector for changes of its configuration, and the selected queue's.
const MSIX_CONFIG: u64 = 0x10;
const QUEUE_MSIX_VECTOR: u64 = 0x1a;
/// virtio's "no vector".
const NO_VECTOR: u16 = 0xffff;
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

// Descriptor flags.
const NEXT: u16 = 1;
const DEVICE_WRITES: u16 = 2;

// The block device's features (virtio 1.0, 5.2.3) and request types (5.2.6).
const F_RO: u32 = 1 << 5;
const F_FLUSH: u32 = 1 << 9;
const T_IN: u32 = 0;
const T_OUT: u32 = 1;
const T_FLUSH: u32 = 4;
/// I1: the device's serial number, 20 bytes (virtio 1.0, 5.2.6).
const T_GET_ID: u32 = 8;
/// What the driver answers for a request it does not send to the device.
const BAD_REQUEST: u8 = 0xfe;
const READ_ONLY: u8 = 0xfd;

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

fn layout() -> Layout {
    let mut config = [0u8; 256];
    if device_config(DEVICE, &mut config) != 256 {
        fail("virtio-blk: no device");
    }
    let u32_at = |at: usize| u32::from_le_bytes(config[at..at + 4].try_into().unwrap());
    // Each BAR a capability names, mapped once: (where, its size).
    let mut mapped = [0u64; 6];
    let mut map = |bar: usize| -> (u64, u64) {
        if bar >= 6 {
            fail("virtio-blk: a capability names no BAR");
        }
        if mapped[bar] == 0 {
            let size = map_device(DEVICE, bar as u64, DEVICE_AT + bar as u64 * (16 << 20));
            if size <= 0 {
                fail("virtio-blk: cannot map the device's registers");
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
        fail("virtio-blk: not a virtio 1.0 device");
    }
    // D3: its MSI-X table, in the BAR its capability names: mapped if it is not yet, and if that
    // cannot be (the kernel refuses a BAR that shares its page), none: the driver polls. Never a
    // reason for the driver to fail.
    let msix_table = irq::msix_table(&config).filter(|&(bar, _, _)| bar < 6).and_then(|(bar, offset, _)| {
        let at = DEVICE_AT + bar as u64 * (16 << 20);
        let mapped = mapped[bar] != 0 || map_device(DEVICE, bar as u64, at) > 0;
        mapped.then_some(at + offset)
    });
    Layout { common, notify, notify_multiplier: multiplier, device, beyond, msix_table }
}

struct Driver {
    layout: Layout,
    virt: [u64; DMA_PAGES],
    phys: [u64; DMA_PAGES],
    /// I1: the second client's window, once a LAYOUT has two, and N19's third, the kernel's: their
    /// pages, here and for the device (windows 1 and 2).
    extra_virt: [[u64; WINDOW_PAGES as usize]; 2],
    extra_phys: [[u64; WINDOW_PAGES as usize]; 2],
    notify_at: u64,
    next_avail: u16,
    last_used: u16,
    sectors: u64,
    /// What the device offered: no writes at all; a cache that FLUSH empties.
    read_only: bool,
    flush: bool,
    /// D3: its interrupts, if it sends them; otherwise the driver polls, as before.
    interrupts: Interrupts,
}

/// I1: one the driver serves: the task it is (ANYONE: whoever asks), its part of the disk, whether
/// it may only read, where it is answered and which window is its own (0 or 1).
#[derive(Clone, Copy)]
struct Served {
    task: u64,
    first: u64,
    sectors: u64,
    read_only: bool,
    answers: u64,
    window: usize,
}

impl Driver {
    fn page(&self, n: usize) -> u64 {
        self.virt[n]
    }

    /// Page `p` of window `w`: (here, for the device).
    fn window_page(&self, w: usize, p: usize) -> (u64, u64) {
        if w == 0 {
            (self.virt[WINDOW + p], self.phys[WINDOW + p])
        } else {
            (self.extra_virt[w - 1][p], self.extra_phys[w - 1][p])
        }
    }

    /// Resets the device, says what it is, takes nothing but virtio 1.0, sets up queue 0 on
    /// fresh DMA pages and tells the device the driver is ready (virtio 1.0, 3.1.1).
    fn start(layout: Layout) -> Driver {
        let common = layout.common;
        write8(common + DEVICE_STATUS, 0);
        while read8(common + DEVICE_STATUS) != 0 {
            yield_now();
        }
        // Reset first, then memory for it: the kernel lets go of the pages a driver before
        // this one had only now, when the device can no longer write to them.
        let mut phys = [0u64; DMA_PAGES];
        if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
            fail("virtio-blk: no pages for DMA");
        }
        let mut virt = [0u64; DMA_PAGES];
        for (i, v) in virt.iter_mut().enumerate() {
            *v = DMA_AT + i as u64 * 4096;
        }
        write8(common + DEVICE_STATUS, ACKNOWLEDGE);
        write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER);
        write32(common + DEVICE_FEATURE_SELECT, 1);
        let high = read32(common + DEVICE_FEATURE);
        if high & 1 == 0 {
            fail("virtio-blk: the device does not offer virtio 1.0");
        }
        write32(common + DEVICE_FEATURE_SELECT, 0);
        let low = read32(common + DEVICE_FEATURE);
        // FLUSH is taken when offered: then the device may keep writes in a cache, and a
        // flush is what puts them on the disk (without it, QEMU writes through).
        write32(common + DRIVER_FEATURE_SELECT, 0);
        write32(common + DRIVER_FEATURE, low & F_FLUSH);
        write32(common + DRIVER_FEATURE_SELECT, 1);
        write32(common + DRIVER_FEATURE, 1); // VIRTIO_F_VERSION_1
        write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK);
        if read8(common + DEVICE_STATUS) & FEATURES_OK == 0 {
            fail("virtio-blk: the device refused the features");
        }
        // D3: the device's interrupts: the kernel turns MSI-X on, the driver writes entry 0 of its
        // table, and queue 0 is given that entry below. Without them, it polls.
        let mut interrupts = Interrupts::enable(DEVICE);
        let table = layout.msix_table.filter(|_| interrupts.msix());
        if let Some(table) = table {
            irq::write_msix_entry(table, 0, interrupts.message());
            write16(common + MSIX_CONFIG, NO_VECTOR);
        }
        write16(common + QUEUE_SELECT, 0);
        let most = read16(common + QUEUE_SIZE_REG);
        if most < QUEUE_SIZE {
            fail("virtio-blk: the device's queue is too small");
        }
        write16(common + QUEUE_SIZE_REG, QUEUE_SIZE);
        let queue = phys[QUEUE_PAGE];
        write64(common + QUEUE_DESC, queue);
        write64(common + QUEUE_DRIVER, queue + 0x400);
        write64(common + QUEUE_DEVICE, queue + 0x800);
        // D3: queue 0's interrupts on entry 0, if the device takes it (it says NO_VECTOR if it
        // cannot); without them, the ring tells the device not to send any, and the driver polls.
        if table.is_some() {
            write16(common + QUEUE_MSIX_VECTOR, 0);
            interrupts.set_on(read16(common + QUEUE_MSIX_VECTOR) == 0);
        }
        write16(virt[QUEUE_PAGE] + 0x400, if interrupts.on() { 0 } else { 1 });
        write16(common + QUEUE_ENABLE, 1);
        let notify_at = layout.notify + read16(common + QUEUE_NOTIFY_OFF) as u64 * layout.notify_multiplier as u64;
        write8(common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK);
        let sectors = read32(layout.device) as u64 | (read32(layout.device + 4) as u64) << 32;
        Driver {
            layout,
            virt,
            phys,
            extra_virt: [[0; WINDOW_PAGES as usize]; 2],
            extra_phys: [[0; WINDOW_PAGES as usize]; 2],
            notify_at,
            next_avail: 0,
            last_used: 0,
            sectors,
            read_only: low & F_RO != 0,
            flush: low & F_FLUSH != 0,
            interrupts,
        }
    }

    /// Tells the device to read `sectors` sectors from `sector` into window `w`, to write
    /// them from it, or to flush (one descriptor for the request, one per page, one for the
    /// status); or (I1) to give its serial number, 20 bytes into the window's first page.
    fn submit(&mut self, kind: u8, sector: u64, sectors: u64, w: usize) {
        let queue = self.page(QUEUE_PAGE);
        let request = self.page(REQUEST_PAGE);
        let (t, data_flags) = match kind {
            block::kind::WRITE => (T_OUT, 0), // the device reads the window
            block::kind::FLUSH => (T_FLUSH, 0),
            GET_ID => (T_GET_ID, DEVICE_WRITES),
            _ => (T_IN, DEVICE_WRITES),
        };
        let sectors = if kind == block::kind::FLUSH { 0 } else { sectors };
        write32(request, t);
        write32(request + 4, 0);
        write64(request + 8, sector);
        write8(request + 16, 0xff);
        let mut d = 0u16;
        let mut put = |addr: u64, len: u32, flags: u16| {
            let at = queue + d as u64 * 16;
            write64(at, addr);
            write32(at + 8, len);
            write16(at + 12, flags);
            write16(at + 14, d + 1);
            d += 1;
        };
        put(self.phys[REQUEST_PAGE], 16, NEXT);
        let bytes = if kind == GET_ID { 20 } else { sectors * SECTOR };
        let mut done = 0;
        while done < bytes {
            let n = (bytes - done).min(4096);
            put(self.window_page(w, (done / 4096) as usize).1, n as u32, NEXT | data_flags);
            done += n;
        }
        put(self.phys[REQUEST_PAGE] + 16, 1, DEVICE_WRITES);
        // The chain starts at descriptor 0; it goes in the next place of the available ring.
        let avail = queue + 0x400;
        write16(avail + 4 + (self.next_avail % QUEUE_SIZE) as u64 * 2, 0);
        self.next_avail = self.next_avail.wrapping_add(1);
        fence(Ordering::SeqCst);
        write16(avail + 2, self.next_avail);
        fence(Ordering::SeqCst);
        write16(self.notify_at, 0);
    }

    /// Waits for the device to finish what was submitted: its status (0 is done well).
    fn finish(&mut self) -> u8 {
        let used = self.page(QUEUE_PAGE) + 0x800;
        while read16(used + 2) == self.last_used {
            // D3: its interrupt, a tick at most; without them, the turn given up (as before).
            self.interrupts.wait();
        }
        fence(Ordering::SeqCst);
        self.last_used = self.last_used.wrapping_add(1);
        read8(self.page(REQUEST_PAGE) + 16)
    }

    fn read(&mut self, sector: u64, sectors: u64) -> u8 {
        self.request(block::kind::READ, sector, sectors, 0)
    }

    /// A read, a write or a flush, done, through window `w`: its status (0 is done well).
    fn request(&mut self, kind: u8, sector: u64, sectors: u64, w: usize) -> u8 {
        if kind == block::kind::FLUSH {
            if !self.flush {
                return 0; // no cache to empty: every write is on the disk when it is done
            }
        } else if sectors == 0
            || sectors > WINDOW_SECTORS
            || sector.checked_add(sectors).is_none_or(|e| e > self.sectors)
        {
            return BAD_REQUEST;
        }
        if kind == block::kind::WRITE && self.read_only {
            return READ_ONLY;
        }
        self.submit(kind, sector, sectors, w);
        self.finish()
    }

    /// I1: a request of client `c`, in its part of the disk: counted from its first sector,
    /// never past its last; a write of one that may only read, refused.
    fn serve(&mut self, c: &Served, kind: u8, sector: u64, sectors: u64) -> u8 {
        if kind != block::kind::FLUSH
            && (sectors == 0 || sectors > WINDOW_SECTORS || sector.checked_add(sectors).is_none_or(|e| e > c.sectors))
        {
            return BAD_REQUEST;
        }
        if kind == block::kind::WRITE && c.read_only {
            return READ_ONLY;
        }
        self.request(kind, c.first + sector, sectors, c.window)
    }

    /// The window's first `bytes` bytes.
    fn window(&self, bytes: usize) -> impl Iterator<Item = &[u8]> {
        (0..bytes.div_ceil(4096)).map(move |p| {
            let n = (bytes - p * 4096).min(4096);
            unsafe { core::slice::from_raw_parts(self.virt[WINDOW + p] as *const u8, n) }
        })
    }

    /// The self-test: the `count` sectors from `first` (the whole disk, or I1, the system's
    /// partition) read and hashed, and their first 8 MiB read alone, each in reads as large as
    /// the window. Only the reads are timed.
    fn self_test(&mut self, first: u64, count: u64) -> block::Report {
        let mut sha = Sha256::new();
        let (mut sector, mut spent) = (0, 0);
        while sector < count {
            let n = (count - sector).min(WINDOW_SECTORS);
            let t0 = cycles();
            if self.read(first + sector, n) != 0 {
                fail("virtio-blk: a read failed in the self-test");
            }
            spent += cycles() - t0;
            for part in self.window((n * SECTOR) as usize) {
                sha.update(part);
            }
            sector += n;
        }
        let eight = (8 << 20) / SECTOR;
        let t0 = cycles();
        let mut at = 0;
        while at < eight.min(count) {
            self.read(first + at, WINDOW_SECTORS.min(eight - at).min(count - at));
            at += WINDOW_SECTORS;
        }
        let cycles_8mib = cycles() - t0;
        block::Report { sha256: sha.finish(), bytes: count * SECTOR, cycles: spent, cycles_8mib }
    }

    /// I1: what is at the start of the disk, and the device's serial number (zeros if it gives
    /// none), for the kernel.
    fn probe(&mut self) -> (block::Probed, Option<[u8; 64]>) {
        let mut serial = [0u8; 20];
        self.submit(GET_ID, 0, 0, 0);
        if self.finish() == 0 {
            serial.copy_from_slice(unsafe { core::slice::from_raw_parts(self.virt[WINDOW] as *const u8, 20) });
        }
        let n = gpt::PROBE_SECTORS.min(self.sectors);
        if n == 0 || self.read(0, n) != 0 {
            fail("virtio-blk: the disk's first sectors could not be read");
        }
        // The window's pages are one after another here (DMA_AT), so its start reads as one.
        let first = unsafe { core::slice::from_raw_parts(self.virt[WINDOW] as *const u8, (n * SECTOR) as usize) };
        let f = gpt::probe(first, self.sectors);
        let flag = |on: bool, bit: u8| if on { bit } else { 0 };
        // N19: two system partitions (the slots), and where the boot partition is.
        let more = f.system2.map(|b| block::probed_more(b, f.esp.unwrap_or((0, 0))));
        let probed = block::Probed {
            found: flag(f.empty, block::found::EMPTY)
                | flag(f.gpt, block::found::GPT)
                | flag(f.helixfs, block::found::HELIXFS)
                | flag(self.read_only, block::found::READ_ONLY)
                | flag(more.is_some(), block::found::MORE),
            serial,
            sectors: self.sectors,
            system: f.system.unwrap_or((0, 0)),
            data: f.data.unwrap_or((0, 0)),
        };
        (probed, more)
    }

    /// I1: window `w` (1, the second client's; N19: 2, the kernel's), fresh pages for the
    /// device's DMA.
    fn extra_window(&mut self, w: usize) {
        let (at, i) = if w == 1 { (SECOND_AT, 0) } else { (THIRD_AT, 1) };
        if self.extra_virt[i][0] != 0 {
            return;
        }
        if dma(DEVICE, at, &mut self.extra_phys[i]) != WINDOW_PAGES as i64 {
            fail("virtio-blk: no pages for another window");
        }
        for (n, v) in self.extra_virt[i].iter_mut().enumerate() {
            *v = at + n as u64 * 4096;
        }
    }
}

/// I1: a request for the device's serial number (not one of block-protocol.rs's).
const GET_ID: u8 = 0xf0;

/// I1: the kernel's LAYOUT, once it comes: whom to serve. What came before it was for a driver
/// that ended (each asks again when it sees this one's READY); a FAIL_AFTER is kept.
fn wait_for_layout(driver: &mut Driver, fail_after: &mut Option<u64>) -> ([Served; 3], usize) {
    let mut message = [0u8; 64];
    loop {
        let got = receive(REQUESTS, &mut message);
        if got.len < 0 {
            exit(2);
        }
        if got.from != 0 {
            continue; // only the kernel says whom to serve
        }
        let m = &message[..got.len as usize];
        if let Some(count) = block::read_fail_after(m) {
            *fail_after = (count > 0).then_some(count);
            continue;
        }
        let Some((clients, n)) = block::read_layout(m) else { continue };
        let fits = |c: &Client| c.sectors > 0 && c.first.checked_add(c.sectors).is_some_and(|e| e <= driver.sectors);
        if !clients[..n].iter().all(fits) {
            fail("virtio-blk: a LAYOUT past the disk's end");
        }
        let mut served = [Served { task: 0, first: 0, sectors: 0, read_only: true, answers: ANSWERS, window: 0 }; 3];
        for (i, c) in clients[..n].iter().enumerate() {
            served[i] = Served {
                task: c.task,
                first: c.first,
                sectors: c.sectors,
                read_only: c.read_only,
                answers: ANSWERS,
                window: i,
            };
        }
        if n == 2 {
            // The second client's answers go on the capability that came with the LAYOUT.
            let Some(slot) = got.cap else { fail("virtio-blk: a LAYOUT of two without the second's channel") };
            served[1].answers = slot;
            driver.extra_window(1);
        }
        if block::layout_has_kernel(m) {
            // N19: the kernel, the whole disk, answered (and its window shared) on the report
            // channel; it keeps to the slots itself.
            served[n] =
                Served { task: 0, first: 0, sectors: driver.sectors, read_only: false, answers: REPORTS, window: 2 };
            driver.extra_window(2);
            return (served, n + 1);
        }
        return (served, n);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let layout = layout();
    if arg & start::ROGUE != 0 {
        // Not its own, and not its device's: it is stopped here.
        let byte = unsafe { (layout.beyond as *const u8).read_volatile() };
        exit(byte as u64);
    }
    let mut driver = Driver::start(layout);
    let mut fail_after: Option<u64> = None;
    // As before: one client, the whole disk, whoever asks.
    let whole =
        Served { task: ANYONE, first: 0, sectors: driver.sectors, read_only: false, answers: ANSWERS, window: 0 };
    let (mut served, mut count) = ([whole; 3], 1);
    // I1: what is on the disk, first; with Hélix's system on it, whom to serve comes from the kernel.
    let mut wait = arg & start::LAYOUT != 0;
    if arg & start::PROBE != 0 {
        let (probed, more) = driver.probe();
        send(REPORTS, &block::probed(&probed));
        if let Some(more) = more {
            send(REPORTS, &more);
        }
        wait |= probed.system.1 != 0;
    }
    if wait {
        (served, count) = wait_for_layout(&mut driver, &mut fail_after);
    }
    if arg & start::SELF_TEST != 0 {
        let report = driver.self_test(served[0].first, served[0].sectors);
        send(REPORTS, &block::report(&report));
    }
    let number = arg & start::NUMBER;
    // Each window to read and write: the one served puts there what is to be written.
    for c in &served[..count] {
        let only_reads = driver.read_only || c.read_only;
        let can =
            if only_reads { block::ready::READ_ONLY } else { 0 } | if driver.flush { block::ready::FLUSH } else { 0 };
        let window = driver.window_page(c.window, 0).0;
        if share(c.answers, &block::ready(c.sectors, number, can), window, WINDOW_PAGES, true) != 0 {
            fail("virtio-blk: cannot share its window");
        }
    }
    let mut message = [0u8; 64];
    loop {
        let got = receive(REQUESTS, &mut message);
        if got.len < 0 {
            exit(2);
        }
        let m = &message[..got.len as usize];
        if let Some(count) = block::read_fail_after(m) {
            fail_after = (count > 0).then_some(count);
            continue;
        }
        let Some((kind, tag, sector, sectors)) = block::read_io(m) else { continue };
        // I1: whose request it is, by its sender; nobody else's is answered.
        let Some(c) = served[..count].iter().copied().find(|c| c.task == ANYONE || c.task == got.from) else {
            continue;
        };
        if let Some(left) = fail_after.as_mut() {
            *left -= 1;
            if *left == 0 {
                // Stopped in the middle of a request: the device has been told to do it.
                let inside = kind == block::kind::FLUSH || sector.checked_add(sectors).is_some_and(|e| e <= c.sectors);
                if inside && (kind != block::kind::WRITE || !(driver.read_only || c.read_only)) {
                    driver.submit(kind, c.first + sector, sectors.min(WINDOW_SECTORS), c.window);
                }
                let byte = unsafe { (driver.layout.beyond as *const u8).read_volatile() };
                exit(byte as u64);
            }
        }
        let status = driver.serve(&c, kind, sector, sectors);
        send(c.answers, &block::done(tag, status));
    }
}
