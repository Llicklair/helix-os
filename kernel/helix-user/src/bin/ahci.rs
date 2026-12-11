//! A disk's driver for AHCI (docs/ampliacion.md, D6): the SATA disks of PCs and laptops, and
//! QEMU's q35 controller (ICH9), by the AHCI 1.3.1 specification and ATA's commands (ACS-3), as a
//! task in ring 3, as the NVMe driver is. The kernel gives it, by a capability, its controller:
//! its configuration space, its registers (BAR 5, ABAR) mapped here, and pages for DMA whose
//! physical addresses it is told. It does not wait for interrupts: it polls the port's
//! commands, giving its turn up meanwhile.
//!
//! It speaks the same protocol as virtio-blk (block-protocol.rs), on the same slots, so the file
//! server does not know which disk it has. Slot 0: requests asked of it. Slot 1: its answers,
//! and READY (with its window). Slot 2: the controller. Slot 3: its report to the kernel.
//! Started with SELF_TEST, it first reads the whole disk; with ROGUE, it touches the byte after
//! its controller's registers, which is nobody's, and is stopped there.
//!
//! A controller can have several disks: it serves the first, by port, whose block 0 or 1 (where
//! helixfs keeps its two superblocks) begins with helixfs's mark, as Linux finds its root by
//! what is on the disk; if none has it, the first. One command at a time, in slot 0 of that
//! port, with READ DMA EXT and WRITE DMA EXT (48-bit LBAs), sectors of 512 or 4096 bytes, and
//! FLUSH CACHE EXT when the disk caches writes. No NCQ, port multipliers or ATAPI devices.
#![no_std]
#![no_main]

use core::fmt::Write as _;
use core::sync::atomic::{Ordering, fence};

use helix_user::block::{self, SECTOR, WINDOW_PAGES, WINDOW_SECTORS, start};
use helix_user::irq::Interrupts;
use helix_user::sha256::Sha256;
use helix_user::{cycles, device_config, dma, exit, map_device, receive, send, share, time, write, yield_now};

const REQUESTS: u64 = 0;
const ANSWERS: u64 = 1;
const DEVICE: u64 = 2;
const REPORTS: u64 = 3;

/// The registers are in BAR 5 (ABAR), mapped where the kernel looks for BAR 5 of a disk's
/// driver (storage::driver_bar_at): the BARs 16 MiB apart from its first place.
const ABAR: u64 = 5;
const DEVICE_AT: u64 = 0x50_0000_0000 + ABAR * (16 << 20);
const DMA_AT: u64 = 0x60_0000_0000;
/// The command list (32 headers of 32 bytes; 1 KiB aligned) with, 1 KiB on, where the device's
/// FISes come (256 bytes aligned); the command table (128 bytes aligned); IDENTIFY's 512 bytes;
/// then the window.
const LIST: usize = 0;
const FIS_AT: u64 = 1024;
const TABLE: usize = 1;
const IDENTIFY: usize = 2;
const WINDOW: usize = 3;
const DMA_PAGES: usize = WINDOW + WINDOW_PAGES as usize;
const _: () = assert!(DMA_PAGES <= 64); // what one `dma` call gives at most
/// In the command table: the command FIS at 0, the PRDT from 0x80, 16 bytes an entry.
const PRDT_AT: u64 = 0x80;

// The controller's registers (AHCI 1.3.1, 3.1).
const CAP: u64 = 0x00;
const GHC: u64 = 0x04;
const IS: u64 = 0x08;
const PI: u64 = 0x0c;
const VS: u64 = 0x10;
const GHC_RESET: u32 = 1;
/// D3: the controller's interrupts on (GHC.IE).
const GHC_IE: u32 = 1 << 1;
/// D3: what interrupts on the port served (PxIE): a register FIS from the device (DHRS), a PIO
/// setup (PSS), a DMA setup (DSS), set device bits (SDBS), and the errors IS_ERRORS reads.
const IE_DONE: u32 = 0xf | 1 << 30 | 1 << 29 | 1 << 28 | 1 << 27;
const GHC_AHCI: u32 = 1 << 31;
/// CAP: it can address 64 bits.
const CAP_64: u32 = 1 << 31;

