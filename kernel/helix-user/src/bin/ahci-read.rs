//! The SATA disks' driver that only reads (mejora 14), `ahci-read`. D6's `ahci` (ampliacion.md)
//! also writes; this one is for disks that are not Hélix's, such as the PC's own. An AHCI
//! controller, by the Serial ATA AHCI 1.3.1 specification, and the ATA disks on its ports, by
//! ATA/ATAPI-8, as a task in ring 3, like `virtio-blk`: its device by a capability, its
//! registers mapped here, pages for DMA. It polls, without interrupts.
//!
//! It only reads. It has two commands, in `command`, and neither writes to a disk: IDENTIFY
//! DEVICE and READ DMA EXT. Only `Port::run` issues a command, and the command header it
//! builds never has the write bit (`check.sh` checks both). It does not reset the controller:
//! it starts and stops each port with a disk, one at a time, as the firmware left it.
//!
//! Slot 0: the device. Slot 1: its reports to the kernel, one per disk, in the order of the
//! ports. Its argument: how many MiB to read from the start of each disk, timed (P8). First it
//! reads each disk's first MiB alone and hashes it (P5), and it says on its output each port,
//! disk and model it found.
#![no_std]
#![no_main]

use core::fmt::Write as _;
use core::sync::atomic::{Ordering, fence};

use helix_user::block::{self, Report};
use helix_user::sha256::Sha256;
use helix_user::{cycles, device_config, exit, map_device, send, time, write, yield_now};

const DEVICE: u64 = 0;
const REPORTS: u64 = 1;

/// Where its device's registers go (BAR 5, ABAR), and its DMA pages.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
const ABAR: u64 = 5;
const PORTS: usize = 32;
/// The DMA pages: the data (IDENTIFY's answer too), then for each port in use its command list
/// (1 KiB) with its received FISes (256 bytes) after it, and its command table.
const DATA: usize = 0;
const DATA_PAGES: usize = 32;
const PORT_PAGES: usize = DATA + DATA_PAGES;
const MOST_PORTS: usize = 8;
const DMA_PAGES: usize = PORT_PAGES + 2 * MOST_PORTS;
const PAGE: u64 = 4096;

/// The kernel's ticks (helix-kernel's linux.rs, NS_PER_TICK) in a second.
const TICKS_PER_SECOND: u64 = 1_000_000_000 / 524_288;

// The controller's registers (AHCI 1.3.1, 3.1) and each port's (3.3).
const CAP: u64 = 0x00;
const GHC: u64 = 0x04;
const PI: u64 = 0x0c;
const PX_CLB: u64 = 0x00;
const PX_FB: u64 = 0x08;
const PX_IS: u64 = 0x10;
const PX_IE: u64 = 0x14;
const PX_CMD: u64 = 0x18;
const PX_TFD: u64 = 0x20;
const PX_SIG: u64 = 0x24;
const PX_SSTS: u64 = 0x28;
const PX_SERR: u64 = 0x30;
const PX_CI: u64 = 0x38;
const CMD_ST: u32 = 1 << 0;
const CMD_SUD: u32 = 1 << 1;
const CMD_POD: u32 = 1 << 2;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
/// An ATA disk's signature (AHCI 1.3.1, 3.3.9).
const SATA_DISK: u32 = 0x0000_0101;

/// Every command this driver has (ATA/ATAPI-8). There is no other.
mod command {
    pub const IDENTIFY_DEVICE: u8 = 0xec;
    pub const READ_DMA_EXT: u8 = 0x25;
}

fn read32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn write32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}
fn write8(at: u64, v: u8) {
    unsafe { (at as *mut u8).write_volatile(v) }
}

