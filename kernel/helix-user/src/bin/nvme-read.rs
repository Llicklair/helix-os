//! The NVMe disks' driver that only reads (mejora 14), `nvme-read`. D1's `nvme` (ampliacion.md)
//! also writes; this one is for disks that are not Hélix's, such as the PC's own. An NVMe
//! controller, by the NVM Express Base Specification 1.4, as a task in ring 3, like
//! `virtio-blk`. The kernel gives it its device by a capability: its configuration space, its
//! registers mapped here, and pages for DMA whose physical addresses it is told. It polls,
//! without interrupts.
//!
//! It only reads. It has four commands, in `command`, and none of them writes to the disk:
//! IDENTIFY, CREATE I/O COMPLETION QUEUE and CREATE I/O SUBMISSION QUEUE, which set the
//! controller up, and READ. Only `Driver::read` puts a command on the I/O queue, and it is a
//! READ (`check.sh` checks both). At the end it tells the controller it is shutting down
//! (CC.SHN, normal), as an operating system does before the power goes, and stops.
//!
//! Slot 0: the device. Slot 1: its report to the kernel. Its argument: how many MiB to read
//! from the start of the disk, timed (P8). First it reads the first MiB alone and hashes it
//! (P5), and it says on its output which controller and disk it found.
#![no_std]
#![no_main]

use core::fmt::Write as _;
use core::sync::atomic::{Ordering, fence};

use helix_user::block::{self, Report};
use helix_user::sha256::Sha256;
use helix_user::{cycles, device_config, dma, exit, map_device, send, time, write, yield_now};

const DEVICE: u64 = 0;
const REPORTS: u64 = 1;

/// Where its device's registers go, and its DMA pages.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
/// The DMA pages: each queue, IDENTIFY's answer, a PRP list, then the data.
const ADMIN_SQ: usize = 0;
const ADMIN_CQ: usize = 1;
const IO_SQ: usize = 2;
const IO_CQ: usize = 3;
const IDENTIFY_PAGE: usize = 4;
const PRP_LIST: usize = 5;
const DATA: usize = 6;
const DATA_PAGES: usize = 32;
const DMA_PAGES: usize = DATA + DATA_PAGES;
const PAGE: u64 = 4096;
/// Commands in each queue: 64 of 64 bytes are a page, and their completions (16 bytes) fit too.
const ENTRIES: u16 = 64;

/// The kernel's ticks (helix-kernel's linux.rs, NS_PER_TICK) in a second.
const TICKS_PER_SECOND: u64 = 1_000_000_000 / 524_288;

// The controller's registers (NVMe 1.4, 3.1).
const CAP: u64 = 0x00;
const CC: u64 = 0x14;
const CSTS: u64 = 0x1c;
const AQA: u64 = 0x24;
const ASQ: u64 = 0x28;
const ACQ: u64 = 0x30;
const DOORBELLS: u64 = 0x1000;

/// Every command this driver has (NVMe 1.4, 5 and 6). There is no other.
mod command {
    pub const IDENTIFY: u8 = 0x06;
    pub const CREATE_IO_CQ: u8 = 0x05;
    pub const CREATE_IO_SQ: u8 = 0x01;
    pub const READ: u8 = 0x02;
}

fn read32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn read64(at: u64) -> u64 {
    unsafe { (at as *const u64).read_volatile() }
}
fn write32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}
fn write64(at: u64, v: u64) {
    unsafe { (at as *mut u64).write_volatile(v) }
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
    write(core::str::from_utf8(&line.buf[..line.len]).unwrap_or("nvme-read: ?\n"));
}

fn fail(why: &str) -> ! {
    write(why);
    write("\n");
    exit(1)
}

/// Waits until `done`, at most `ticks` of the kernel's.
fn wait_until(ticks: u64, mut done: impl FnMut() -> bool, why: &str) {
    let start = time();
    while !done() {
        if time() - start > ticks {
            fail(why);
        }
        yield_now();
    }
}

/// A submission queue and its completion queue.
struct Queue {
    sq: u64,
    cq: u64,
    sq_doorbell: u64,
    cq_doorbell: u64,
    tail: u16,
    head: u16,
    /// The phase a new completion has: it flips each time round the queue.
    phase: u32,
    next_id: u16,
}