// Each port's registers (3.3), 0x80 bytes each from 0x100.
const PORTS: u64 = 0x100;
const PORT_SIZE: u64 = 0x80;
const P_CLB: u64 = 0x00;
const P_CLBU: u64 = 0x04;
const P_FB: u64 = 0x08;
const P_FBU: u64 = 0x0c;
const P_IS: u64 = 0x10;
const P_IE: u64 = 0x14;
const P_CMD: u64 = 0x18;
const P_TFD: u64 = 0x20;
const P_SIG: u64 = 0x24;
const P_SSTS: u64 = 0x28;
const P_SERR: u64 = 0x30;
const P_CI: u64 = 0x38;
// PxCMD: start, spin up, power on, FIS receive enable, and the two "running" bits.
const CMD_ST: u32 = 1;
const CMD_SUD: u32 = 1 << 1;
const CMD_POD: u32 = 1 << 2;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
/// PxIS: a task file error, a host bus fatal or data error, an interface fatal error.
const IS_ERRORS: u32 = 1 << 30 | 1 << 29 | 1 << 28 | 1 << 27;
// PxTFD's status: busy, data requested, error.
const TFD_BSY: u32 = 0x80;
const TFD_DRQ: u32 = 0x08;
const TFD_ERR: u32 = 0x01;
/// PxSIG of an ATA disk (an ATAPI device's is 0xEB140101).
const SIG_ATA: u32 = 0x0000_0101;
/// PxSSTS.DET: a device there, and the link up.
const DET_UP: u32 = 3;

// ATA commands (ACS-3), in a register FIS from the host.
const FIS_H2D: u8 = 0x27;
const ATA_IDENTIFY: u8 = 0xec;
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const ATA_FLUSH_EXT: u8 = 0xea;
const ATA_FLUSH: u8 = 0xe7;
/// The device register's LBA bit.
const LBA_MODE: u8 = 0x40;

/// What the driver answers for a request it does not send to the disk.
const BAD_REQUEST: u8 = 0xfe;
/// A command the disk answered with an error, or did not answer.
const DEVICE_ERROR: u8 = 0xfc;
/// helixfs's mark, at the start of each of its superblocks (blocks 0 and 1, 4096 bytes each).
const MAGIC: &[u8; 8] = b"HELIXFS\0";
/// Timer ticks in a second, about (the kernel's 1907 Hz).
const SECOND: u64 = 1907;

fn read32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn write32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}

fn fail(why: &str) -> ! {
    write(why);
    exit(1)
}

/// Waits until `done`, at most `ticks` timer ticks: whether it came.
fn wait(ticks: u64, done: impl Fn() -> bool) -> bool {
    let end = time() + ticks;
    loop {
        if done() {
            return true;
        }
        if time() >= end {
            return done();
        }
        yield_now();
    }
}

fn port_at(n: u32) -> u64 {
    DEVICE_AT + PORTS + n as u64 * PORT_SIZE
}

/// Stops a port's command engine, then its receiving of FISes (10.1.2): whether both stopped.
fn stop(port: u64) -> bool {
    write32(port + P_CMD, read32(port + P_CMD) & !CMD_ST);
    if !wait(SECOND / 2, || read32(port + P_CMD) & CMD_CR == 0) {
        return false;
    }
    write32(port + P_CMD, read32(port + P_CMD) & !CMD_FRE);
    wait(SECOND / 2, || read32(port + P_CMD) & CMD_FR == 0)
}

