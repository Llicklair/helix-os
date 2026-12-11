//! A disk's driver for NVMe (docs/ampliacion.md, D1): the disks of today's PCs, and QEMU's
//! `-device nvme`, by the NVM Express base specification 1.4, as a task in ring 3, as the
//! virtio-blk driver is. The kernel gives it, by a capability, its controller: its configuration
//! space, its registers (BAR 0) mapped here and pages for DMA whose physical addresses it is told.
//! It does not wait for interrupts: it polls its completion queues, giving its turn up meanwhile.
//!
//! It speaks the same protocol as virtio-blk (block-protocol.rs), on the same slots, so the file
//! server does not know which disk it has. Slot 0: requests asked of it. Slot 1: its answers,
//! and READY (with its window). Slot 2: the controller. Slot 3: its report to the kernel.
//! Started with SELF_TEST, it first reads the whole disk; with ROGUE, it touches the byte after
//! its controller's registers, which is nobody's, and is stopped there.
//!
//! One admin queue and one I/O queue, with one command at a time in each: the file server asks
//! one request at a time. Namespace 1, with sectors (LBAs) of 512 or 4096 bytes: the protocol's
//! sectors are 512 bytes, and with 4096 a request has to be whole LBAs.
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use helix_user::block::{self, SECTOR, WINDOW_PAGES, WINDOW_SECTORS, start};
use helix_user::irq::Interrupts;
use helix_user::sha256::Sha256;
use helix_user::{cycles, device_config, dma, exit, map_device, receive, send, share, write, yield_now};

const REQUESTS: u64 = 0;
const ANSWERS: u64 = 1;
const DEVICE: u64 = 2;
const REPORTS: u64 = 3;

/// Where its controller's registers go, and its DMA pages.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
/// The admin queues, the I/O queues, a page for what Identify says, one for a PRP list, then
/// the window.
const ADMIN_SQ: usize = 0;
const ADMIN_CQ: usize = 1;
const IO_SQ: usize = 2;
const IO_CQ: usize = 3;
const IDENTIFY: usize = 4;
const PRP_LIST: usize = 5;
const WINDOW: usize = 6;
const DMA_PAGES: usize = WINDOW + WINDOW_PAGES as usize;
const _: () = assert!(DMA_PAGES <= 64); // what one `dma` call gives at most

/// Each queue's entries: a submission queue of 64-byte commands and a completion queue of
/// 16-byte entries, each in its own page.
const ADMIN_ENTRIES: u16 = 16;
const IO_ENTRIES: u16 = 64;

// The controller's registers (NVMe 1.4, 3.1).
const CAP: u64 = 0x00;
const VS: u64 = 0x08;
const CC: u64 = 0x14;
const CSTS: u64 = 0x1c;
const AQA: u64 = 0x24;
const ASQ: u64 = 0x28;
const ACQ: u64 = 0x30;
const DOORBELLS: u64 = 0x1000;

// CC: enable, the NVM command set, 4 KiB pages, round robin, and the entries' sizes (2^6, 2^4).
const CC_ENABLE: u32 = 1;
const CC_ENTRY_SIZES: u32 = 6 << 16 | 4 << 20;
const CSTS_READY: u32 = 1;
const CSTS_FATAL: u32 = 2;

// Admin commands (5) and NVM commands (6).
const ADMIN_CREATE_SQ: u8 = 0x01;
const ADMIN_CREATE_CQ: u8 = 0x05;
const ADMIN_IDENTIFY: u8 = 0x06;
const NVM_FLUSH: u8 = 0x00;
const NVM_WRITE: u8 = 0x01;
const NVM_READ: u8 = 0x02;

/// What the driver answers for a request it does not send to the controller.
const BAD_REQUEST: u8 = 0xfe;
const READ_ONLY: u8 = 0xfd;
/// A command the controller answered with an error.
const DEVICE_ERROR: u8 = 0xfc;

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
fn page_u32(page: u64, at: usize) -> u32 {
    unsafe { ((page + at as u64) as *const u32).read_volatile() }
}
fn page_u64(page: u64, at: usize) -> u64 {
    page_u32(page, at) as u64 | (page_u32(page, at + 4) as u64) << 32
}

fn fail(why: &str) -> ! {
    write(why);
    exit(1)
}

/// One pair of queues: where each is, here and for the controller, its doorbells, and where
/// the driver is in each.
struct Queues {
    sq: u64,
    cq: u64,
    entries: u16,
    sq_doorbell: u64,
    cq_doorbell: u64,
    tail: u16,
    head: u16,
    /// The phase tag the next completion carries (it flips every time round).
    phase: u16,
    next_id: u16,
    /// D3: the controller's interrupts for this completion queue, if it sends them.
    interrupts: Interrupts,
}