impl Queue {
    fn new(sq: u64, cq: u64, id: u64, stride: u64) -> Queue {
        Queue {
            sq,
            cq,
            sq_doorbell: DEVICE_AT + DOORBELLS + 2 * id * stride,
            cq_doorbell: DEVICE_AT + DOORBELLS + (2 * id + 1) * stride,
            tail: 0,
            head: 0,
            phase: 1,
            next_id: 0,
        }
    }

    /// Puts `words` (the command's 16 double words, its identifier set here) on the queue,
    /// and waits for its completion: its status (0 is done well).
    fn run(&mut self, mut words: [u32; 16]) -> u16 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        words[0] |= (id as u32) << 16;
        let at = self.sq + self.tail as u64 * 64;
        for (i, w) in words.iter().enumerate() {
            write32(at + i as u64 * 4, *w);
        }
        self.tail = (self.tail + 1) % ENTRIES;
        fence(Ordering::SeqCst);
        write32(self.sq_doorbell, self.tail as u32);
        let entry = self.cq + self.head as u64 * 16;
        let phase = self.phase;
        wait_until(
            10 * TICKS_PER_SECOND,
            || read32(entry + 12) >> 16 & 1 == phase,
            "nvme-read: a command did not complete",
        );
        fence(Ordering::SeqCst);
        let last = read32(entry + 12);
        self.head += 1;
        if self.head == ENTRIES {
            self.head = 0;
            self.phase ^= 1;
        }
        write32(self.cq_doorbell, self.head as u32);
        if last & 0xffff != id as u32 {
            fail("nvme-read: a completion for another command");
        }
        (last >> 17) as u16
    }
}

struct Driver {
    virt: [u64; DMA_PAGES],
    phys: [u64; DMA_PAGES],
    admin: Queue,
    io: Queue,
    timeout: u64,
    namespace: u32,
    blocks: u64,
    block_size: u64,
    /// The most a READ reads here: the data pages, or less if the controller says so (MDTS).
    most: u64,
}