/// A line of text on the stack, for what the driver says.
struct Line {
    buf: [u8; 240],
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

/// The disk on one port, as IDENTIFY DEVICE says it.
#[derive(Clone, Copy)]
struct Disk {
    /// Its size in 512-byte sectors, and how many of them make one of its LBAs.
    sectors: u64,
    per_lba: u64,
    /// The command that empties its write cache, if it caches writes.
    flush: Option<u8>,
    model: [u8; 40],
}

struct Driver {
    /// The first byte after the registers' BAR, which is nobody's.
    beyond: u64,
    virt: [u64; DMA_PAGES],
    phys: [u64; DMA_PAGES],
    /// The port served (its registers), and its disk.
    port: u64,
    disk: Disk,
    /// D3: the controller's interrupts (MSI, or MSI-X entry 0), on once the port is chosen.
    interrupts: Interrupts,
}

impl Driver {
    /// Resets the controller, then asks for memory, and finds the disk to serve.
    fn start() -> (Driver, Line) {
        let mut config = [0u8; 256];
        if device_config(DEVICE, &mut config) != 256 {
            fail("ahci: no controller");
        }
        if config[0x0b] != 0x01 || config[0x0a] != 0x06 || config[0x09] != 0x01 {
            fail("ahci: the device is not an AHCI controller");
        }
        let size = map_device(DEVICE, ABAR, DEVICE_AT);
        if size <= 0 {
            fail("ahci: cannot map the controller's registers");
        }
        // D3: the controller's interrupts, turned on for the port it serves below. Never a reason
        // to fail: without them, it polls.
        let interrupts = Interrupts::with_entry_zero(DEVICE, &config, |bar| bar as u64 == ABAR);
        // AHCI mode, then the whole controller reset (10.4.3), before any memory is given to
        // it: the kernel lets go of the pages a driver before this one had only now, when the
        // controller can no longer write to them.
        write32(DEVICE_AT + GHC, read32(DEVICE_AT + GHC) | GHC_AHCI);
        write32(DEVICE_AT + GHC, GHC_AHCI | GHC_RESET);
        if !wait(SECOND, || read32(DEVICE_AT + GHC) & GHC_RESET == 0) {
            fail("ahci: the controller did not reset");
        }
        // AHCI mode again (a reset may clear it), and no interrupts.
        write32(DEVICE_AT + GHC, GHC_AHCI);
        write32(DEVICE_AT + IS, u32::MAX);
        let cap = read32(DEVICE_AT + CAP);
        let implemented = read32(DEVICE_AT + PI);
        let version = read32(DEVICE_AT + VS);
        let mut phys = [0u64; DMA_PAGES];
        if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
            fail("ahci: no pages for DMA");
        }
        if cap & CAP_64 == 0 && phys.iter().any(|&p| p >= 1 << 32) {
            fail("ahci: the controller addresses 32 bits, and its pages are above 4 GiB");
        }
        let mut virt = [0u64; DMA_PAGES];
        for (i, v) in virt.iter_mut().enumerate() {
            *v = DMA_AT + i as u64 * 4096;
            unsafe { core::ptr::write_bytes(*v as *mut u8, 0, 4096) };
        }
        let none = Disk { sectors: 0, per_lba: 1, flush: None, model: [b' '; 40] };
        let mut driver = Driver { beyond: DEVICE_AT + size as u64, virt, phys, port: 0, disk: none, interrupts };

        // Every port with an ATA disk, in turn: what it is, and whether helixfs is on it.
        let mut line = Line { buf: [0; 240], len: 0 };
        let _ = write!(line, "ahci: AHCI {}.{:x}, ports with an ATA disk:", version >> 16, version & 0xffff);
        let (mut first, mut first_helixfs) = (None, None);
        for n in 0..32 {
            if implemented & 1 << n == 0 || !driver.start_port(port_at(n)) {
                continue;
            }
            let Some(disk) = driver.identify() else {
                stop(driver.port);
                continue;
            };
            driver.disk = disk;
            let helixfs = driver.has_helixfs();
            stop(driver.port);
            let _ = write!(line, " {n}");
            first.get_or_insert(n);
            if helixfs {
                first_helixfs.get_or_insert(n);
            }
        }
        let Some(n) = first_helixfs.or(first) else {
            fail("ahci: no ATA disk on any port");
        };
        if !driver.start_port(port_at(n)) {
            fail("ahci: the disk's port did not start again");
        }
        let Some(disk) = driver.identify() else {
            fail("ahci: IDENTIFY DEVICE failed");
        };
        driver.disk = disk;
        driver.interrupts_on();
        let model = core::str::from_utf8(&disk.model).unwrap_or("?").trim();
        let _ = writeln!(
            line,
            "; serving port {n} ({}): \"{model}\", {} sectors of {} bytes, write cache {}",
            if first_helixfs.is_some() { "helixfs on it" } else { "no disk with helixfs: the first" },
            disk.sectors / disk.per_lba,
            disk.per_lba * SECTOR,
            if disk.flush.is_some() { "on" } else { "off" }
        );
        (driver, line)
    }

    /// D3: the port served interrupts (PxIE), and the controller does (GHC.IE), if the message is
    /// in place; then `finish` waits for them. Its flags are clear first.
    fn interrupts_on(&mut self) {
        if !self.interrupts.ready() || self.port == 0 {
            return;
        }
        write32(self.port + P_IS, u32::MAX);
        write32(DEVICE_AT + IS, u32::MAX);
        write32(self.port + P_IE, IE_DONE);
        write32(DEVICE_AT + GHC, read32(DEVICE_AT + GHC) | GHC_IE);
        self.interrupts.set_on(true);
    }