impl Queues {
    fn new(sq: u64, cq: u64, entries: u16, registers: u64, id: u64, stride: u64, interrupts: Interrupts) -> Queues {
        Queues {
            interrupts,
            sq,
            cq,
            entries,
            sq_doorbell: registers + DOORBELLS + 2 * id * stride,
            cq_doorbell: registers + DOORBELLS + (2 * id + 1) * stride,
            tail: 0,
            head: 0,
            phase: 1,
            next_id: 0,
        }
    }

    /// Puts one command in the submission queue and rings its doorbell: `dwords` 10 to 15.
    fn submit(&mut self, opcode: u8, nsid: u32, prp1: u64, prp2: u64, dwords: [u32; 6]) -> u16 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let at = self.sq + self.tail as u64 * 64;
        let mut command = [0u32; 16];
        command[0] = opcode as u32 | (id as u32) << 16;
        command[1] = nsid;
        command[6] = prp1 as u32;
        command[7] = (prp1 >> 32) as u32;
        command[8] = prp2 as u32;
        command[9] = (prp2 >> 32) as u32;
        command[10..16].copy_from_slice(&dwords);
        for (i, w) in command.iter().enumerate() {
            write32(at + i as u64 * 4, *w);
        }
        self.tail = (self.tail + 1) % self.entries;
        fence(Ordering::SeqCst);
        write32(self.sq_doorbell, self.tail as u32);
        id
    }

    /// Waits for the completion of command `id`: its status (0 is done well).
    fn complete(&mut self, id: u16) -> u16 {
        loop {
            let at = self.cq + self.head as u64 * 16;
            let word = read32(at + 12);
            if (word >> 16) as u16 & 1 != self.phase {
                // D3: its interrupt, a tick at most; without them, the turn given up (as before).
                self.interrupts.wait();
                continue;
            }
            fence(Ordering::SeqCst);
            let (cid, status) = (word as u16, (word >> 17) as u16);
            self.head += 1;
            if self.head == self.entries {
                self.head = 0;
                self.phase ^= 1;
            }
            write32(self.cq_doorbell, self.head as u32);
            if cid == id {
                return status;
            }
        }
    }

    fn command(&mut self, opcode: u8, nsid: u32, prp1: u64, prp2: u64, dwords: [u32; 6]) -> u16 {
        let id = self.submit(opcode, nsid, prp1, prp2, dwords);
        self.complete(id)
    }
}

struct Driver {
    /// The first byte after the registers' BAR, which is nobody's.
    beyond: u64,
    virt: [u64; DMA_PAGES],
    phys: [u64; DMA_PAGES],
    io: Queues,
    /// Namespace 1: its size in 512-byte sectors, and how many of them make one of its LBAs.
    sectors: u64,
    per_lba: u64,
    /// The most pages one command moves (MDTS), at most the window.
    max_pages: u64,
    /// The controller has a volatile write cache (Flush empties it); the namespace is
    /// write-protected.
    flush: bool,
    read_only: bool,
}

/// Waits for CSTS.RDY to be `ready`, at most CAP.TO × 500 ms (counted in the controller's own
/// terms: turns given up, generously); a fatal status ends it.
fn wait_ready(registers: u64, ready: bool, timeout: u64) {
    let mut turns: u64 = 0;
    loop {
        let status = read32(registers + CSTS);
        if status & CSTS_FATAL != 0 {
            fail("nvme: the controller says it has a fatal error");
        }
        if (status & CSTS_READY != 0) == ready {
            return;
        }
        turns += 1;
        if turns > timeout.max(1) * 200_000 {
            fail("nvme: the controller did not get ready in time");
        }
        yield_now();
    }
}