impl Driver {
    /// Stops the controller, gives it its admin queues on fresh DMA pages, starts it, finds
    /// its first namespace and makes one I/O queue (NVMe 1.4, 7.6.1).
    fn start() -> Driver {
        let mut config = [0u8; 256];
        if device_config(DEVICE, &mut config) != 256 {
            fail("nvme-read: no device");
        }
        // Mass storage (01h), non-volatile memory (08h), NVM Express (02h).
        if (config[0x0b], config[0x0a], config[0x09]) != (0x01, 0x08, 0x02) {
            fail("nvme-read: not an NVMe controller");
        }
        if map_device(DEVICE, 0, DEVICE_AT) < (DOORBELLS + 0x1000) as i64 {
            fail("nvme-read: cannot map the controller's registers");
        }
        let cap = read64(DEVICE_AT + CAP);
        let timeout = ((cap >> 24) & 0xff).max(1) * TICKS_PER_SECOND / 2;
        let stride = 4u64 << ((cap >> 32) & 0xf);
        if (cap & 0xffff) + 1 < ENTRIES as u64 {
            fail("nvme-read: the controller's queues are too small");
        }
        if cap >> 37 & 1 == 0 {
            fail("nvme-read: the controller has no NVM command set");
        }
        if cap >> 48 & 0xf != 0 {
            fail("nvme-read: the controller does not take pages of 4 KiB");
        }
        // Stopped first, then memory for it: the kernel lets go of the pages a driver before
        // this one had only now, when the device can no longer write to them.
        write32(DEVICE_AT + CC, read32(DEVICE_AT + CC) & !1);
        wait_until(timeout, || read32(DEVICE_AT + CSTS) & 1 == 0, "nvme-read: the controller did not stop");
        let mut phys = [0u64; DMA_PAGES];
        if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
            fail("nvme-read: no pages for DMA");
        }
        let mut virt = [0u64; DMA_PAGES];
        for (i, v) in virt.iter_mut().enumerate() {
            *v = DMA_AT + i as u64 * PAGE;
        }
        let size = (ENTRIES - 1) as u32;
        write32(DEVICE_AT + AQA, size << 16 | size);
        write64(DEVICE_AT + ASQ, phys[ADMIN_SQ]);
        write64(DEVICE_AT + ACQ, phys[ADMIN_CQ]);
        // On, with the NVM command set, pages of 4 KiB, commands of 64 bytes (2^6) and
        // completions of 16 (2^4).
        write32(DEVICE_AT + CC, 1 | 6 << 16 | 4 << 20);
        wait_until(timeout, || read32(DEVICE_AT + CSTS) & 3 != 0, "nvme-read: the controller did not start");
        if read32(DEVICE_AT + CSTS) & 2 != 0 {
            fail("nvme-read: the controller failed starting (CSTS.CFS)");
        }
        let mut d = Driver {
            virt,
            phys,
            admin: Queue::new(virt[ADMIN_SQ], virt[ADMIN_CQ], 0, stride),
            io: Queue::new(virt[IO_SQ], virt[IO_CQ], 1, stride),
            timeout,
            namespace: 0,
            blocks: 0,
            block_size: 0,
            most: 0,
        };
        // The controller: its model (bytes 24 to 63), and the most one command moves (MDTS).
        d.identify(1, 0);
        let page = d.page(IDENTIFY_PAGE);
        let model = core::str::from_utf8(&page[24..64]).unwrap_or("?").trim_end();
        let mdts = page[77] as u32;
        say(format_args!(
            "nvme-read: controller {:04x}:{:04x}, {model}",
            u16::from_le_bytes([config[0], config[1]]),
            u16::from_le_bytes([config[2], config[3]])
        ));
        d.most = (DATA_PAGES as u64 * PAGE).min(if mdts == 0 { u64::MAX } else { PAGE << mdts });
        // The first active namespace, and its size and block size (its LBA format).
        d.identify(2, 0);
        d.namespace = u32::from_le_bytes(d.page(IDENTIFY_PAGE)[..4].try_into().unwrap());
        if d.namespace == 0 {
            fail("nvme-read: no active namespace");
        }
        d.identify(0, d.namespace);
        let page = d.page(IDENTIFY_PAGE);
        let blocks = u64::from_le_bytes(page[..8].try_into().unwrap());
        let format = (page[26] & 0xf) as usize;
        let shift = page[128 + 4 * format + 2] as u32;
        if !(9..=12).contains(&shift) {
            fail("nvme-read: a block size this driver does not read");
        }
        d.blocks = blocks;
        d.block_size = 1 << shift;
        say(format_args!(
            "nvme-read: namespace {}, {} blocks of {} bytes ({} MiB)",
            d.namespace,
            d.blocks,
            d.block_size,
            (d.blocks * d.block_size) >> 20
        ));
        // The I/O queue pair, number 1: its completions first, physically contiguous, no
        // interrupts.
        let mut words = [0u32; 16];
        words[0] = command::CREATE_IO_CQ as u32;
        words[6] = d.phys[IO_CQ] as u32;
        words[7] = (d.phys[IO_CQ] >> 32) as u32;
        words[10] = size << 16 | 1;
        words[11] = 1;
        if d.admin.run(words) != 0 {
            fail("nvme-read: the controller refused the I/O completion queue");
        }
        let mut words = [0u32; 16];
        words[0] = command::CREATE_IO_SQ as u32;
        words[6] = d.phys[IO_SQ] as u32;
        words[7] = (d.phys[IO_SQ] >> 32) as u32;
        words[10] = size << 16 | 1;
        words[11] = 1 << 16 | 1;
        if d.admin.run(words) != 0 {
            fail("nvme-read: the controller refused the I/O submission queue");
        }
        d
    }

    fn page(&self, n: usize) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.virt[n] as *const u8, PAGE as usize) }
    }

    /// IDENTIFY: what `cns` names (0 a namespace, 1 the controller, 2 the active namespaces),
    /// into the IDENTIFY page.
    fn identify(&mut self, cns: u32, namespace: u32) {
        let mut words = [0u32; 16];
        words[0] = command::IDENTIFY as u32;
        words[1] = namespace;
        words[6] = self.phys[IDENTIFY_PAGE] as u32;
        words[7] = (self.phys[IDENTIFY_PAGE] >> 32) as u32;
        words[10] = cns;
        if self.admin.run(words) != 0 {
            fail("nvme-read: IDENTIFY failed");
        }
    }

    /// READ: `count` blocks from block `first` into the data pages. The only command on the
    /// I/O queue. Its status (0 is done well).
    fn read(&mut self, first: u64, count: u64) -> u16 {
        let bytes = count * self.block_size;
        if count == 0 || bytes > self.most || first.checked_add(count).is_none_or(|end| end > self.blocks) {
            fail("nvme-read: a read out of range");
        }
        // Where the data goes (NVMe 1.4, 4.3): the first page, then the second or a list of
        // the rest.
        let pages = bytes.div_ceil(PAGE) as usize;
        let second = match pages {
            1 => 0,
            2 => self.phys[DATA + 1],
            _ => {
                for p in 1..pages {
                    write64(self.virt[PRP_LIST] + (p as u64 - 1) * 8, self.phys[DATA + p]);
                }
                self.phys[PRP_LIST]
            }
        };
        let mut words = [0u32; 16];
        words[0] = command::READ as u32;
        words[1] = self.namespace;
        words[6] = self.phys[DATA] as u32;
        words[7] = (self.phys[DATA] >> 32) as u32;
        words[8] = second as u32;
        words[9] = (second >> 32) as u32;
        words[10] = first as u32;
        words[11] = (first >> 32) as u32;
        words[12] = (count - 1) as u32;
        self.io.run(words)
    }

    /// The data pages' first `bytes` bytes.
    fn data(&self, bytes: u64) -> impl Iterator<Item = &[u8]> {
        (0..bytes.div_ceil(PAGE) as usize).map(move |p| {
            let n = (bytes - p as u64 * PAGE).min(PAGE) as usize;
            unsafe { core::slice::from_raw_parts(self.virt[DATA + p] as *const u8, n) }
        })
    }

    /// Reads `bytes` bytes from the start of the disk, hashing them if `sha` is given: the
    /// cycles the reads took.
    fn read_start(&mut self, bytes: u64, mut sha: Option<&mut Sha256>) -> u64 {
        let (mut block, end) = (0, (bytes / self.block_size).min(self.blocks));
        let per_read = self.most / self.block_size;
        let mut spent = 0;
        while block < end {
            let n = (end - block).min(per_read);
            let t0 = cycles();
            if self.read(block, n) != 0 {
                fail("nvme-read: a read failed");
            }
            spent += cycles() - t0;
            if let Some(sha) = sha.as_mut() {
                for part in self.data(n * self.block_size) {
                    sha.update(part);
                }
            }
            block += n;
        }
        spent
    }

    /// Tells the controller the system is going (CC.SHN, normal shutdown), and waits for it to
    /// say it is done (CSTS.SHST).
    fn shut_down(&self) {
        write32(DEVICE_AT + CC, read32(DEVICE_AT + CC) & !(3 << 14) | 1 << 14);
        wait_until(
            self.timeout,
            || read32(DEVICE_AT + CSTS) >> 2 & 3 == 2,
            "nvme-read: the controller did not shut down",
        );
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let mut driver = Driver::start();
    let disk = driver.blocks * driver.block_size;
    // P5: the first MiB, hashed.
    let mut sha = Sha256::new();
    let first = (1u64 << 20).min(disk);
    let first_cycles = driver.read_start(first, Some(&mut sha));
    // P8: so many MiB from the start, timed.
    let timed = ((arg & 0xffff_ffff) << 20).min(disk);
    let timed_cycles = driver.read_start(timed, None);
    let report = Report { sha256: sha.finish(), bytes: timed, cycles: timed_cycles, cycles_8mib: first_cycles };
    send(REPORTS, &block::report(&report));
    driver.shut_down();
    say(format_args!("nvme-read: read {first} bytes hashed and {timed} timed; the controller shut down"));
    exit(0)
}