    /// Gives the port the command list and where the device's FISes come, lets it receive them
    /// and, if an ATA disk is there and not busy, starts its engine (10.3.1): whether it did.
    fn start_port(&mut self, port: u64) -> bool {
        if !stop(port) {
            return false;
        }
        let (list, fis) = (self.phys[LIST], self.phys[LIST] + FIS_AT);
        write32(port + P_CLB, list as u32);
        write32(port + P_CLBU, (list >> 32) as u32);
        write32(port + P_FB, fis as u32);
        write32(port + P_FBU, (fis >> 32) as u32);
        write32(port + P_IE, 0);
        write32(port + P_SERR, u32::MAX);
        write32(port + P_IS, u32::MAX);
        write32(port + P_CMD, read32(port + P_CMD) | CMD_SUD | CMD_POD | CMD_FRE);
        // The link: up within a second; nothing at all there after a tenth of one, no device.
        let since = time();
        let linked = wait(SECOND, || {
            let det = read32(port + P_SSTS) & 0xf;
            det == DET_UP || (det == 0 && time() > since + SECOND / 10)
        });
        if !linked || read32(port + P_SSTS) & 0xf != DET_UP {
            stop(port);
            return false;
        }
        // The device's first FIS, with its signature, once it is not busy.
        if !wait(5 * SECOND, || read32(port + P_TFD) & (TFD_BSY | TFD_DRQ) == 0) || read32(port + P_SIG) != SIG_ATA {
            stop(port);
            return false;
        }
        write32(port + P_SERR, u32::MAX);
        write32(port + P_IS, u32::MAX);
        write32(port + P_CMD, read32(port + P_CMD) | CMD_ST);
        self.port = port;
        true
    }

    /// Puts command `ata` in slot 0 and issues it: `count` LBAs at `lba`, to or from `bytes`
    /// bytes of the window from page `first` (or of `page` alone).
    fn issue(&mut self, ata: u8, lba: u64, count: u64, write: bool, first: usize, bytes: u64, page: Option<usize>) {
        let table = self.virt[TABLE];
        let mut fis = [0u8; 20];
        fis[0] = FIS_H2D;
        fis[1] = 0x80; // a command
        fis[2] = ata;
        if ata != ATA_IDENTIFY {
            fis[7] = LBA_MODE;
        }
        for (i, at) in [4, 5, 6, 8, 9, 10].into_iter().enumerate() {
            fis[at] = (lba >> (8 * i)) as u8;
        }
        fis[12] = count as u8;
        fis[13] = (count >> 8) as u8;
        unsafe { core::ptr::write_bytes(table as *mut u8, 0, PRDT_AT as usize) };
        for (i, b) in fis.iter().enumerate() {
            unsafe { ((table + i as u64) as *mut u8).write_volatile(*b) };
        }
        // One PRDT entry a page: the window's pages need not be one after another.
        let pages = bytes.div_ceil(4096) as usize;
        for k in 0..pages {
            let at = table + PRDT_AT + k as u64 * 16;
            let phys = page.map_or(self.phys[WINDOW + first + k], |p| self.phys[p]);
            let n = (bytes - k as u64 * 4096).min(4096);
            write32(at, phys as u32);
            write32(at + 4, (phys >> 32) as u32);
            write32(at + 8, 0);
            write32(at + 12, n as u32 - 1);
        }
        // Its header, the first of the list: the FIS's length (5 double words), whether it
        // writes, how many PRDT entries, and where the table is.
        let header = self.virt[LIST];
        let table_phys = self.phys[TABLE];
        write32(header, 5 | (write as u32) << 6 | (pages as u32) << 16);
        write32(header + 4, 0);
        write32(header + 8, table_phys as u32);
        write32(header + 12, (table_phys >> 32) as u32);
        fence(Ordering::SeqCst);
        let port = self.port;
        wait(5 * SECOND, || read32(port + P_TFD) & (TFD_BSY | TFD_DRQ) == 0);
        write32(port + P_IS, u32::MAX);
        // D3: the controller's flag for the port cleared too, so that its completion interrupts.
        if self.interrupts.on() {
            write32(DEVICE_AT + IS, u32::MAX);
        }
        write32(port + P_CI, 1);
    }