/// A line on its output, written on the stack.
fn say(args: core::fmt::Arguments) {
    struct Line {
        buf: [u8; 200],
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
    let mut line = Line { buf: [0; 200], len: 0 };
    let _ = line.write_fmt(args);
    let _ = line.write_str("\n");
    write(core::str::from_utf8(&line.buf[..line.len]).unwrap_or("ahci-read: ?\n"));
}

fn fail(why: &str) -> ! {
    write(why);
    write("\n");
    exit(1)
}

/// Waits until `done`, at most `seconds`; false if it never was.
fn wait_until(seconds: u64, mut done: impl FnMut() -> bool) -> bool {
    let start = time();
    while !done() {
        if time() - start > seconds * TICKS_PER_SECOND {
            return false;
        }
        yield_now();
    }
    true
}

struct Dma {
    virt: [u64; DMA_PAGES],
    phys: [u64; DMA_PAGES],
}

/// A port with an ATA disk on it, started.
struct Port {
    number: usize,
    at: u64,
    /// Its command list's page (the received FISes at 0x400) and its command table's.
    list: usize,
    table: usize,
    sectors: u64,
    sector_size: u64,
}

impl Port {
    /// Stops the port's command engine and its FIS receiving, as AHCI 1.3.1, 10.1.2 asks
    /// before they are moved.
    fn stop(at: u64) -> bool {
        let cmd = read32(at + PX_CMD);
        write32(at + PX_CMD, cmd & !CMD_ST);
        if !wait_until(1, || read32(at + PX_CMD) & CMD_CR == 0) {
            return false;
        }
        write32(at + PX_CMD, read32(at + PX_CMD) & !CMD_FRE);
        wait_until(1, || read32(at + PX_CMD) & CMD_FR == 0)
    }

    /// The port's command list and FISes on its pages, its errors cleared, no interrupts,
    /// and its engine started once the disk is not busy (AHCI 1.3.1, 10.3.1).
    fn start(number: usize, dma: &Dma, list: usize, table: usize) -> Option<Port> {
        let at = DEVICE_AT + 0x100 + number as u64 * 0x80;
        if !Port::stop(at) {
            say(format_args!("ahci-read: port {number} did not stop"));
            return None;
        }
        let base = dma.phys[list];
        write32(at + PX_CLB, base as u32);
        write32(at + PX_CLB + 4, (base >> 32) as u32);
        write32(at + PX_FB, (base + 0x400) as u32);
        write32(at + PX_FB + 4, ((base + 0x400) >> 32) as u32);
        write32(at + PX_SERR, u32::MAX);
        write32(at + PX_IS, u32::MAX);
        write32(at + PX_IE, 0);
        // Spun up and powered on, with its FISes received (as D6's ahci): the firmware leaves a
        // port it did not boot from as it found it, with no link. The link within a second;
        // nothing at all there after a tenth of one, no device. A link is not a write.
        write32(at + PX_CMD, read32(at + PX_CMD) | CMD_SUD | CMD_POD | CMD_FRE);
        let since = time();
        let linked = wait_until(1, || {
            let det = read32(at + PX_SSTS) & 0xf;
            det == 3 || (det == 0 && time() - since > TICKS_PER_SECOND / 10)
        });
        if !linked || read32(at + PX_SSTS) & 0xf != 3 {
            Port::stop(at);
            return None;
        }
        if !wait_until(5, || read32(at + PX_TFD) & 0x88 == 0) {
            say(format_args!("ahci-read: the disk on port {number} stayed busy"));
            Port::stop(at);
            return None;
        }
        if read32(at + PX_SIG) != SATA_DISK {
            Port::stop(at);
            return None;
        }
        write32(at + PX_CMD, read32(at + PX_CMD) | CMD_ST);
        Some(Port { number, at, list, table, sectors: 0, sector_size: 512 })
    }

    /// Issues `command` on slot 0 for `sectors` sectors from `lba`, its data into the first
    /// `bytes` bytes of the data pages (one PRD a page), and waits for it: whether it went well.
    fn run(&self, dma: &Dma, command: u8, lba: u64, sectors: u16, bytes: u64) -> bool {
        let pages = bytes.div_ceil(PAGE) as usize;
        // The command table: the FIS, then the PRDs (AHCI 1.3.1, 4.2.3).
        let table = dma.virt[self.table];
        unsafe { core::ptr::write_bytes(table as *mut u8, 0, 0x80) };
        write8(table, 0x27); // a register FIS, host to device
        write8(table + 1, 0x80); // it is a command
        write8(table + 2, command);
        write8(table + 4, lba as u8);
        write8(table + 5, (lba >> 8) as u8);
        write8(table + 6, (lba >> 16) as u8);
        write8(table + 7, 0x40); // LBA addressing
        write8(table + 8, (lba >> 24) as u8);
        write8(table + 9, (lba >> 32) as u8);
        write8(table + 10, (lba >> 40) as u8);
        write8(table + 12, sectors as u8);
        write8(table + 13, (sectors >> 8) as u8);
        for p in 0..pages {
            let prd = table + 0x80 + p as u64 * 16;
            let n = (bytes - p as u64 * PAGE).min(PAGE);
            write32(prd, dma.phys[DATA + p] as u32);
            write32(prd + 4, (dma.phys[DATA + p] >> 32) as u32);
            write32(prd + 8, 0);
            write32(prd + 12, (n - 1) as u32);
        }
        // The command header, slot 0: a FIS of 5 double words and so many PRDs. Never the
        // write bit (6).
        let header = dma.virt[self.list];
        write32(header, (pages as u32) << 16 | 5);
        write32(header + 4, 0);
        write32(header + 8, dma.phys[self.table] as u32);
        write32(header + 12, (dma.phys[self.table] >> 32) as u32);
        write32(self.at + PX_IS, u32::MAX);
        fence(Ordering::SeqCst);
        write32(self.at + PX_CI, 1);
        let finished = wait_until(10, || read32(self.at + PX_CI) & 1 == 0 || read32(self.at + PX_IS) & 1 << 30 != 0);
        fence(Ordering::SeqCst);
        finished && read32(self.at + PX_IS) & 1 << 30 == 0 && read32(self.at + PX_TFD) & 1 == 0
    }

    /// IDENTIFY DEVICE: the disk's size, its sector size and its model.
    fn identify(&mut self, dma: &Dma) -> bool {
        if !self.run(dma, command::IDENTIFY_DEVICE, 0, 0, 512) {
            return false;
        }
        let page = unsafe { core::slice::from_raw_parts(dma.virt[DATA] as *const u8, 512) };
        let word = |n: usize| u16::from_le_bytes([page[2 * n], page[2 * n + 1]]);
        // The model: words 27 to 46, each word's two characters the other way round.
        let mut model = [0u8; 40];
        for i in 0..20 {
            let w = word(27 + i);
            model[2 * i] = (w >> 8) as u8;
            model[2 * i + 1] = w as u8;
        }
        if word(83) & 1 << 10 == 0 {
            say(format_args!("ahci-read: the disk on port {} has no 48-bit addresses", self.number));
            return false;
        }
        self.sectors = (0..4).fold(0u64, |s, i| s | (word(100 + i) as u64) << (16 * i));
        // Word 106: a logical sector longer than 256 words, its size in words 117 and 118.
        let info = word(106);
        if info & 0xc000 == 0x4000 && info & 1 << 12 != 0 {
            self.sector_size = 2 * (word(117) as u64 | (word(118) as u64) << 16);
        }
        if !matches!(self.sector_size, 512 | 4096) {
            say(format_args!("ahci-read: the disk on port {} has sectors of {} bytes", self.number, self.sector_size));
            return false;
        }
        let model = core::str::from_utf8(&model).unwrap_or("?").trim();
        say(format_args!(
            "ahci-read: port {}, {model}, {} sectors of {} bytes ({} MiB)",
            self.number,
            self.sectors,
            self.sector_size,
            (self.sectors * self.sector_size) >> 20
        ));
        true
    }

    /// Reads `bytes` bytes from the start of the disk, hashing them if `sha` is given: the
    /// cycles the reads took.
    fn read_start(&self, dma: &Dma, bytes: u64, mut sha: Option<&mut Sha256>) -> u64 {
        let (mut sector, end) = (0, (bytes / self.sector_size).min(self.sectors));
        let per_read = DATA_PAGES as u64 * PAGE / self.sector_size;
        let mut spent = 0;
        while sector < end {
            let n = (end - sector).min(per_read);
            let t0 = cycles();
            if !self.run(dma, command::READ_DMA_EXT, sector, n as u16, n * self.sector_size) {
                fail("ahci-read: a read failed");
            }
            spent += cycles() - t0;
            if let Some(sha) = sha.as_mut() {
                let bytes = n * self.sector_size;
                for p in 0..bytes.div_ceil(PAGE) as usize {
                    let len = (bytes - p as u64 * PAGE).min(PAGE) as usize;
                    sha.update(unsafe { core::slice::from_raw_parts(dma.virt[DATA + p] as *const u8, len) });
                }
            }
            sector += n;
        }
        spent
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let mut config = [0u8; 256];
    if device_config(DEVICE, &mut config) != 256 {
        fail("ahci-read: no device");
    }
    // Mass storage (01h), SATA (06h), AHCI 1.0 (01h).
    if (config[0x0b], config[0x0a], config[0x09]) != (0x01, 0x06, 0x01) {
        fail("ahci-read: not an AHCI controller");
    }
    if map_device(DEVICE, ABAR, DEVICE_AT) < 0x180 {
        fail("ahci-read: cannot map the controller's registers");
    }
    let cap = read32(DEVICE_AT + CAP);
    if cap & 1 << 31 == 0 {
        fail("ahci-read: the controller has no 64-bit addresses");
    }
    // AHCI mode, without the legacy interface; interrupts off.
    write32(DEVICE_AT + GHC, (read32(DEVICE_AT + GHC) | 1 << 31) & !(1 << 1));
    // Every port the controller has, stopped before their DMA pages exist: the kernel lets go
    // of the pages a driver before this one had only now, when no port can write to them.
    // Whether a disk is there is found as each starts (its link, then its signature).
    let implemented = read32(DEVICE_AT + PI);
    let mut with_disk = [false; PORTS];
    for (n, disk) in with_disk.iter_mut().enumerate() {
        let at = DEVICE_AT + 0x100 + n as u64 * 0x80;
        if implemented & 1 << n != 0 {
            *disk = Port::stop(at);
        }
    }
    let mut dma = Dma { virt: [0; DMA_PAGES], phys: [0; DMA_PAGES] };
    if helix_user::dma(DEVICE, DMA_AT, &mut dma.phys) != DMA_PAGES as i64 {
        fail("ahci-read: no pages for DMA");
    }
    for (i, v) in dma.virt.iter_mut().enumerate() {
        *v = DMA_AT + i as u64 * PAGE;
    }
    let mut used = 0;
    let mut disks = 0;
    for n in 0..PORTS {
        if !with_disk[n] || used == MOST_PORTS {
            continue;
        }
        // A port with no disk is stopped again by `start`, and its pages go to the next one.
        let (list, table) = (PORT_PAGES + 2 * used, PORT_PAGES + 2 * used + 1);
        let Some(mut port) = Port::start(n, &dma, list, table) else { continue };
        used += 1;
        if !port.identify(&dma) {
            Port::stop(port.at);
            continue;
        }
        let disk = port.sectors * port.sector_size;
        // P5: the first MiB, hashed.
        let mut sha = Sha256::new();
        let first = (1u64 << 20).min(disk);
        let first_cycles = port.read_start(&dma, first, Some(&mut sha));
        // P8: so many MiB from the start, timed.
        let timed = ((arg & 0xffff_ffff) << 20).min(disk);
        let timed_cycles = port.read_start(&dma, timed, None);
        let report = Report { sha256: sha.finish(), bytes: timed, cycles: timed_cycles, cycles_8mib: first_cycles };
        send(REPORTS, &block::report(&report));
        Port::stop(port.at);
        disks += 1;
    }
    say(format_args!("ahci-read: {disks} disks read, each port stopped again"));
    exit(0)
}