impl Driver {
    /// Resets the controller, gives it its admin queues, enables it, asks what it and namespace
    /// 1 are (Identify), and makes one I/O queue pair (NVMe 1.4, 7.6.1).
    fn start() -> Driver {
        let mut config = [0u8; 256];
        if device_config(DEVICE, &mut config) != 256 {
            fail("nvme: no controller");
        }
        if config[0x0b] != 0x01 || config[0x0a] != 0x08 || config[0x09] != 0x02 {
            fail("nvme: the device is not an NVMe controller");
        }
        let size = map_device(DEVICE, 0, DEVICE_AT);
        if size <= 0 {
            fail("nvme: cannot map the controller's registers");
        }
        let registers = DEVICE_AT;
        // D3: the controller's interrupts: MSI-X entry 0 (or its MSI), which the admin completion
        // queue always uses, and the I/O one is given below. Never a reason to fail.
        let mut interrupts = Interrupts::with_entry_zero(DEVICE, &config, |bar| bar == 0);
        interrupts.set_on(interrupts.ready());
        let cap = read64(registers + CAP);
        let most = (cap & 0xffff) as u16 + 1;
        let stride = 4u64 << ((cap >> 32) & 0xf);
        let timeout = (cap >> 24) & 0xff;
        if (cap >> 37) & 1 == 0 {
            fail("nvme: the controller has no NVM command set");
        }
        if (cap >> 48) & 0xf != 0 {
            fail("nvme: the controller does not take 4 KiB pages");
        }
        if most < ADMIN_ENTRIES || most < IO_ENTRIES {
            fail("nvme: the controller's queues are too small");
        }
        if read32(registers + VS) >> 16 == 0 {
            fail("nvme: no version");
        }
        // Disabled first, then memory for it: the kernel lets go of the pages a driver before
        // this one had only now, when the controller can no longer write to them.
        write32(registers + CC, 0);
        wait_ready(registers, false, timeout);
        let mut phys = [0u64; DMA_PAGES];
        if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
            fail("nvme: no pages for DMA");
        }
        let mut virt = [0u64; DMA_PAGES];
        for (i, v) in virt.iter_mut().enumerate() {
            *v = DMA_AT + i as u64 * 4096;
            unsafe { core::ptr::write_bytes(*v as *mut u8, 0, 4096) };
        }
        write32(registers + AQA, (ADMIN_ENTRIES as u32 - 1) | (ADMIN_ENTRIES as u32 - 1) << 16);
        write64(registers + ASQ, phys[ADMIN_SQ]);
        write64(registers + ACQ, phys[ADMIN_CQ]);
        write32(registers + CC, CC_ENABLE | CC_ENTRY_SIZES);
        wait_ready(registers, true, timeout);
        let mut admin = Queues::new(virt[ADMIN_SQ], virt[ADMIN_CQ], ADMIN_ENTRIES, registers, 0, stride, interrupts);

        // What the controller is (CNS 1): its largest transfer and whether it caches writes.
        if admin.command(ADMIN_IDENTIFY, 0, phys[IDENTIFY], 0, [1, 0, 0, 0, 0, 0]) != 0 {
            fail("nvme: Identify of the controller failed");
        }
        let identify = virt[IDENTIFY];
        let mdts = unsafe { ((identify + 77) as *const u8).read_volatile() };
        let flush = unsafe { ((identify + 525) as *const u8).read_volatile() } & 1 != 0;
        let max_pages = if mdts == 0 { WINDOW_PAGES } else { (1u64 << mdts.min(16)).min(WINDOW_PAGES) };

        // Namespace 1 (CNS 0): its size, and the size of its LBAs.
        if admin.command(ADMIN_IDENTIFY, 1, phys[IDENTIFY], 0, [0; 6]) != 0 {
            fail("nvme: Identify of namespace 1 failed");
        }
        let lbas = page_u64(identify, 0);
        let format = unsafe { ((identify + 26) as *const u8).read_volatile() } & 0xf;
        let lba_shift = (page_u32(identify, 128 + 4 * format as usize) >> 16) & 0xff;
        let read_only = unsafe { ((identify + 99) as *const u8).read_volatile() } & 1 != 0;
        let per_lba = match lba_shift {
            9 => 1,
            12 => 8,
            _ => fail("nvme: namespace 1's sectors are neither 512 nor 4096 bytes"),
        };
        if lbas == 0 {
            fail("nvme: namespace 1 is empty");
        }