    /// Waits for the command in slot 0: whether it was done well. A failed one leaves the port
    /// ready for the next (6.2.2.1: the engine stopped, the errors cleared, started again).
    fn finish(&mut self) -> bool {
        let port = self.port;
        // D3: waiting for its interrupt, a tick at most each time (without them, as before).
        let interrupts = self.interrupts;
        let end = time() + 30 * SECOND;
        let finished = || read32(port + P_CI) & 1 == 0 || read32(port + P_IS) & IS_ERRORS != 0;
        while !finished() && time() < end {
            interrupts.wait();
        }
        let done = finished();
        fence(Ordering::SeqCst);
        let well = done && read32(port + P_IS) & IS_ERRORS == 0 && read32(port + P_TFD) & (TFD_ERR | TFD_BSY) == 0;
        if !well {
            write32(port + P_CMD, read32(port + P_CMD) & !CMD_ST);
            wait(SECOND / 2, || read32(port + P_CMD) & CMD_CR == 0);
            write32(port + P_SERR, u32::MAX);
            write32(port + P_IS, u32::MAX);
            write32(port + P_CMD, read32(port + P_CMD) | CMD_ST);
        }
        write32(port + P_IS, u32::MAX);
        well
    }

    /// IDENTIFY DEVICE: its size, its sectors' size, its write cache, its model.
    fn identify(&mut self) -> Option<Disk> {
        self.issue(ATA_IDENTIFY, 0, 0, false, 0, 512, Some(IDENTIFY));
        if !self.finish() {
            return None;
        }
        let page = self.virt[IDENTIFY];
        let w = |i: usize| unsafe { ((page + 2 * i as u64) as *const u16).read_volatile() } as u64;
        if w(83) & 1 << 10 == 0 {
            return None; // no 48-bit LBAs
        }
        let lbas = w(100) | w(101) << 16 | w(102) << 32 | w(103) << 48;
        // Word 106, if valid: whether an LBA is longer than 256 words (then words 117 and 118).
        let words = if w(106) & 0xc000 == 0x4000 && w(106) & 1 << 12 != 0 { w(117) | w(118) << 16 } else { 256 };
        let per_lba = match words * 2 {
            512 => 1,
            4096 => 8,
            _ => return None,
        };
        // Word 85 (valid if 87 says so): its write cache on; word 83: FLUSH CACHE EXT.
        let cache = w(87) & 0xc000 == 0x4000 && w(85) & 1 << 5 != 0;
        let flush = cache.then_some(if w(83) & 1 << 13 != 0 { ATA_FLUSH_EXT } else { ATA_FLUSH });
        let mut model = [b' '; 40];
        for i in 0..20 {
            let word = w(27 + i);
            model[2 * i] = (word >> 8) as u8;
            model[2 * i + 1] = word as u8;
        }
        if lbas == 0 {
            return None;
        }
        Some(Disk { sectors: lbas * per_lba, per_lba, flush, model })
    }

    /// Whether block 0 or block 1 of the disk (4096 bytes each) begins with helixfs's mark.
    fn has_helixfs(&mut self) -> bool {
        if self.disk.sectors < 16 || self.request(block::kind::READ, 0, 16) != 0 {
            return false;
        }
        (0..2).any(|p| {
            let at = self.virt[WINDOW + p] as *const [u8; 8];
            unsafe { at.read_volatile() == *MAGIC }
        })
    }

    /// Tells the disk to read or write `sectors` sectors at `sector` from the window's start,
    /// in one command; or to flush.
    fn submit(&mut self, kind: u8, sector: u64, sectors: u64) {
        if kind == block::kind::FLUSH {
            let flush = self.disk.flush.unwrap_or(ATA_FLUSH_EXT);
            return self.issue(flush, 0, 0, false, 0, 0, None);
        }
        let write = kind == block::kind::WRITE;
        let ata = if write { ATA_WRITE_DMA_EXT } else { ATA_READ_DMA_EXT };
        let per_lba = self.disk.per_lba;
        self.issue(ata, sector / per_lba, sectors / per_lba, write, 0, sectors * SECTOR, None);
    }

    fn read(&mut self, sector: u64, sectors: u64) -> u8 {
        self.request(block::kind::READ, sector, sectors)
    }