        // One I/O queue pair, number 1, physically contiguous; D3: its completions interrupt on
        // vector 0 (IEN) if the controller's interrupts are in place, else none, and it polls.
        let entries = (IO_ENTRIES as u32 - 1) << 16 | 1;
        let ien = if interrupts.on() { 1 << 1 } else { 0 };
        if admin.command(ADMIN_CREATE_CQ, 0, phys[IO_CQ], 0, [entries, 1 | ien, 0, 0, 0, 0]) != 0 {
            fail("nvme: the I/O completion queue was refused");
        }
        if admin.command(ADMIN_CREATE_SQ, 0, phys[IO_SQ], 0, [entries, 1 << 16 | 1, 0, 0, 0, 0]) != 0 {
            fail("nvme: the I/O submission queue was refused");
        }
        let io = Queues::new(virt[IO_SQ], virt[IO_CQ], IO_ENTRIES, registers, 1, stride, interrupts);
        Driver {
            beyond: registers + size as u64,
            virt,
            phys,
            io,
            sectors: lbas * per_lba,
            per_lba,
            max_pages,
            flush,
            read_only,
        }
    }

    /// The window's pages from `first` for a command of `pages` pages: PRP1, and PRP2 (the
    /// second page itself, or a list of the rest).
    fn prps(&mut self, first: usize, pages: usize) -> (u64, u64) {
        let prp1 = self.phys[WINDOW + first];
        let prp2 = match pages {
            0 | 1 => 0,
            2 => self.phys[WINDOW + first + 1],
            _ => {
                let list = self.virt[PRP_LIST];
                for k in 1..pages {
                    unsafe { ((list + (k as u64 - 1) * 8) as *mut u64).write_volatile(self.phys[WINDOW + first + k]) };
                }
                fence(Ordering::SeqCst);
                self.phys[PRP_LIST]
            }
        };
        (prp1, prp2)
    }

    /// Tells the controller to read or write `sectors` sectors at `sector` from where the window
    /// starts, `pages` pages from `first`, in one command; or to flush.
    fn submit(&mut self, kind: u8, sector: u64, sectors: u64, first: usize) -> u16 {
        if kind == block::kind::FLUSH {
            return self.io.submit(NVM_FLUSH, 1, 0, 0, [0; 6]);
        }
        let pages = (sectors * SECTOR).div_ceil(4096) as usize;
        let (prp1, prp2) = self.prps(first, pages);
        let (lba, count) = (sector / self.per_lba, sectors / self.per_lba);
        let opcode = if kind == block::kind::WRITE { NVM_WRITE } else { NVM_READ };
        self.io.submit(opcode, 1, prp1, prp2, [lba as u32, (lba >> 32) as u32, count as u32 - 1, 0, 0, 0])
    }

    fn read(&mut self, sector: u64, sectors: u64) -> u8 {
        self.request(block::kind::READ, sector, sectors)
    }

    /// A read, a write or a flush, done: its status (0 is done well). A request larger than one
    /// command moves goes as several, one after another.
    fn request(&mut self, kind: u8, sector: u64, sectors: u64) -> u8 {
        if kind == block::kind::FLUSH {
            if !self.flush {
                return 0; // no cache to empty: every write is on the disk when it is done
            }
            let id = self.submit(kind, 0, 0, 0);
            return if self.io.complete(id) == 0 { 0 } else { DEVICE_ERROR };
        }
        if sectors == 0
            || sectors > WINDOW_SECTORS
            || sector.checked_add(sectors).is_none_or(|e| e > self.sectors)
            || !sector.is_multiple_of(self.per_lba)
            || !sectors.is_multiple_of(self.per_lba)
        {
            return BAD_REQUEST;
        }
        if kind == block::kind::WRITE && self.read_only {
            return READ_ONLY;
        }
        let per_command = self.max_pages * 4096 / SECTOR;
        let mut done = 0;
        while done < sectors {
            let n = (sectors - done).min(per_command);
            let id = self.submit(kind, sector + done, n, (done * SECTOR / 4096) as usize);
            if self.io.complete(id) != 0 {
                return DEVICE_ERROR;
            }
            done += n;
        }
        0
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
        while sector < self.sectors {
            let n = (self.sectors - sector).min(WINDOW_SECTORS);
            let t0 = cycles();
            if self.read(sector, n) != 0 {
                fail("nvme: a read failed in the self-test");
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
        while at < eight.min(self.sectors) {
            self.read(at, WINDOW_SECTORS.min(eight - at).min(self.sectors - at));
            at += WINDOW_SECTORS;
        }
        let cycles_8mib = cycles() - t0;
        block::Report { sha256: sha.finish(), bytes: self.sectors * SECTOR, cycles: spent, cycles_8mib }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    if arg & start::ROGUE != 0 {
        // Not its own, and not its controller's: it is stopped here.
        let size = map_device(DEVICE, 0, DEVICE_AT);
        if size <= 0 {
            fail("nvme: cannot map the controller's registers");
        }
        let byte = unsafe { ((DEVICE_AT + size as u64) as *const u8).read_volatile() };
        exit(byte as u64);
    }
    let mut driver = Driver::start();
    if arg & start::SELF_TEST != 0 {
        let report = driver.self_test();
        send(REPORTS, &block::report(&report));
    }
    let number = arg & start::NUMBER;
    let window = driver.virt[WINDOW];
    let can =
        if driver.read_only { block::ready::READ_ONLY } else { 0 } | if driver.flush { block::ready::FLUSH } else { 0 };
    // The window to read and write: the one served puts there what is to be written.
    if share(ANSWERS, &block::ready(driver.sectors, number, can), window, WINDOW_PAGES, true) != 0 {
        fail("nvme: cannot share its window");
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
                // Stopped in the middle of a request: the controller has been told to do it.
                let n = sectors.min(driver.max_pages * 4096 / SECTOR);
                let whole = sector % driver.per_lba == 0 && n % driver.per_lba == 0;
                if kind == block::kind::FLUSH
                    || (n > 0
                        && whole
                        && sectors <= WINDOW_SECTORS
                        && (kind != block::kind::WRITE || !driver.read_only))
                {
                    driver.submit(kind, sector, n, 0);
                }
                let byte = unsafe { (driver.beyond as *const u8).read_volatile() };
                exit(byte as u64);
            }
        }
        let status = driver.request(kind, sector, sectors);
        send(ANSWERS, &block::done(tag, status));
    }
}