    /// A read, a write or a flush, done: its status (0 is done well). The window is at most 256
    /// sectors of 512 bytes, which one command moves.
    fn request(&mut self, kind: u8, sector: u64, sectors: u64) -> u8 {
        if kind == block::kind::FLUSH {
            if self.disk.flush.is_none() {
                return 0; // no cache to empty: every write is on the disk when it is done
            }
            self.submit(kind, 0, 0);
            return if self.finish() { 0 } else { DEVICE_ERROR };
        }
        let per_lba = self.disk.per_lba;
        if sectors == 0
            || sectors > WINDOW_SECTORS
            || sector.checked_add(sectors).is_none_or(|e| e > self.disk.sectors)
            || !sector.is_multiple_of(per_lba)
            || !sectors.is_multiple_of(per_lba)
        {
            return BAD_REQUEST;
        }
        self.submit(kind, sector, sectors);
        if self.finish() { 0 } else { DEVICE_ERROR }
    }

    /// The window's first `bytes` bytes.
    fn window(&self, bytes: usize) -> impl Iterator<Item = &[u8]> {
        (0..bytes.div_ceil(4096)).map(move |p| {
            let n = (bytes - p * 4096).min(4096);
            unsafe { core::slice::from_raw_parts(self.virt[WINDOW + p] as *const u8, n) }
        })
    }

    /// The self-test, as virtio-blk's: the whole disk read and hashed, and the first 8 MiB read
    /// alone, each in reads as large as the window. Only the reads are timed.
    fn self_test(&mut self) -> block::Report {
        let mut sha = Sha256::new();
        let (mut sector, mut spent) = (0, 0);
        let all = self.disk.sectors;
        while sector < all {
            let n = (all - sector).min(WINDOW_SECTORS);
            let t0 = cycles();
            if self.read(sector, n) != 0 {
                fail("ahci: a read failed in the self-test");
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
        while at < eight.min(all) {
            self.read(at, WINDOW_SECTORS.min(eight - at).min(all - at));
            at += WINDOW_SECTORS;
        }
        let cycles_8mib = cycles() - t0;
        block::Report { sha256: sha.finish(), bytes: all * SECTOR, cycles: spent, cycles_8mib }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    if arg & start::ROGUE != 0 {
        // Not its own, and not its controller's: it is stopped here.
        let size = map_device(DEVICE, ABAR, DEVICE_AT);
        if size <= 0 {
            fail("ahci: cannot map the controller's registers");
        }
        let byte = unsafe { ((DEVICE_AT + size as u64) as *const u8).read_volatile() };
        exit(byte as u64);
    }
    let (mut driver, line) = Driver::start();
    write(core::str::from_utf8(&line.buf[..line.len]).unwrap_or("ahci: ready\n"));
    if arg & start::SELF_TEST != 0 {
        let report = driver.self_test();
        send(REPORTS, &block::report(&report));
    }
    let number = arg & start::NUMBER;
    let window = driver.virt[WINDOW];
    // An ATA disk has no write protection to say; its cache, if it has one, FLUSH empties.
    let can = if driver.disk.flush.is_some() { block::ready::FLUSH } else { 0 };
    // The window to read and write: the one served puts there what is to be written.
    if share(ANSWERS, &block::ready(driver.disk.sectors, number, can), window, WINDOW_PAGES, true) != 0 {
        fail("ahci: cannot share its window");
    }
    let mut fail_after: Option<u64> = None;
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
        if let Some(left) = fail_after.as_mut() {
            *left -= 1;
            if *left == 0 {
                // Stopped in the middle of a request: the disk has been told to do it.
                let per_lba = driver.disk.per_lba;
                let fits = sectors > 0
                    && sectors <= WINDOW_SECTORS
                    && sector % per_lba == 0
                    && sectors % per_lba == 0
                    && sector.checked_add(sectors).is_some_and(|e| e <= driver.disk.sectors);
                if (kind == block::kind::FLUSH && driver.disk.flush.is_some()) || (kind != block::kind::FLUSH && fits) {
                    driver.submit(kind, sector, sectors);
                }
                let byte = unsafe { (driver.beyond as *const u8).read_volatile() };
                exit(byte as u64);
            }
        }
        let status = driver.request(kind, sector, sectors);
        send(ANSWERS, &block::done(tag, status));
    }
}
