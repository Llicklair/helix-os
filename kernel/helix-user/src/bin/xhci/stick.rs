//! The USB stick (mejora 14, docs/nucleo.md): a mass storage device on a root port, by the USB
//! Mass Storage Class Bulk-Only Transport 1.0, that speaks SCSI (SPC-4 and SBC-3), with a GPT
//! (UEFI 2.10, 5.3). Its second partition is the system's disk: the driver serves it to whoever
//! the kernel gives it to (`fs`), as `virtio-blk` serves its disk (block-protocol.rs). The disk
//! is sealed (hito N11), so it is served read only: a WRITE is refused, a FLUSH has nothing to do.
//!
//! Only when the kernel starts the driver with STICK, and only one stick: the first on a root
//! port with an interface of class 8 (mass storage), subclass 6 (SCSI) and protocol 0x50
//! (Bulk-Only). Not here: its other LUNs, and a stick unplugged while it is served.
//!
//! P2: it writes the kernel's log (lent to it read only at LOG_AT, log.rs) into the results
//! file on the third partition, as it grows and once more at the end, and says so to the
//! kernel (LOG_SAVED). kernel/stick.py makes that partition FAT, so that Windows reads the
//! file, and starts the file with a line of its own: "HELIX-RESULTS 1 CAPACITY\n". That line's
//! block and the blocks after it, CAPACITY bytes, are the only ones it ever writes
//! (`write_blocks`); asked to write anywhere else, it says no.

use alloc::format;
use alloc::string::String;

use helix_user::block::{self, LOG_AT, SECTOR, WINDOW_PAGES, WINDOW_SECTORS};
use helix_user::sha256::Sha256;
use helix_user::{cycles, exit, send, share, time, try_receive};

use super::{
    LOG_PAGES, P_BOT, P_INPUT, P_LOG, P_WINDOW, Ring, SET_CONFIGURATION, SHORT_PACKET, SUCCESS, TICKS_PER_MS,
    TRB_CHAIN, TRB_CONFIGURE_ENDPOINT, TRB_IOC, TRB_NORMAL, TRB_SHORT_OK, TRB_TRANSFER, Xhci, fail, read32, read64,
    say, wait_ms, write32, write64,
};

/// Its slots, after the controller's two: requests from the one served, what the driver
/// answers, and its report to the kernel (as `virtio-blk`'s 0, 1 and 3).
const REQUESTS: u64 = 2;
const ANSWERS: u64 = 3;
const REPORTS: u64 = 4;

const BAD_REQUEST: u8 = block::status::BAD_REQUEST;
const READ_ONLY: u8 = block::status::READ_ONLY;
const FAILED: u8 = 1;

/// The results file's first line, as kernel/stick.py writes it, then its capacity in bytes.
const MAGIC: &[u8] = b"HELIX-RESULTS 1 ";
/// How far into the third partition the file is looked for (its FAT is before it).
const LOOK_SECTORS: u64 = 8192;
/// The log is written at most this often while it grows, and at the end.
const SAVE_EVERY_MS: u64 = 500;

/// Bulk-Only's two wrappers (5.1 and 5.2), and where they go on the driver's page for them.
const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;
const CBW_AT: u64 = 0;
const CSW_AT: u64 = 512;

const PAGE: u64 = 4096;

/// What a configuration descriptor says of the stick's interface: its bulk endpoints.
pub struct Interface {
    endpoint_in: u8,
    endpoint_out: u8,
    packet_in: u32,
    packet_out: u32,
    burst_in: u8,
    burst_out: u8,
}

/// The stick, once it is set up: its slot, endpoints and rings, the next tag, its size, and
/// the partition served.
pub struct Stick {
    pub slot: u8,
    dci_in: u8,
    dci_out: u8,
    packet_in: u32,
    ring_in: Ring,
    ring_out: Ring,
    tag: u32,
    blocks: u64,
    block_size: u64,
    /// The second partition's first block and how many: zero until the stick is open.
    first: u64,
    sectors: u64,
    serving: bool,
    fail_after: Option<u64>,
    results: Option<Results>,
}

/// The results file (P2): the block of its first line, how many bytes it holds after that
/// block, how many of the log are on it, when it was last written, and whether the end is.
#[derive(Clone, Copy)]
struct Results {
    first: u64,
    capacity: u64,
    saved: u64,
    when: u64,
    done: bool,
}

/// The first interface of class 8, subclass 6, protocol 0x50 (alternate setting 0) with a
/// bulk IN and a bulk OUT endpoint, and each one's SuperSpeed burst if it says one.
pub fn interface(config: &[u8]) -> Option<Interface> {
    let mut found: Option<Interface> = None;
    let mut inside = false;
    let mut last_in = None;
    let mut at = 0;
    while at + 2 <= config.len() {
        let (n, kind) = (config[at] as usize, config[at + 1]);
        if n < 2 || at + n > config.len() {
            break;
        }
        let d = &config[at..at + n];
        match kind {
            4 if n >= 9 => {
                if found.as_ref().is_some_and(|f| f.endpoint_in != 0 && f.endpoint_out != 0) {
                    break;
                }
                inside = d[3] == 0 && d[5] == 8 && d[6] == 6 && d[7] == 0x50;
                if inside {
                    found = Some(Interface {
                        endpoint_in: 0,
                        endpoint_out: 0,
                        packet_in: 0,
                        packet_out: 0,
                        burst_in: 0,
                        burst_out: 0,
                    });
                }
            }
            5 if n >= 7 && inside && d[3] & 3 == 2 => {
                let f = found.as_mut().unwrap();
                let packet = u16::from_le_bytes([d[4], d[5]]) as u32 & 0x7ff;
                if d[2] & 0x80 != 0 && f.endpoint_in == 0 {
                    (f.endpoint_in, f.packet_in) = (d[2], packet);
                    last_in = Some(true);
                } else if d[2] & 0x80 == 0 && f.endpoint_out == 0 {
                    (f.endpoint_out, f.packet_out) = (d[2], packet);
                    last_in = Some(false);
                }
            }
            // The SuperSpeed endpoint companion: the burst of the endpoint before it.
            0x30 if n >= 6 && inside => {
                let f = found.as_mut().unwrap();
                match last_in.take() {
                    Some(true) => f.burst_in = d[2].min(15),
                    Some(false) => f.burst_out = d[2].min(15),
                    None => {}
                }
            }
            _ => {}
        }
        at += n;
    }
    found.filter(|f| f.endpoint_in != 0 && f.endpoint_out != 0 && f.packet_in > 0 && f.packet_out > 0)
}

impl Xhci {
    /// Device `d` is the stick (its configuration descriptor said `f`): its configuration set
    /// and its two bulk endpoints configured.
    pub fn set_up_stick(
        &mut self,
        d: usize,
        port: u8,
        speed: u8,
        config: &[u8],
        f: Interface,
    ) -> Result<String, String> {
        let slot = self.devices[d].as_ref().unwrap().slot;
        let target = (slot as u32) << 24;
        let (dci_in, dci_out) = ((f.endpoint_in & 0xf) * 2 + 1, (f.endpoint_out & 0xf) * 2);
        let page = super::P_DEVICES + 2 * d;
        let ring_out = Ring::new(self.virt[page + 1] + 1024, self.phys[page + 1] + 1024, super::RING_TRBS);
        let ring_in = Ring::new(self.virt[page + 1] + 2048, self.phys[page + 1] + 2048, super::RING_TRBS);
        let add = 1u32 | 1 << dci_in | 1 << dci_out;
        self.input_context(add);
        write32(self.input_at(0), (speed as u32) << 20 | (dci_in.max(dci_out) as u32) << 27);
        write32(self.input_at(0) + 4, (port as u32) << 16);
        // Bulk OUT is endpoint type 2, bulk IN 6 (xHCI 6.2.3); 3 errors before it stops.
        for (dci, kind, packet, burst, ring) in
            [(dci_out, 2u32, f.packet_out, f.burst_out, &ring_out), (dci_in, 6u32, f.packet_in, f.burst_in, &ring_in)]
        {
            let ctx = self.input_at(dci as u64);
            write32(ctx, 0);
            write32(ctx + 4, 3 << 1 | kind << 3 | (burst as u32) << 8 | packet << 16);
            write64(ctx + 8, ring.phys | 1);
            write32(ctx + 16, 3072);
        }
        let (code, _) = self.command(self.phys[P_INPUT], TRB_CONFIGURE_ENDPOINT << 10 | target);
        if code != SUCCESS {
            return Err(format!("the stick: Configure Endpoint failed (completion code {code})"));
        }
        self.control(d, 0x00, SET_CONFIGURATION, config[5] as u16, 0, 0)
            .map_err(|c| format!("the stick: Set Configuration failed ({c})"))?;
        self.system_stick = Some(Stick {
            slot,
            dci_in,
            dci_out,
            packet_in: f.packet_in,
            ring_in,
            ring_out,
            tag: 1,
            blocks: 0,
            block_size: 0,
            first: 0,
            sectors: 0,
            serving: false,
            fail_after: None,
            results: None,
        });
        Ok(format!(
            "a USB stick, speed {speed}, slot {slot}, bulk IN {:#x} ({} bytes, burst {}) and OUT {:#x} ({} bytes, burst {})",
            f.endpoint_in, f.packet_in, f.burst_in, f.endpoint_out, f.packet_out, f.burst_out
        ))
    }

    /// `bytes` bytes on the stick's bulk IN (`into`) or OUT endpoint, from or into `pages`, one
    /// TRB a page, chained: the bytes that went, if it went well.
    fn stick_bulk(&mut self, into: bool, pages: &[u64], bytes: u64, ms: u64) -> Option<u64> {
        let s = self.system_stick.as_mut()?;
        let (slot, dci, packet) = (s.slot, if into { s.dci_in } else { s.dci_out }, s.packet_in.max(1) as u64);
        let count = bytes.div_ceil(PAGE) as usize;
        // Each TRB's place, to find the one a short packet stopped at.
        let mut trbs = [0u64; WINDOW_PAGES as usize + 1];
        for (p, phys) in pages[..count].iter().enumerate() {
            let n = (bytes - p as u64 * PAGE).min(PAGE);
            let after = bytes - p as u64 * PAGE - n;
            let td_size = after.div_ceil(packet).min(31) as u32;
            let last = p + 1 == count;
            let control =
                TRB_NORMAL << 10 | if into { TRB_SHORT_OK } else { 0 } | if last { TRB_IOC } else { TRB_CHAIN };
            let ring = if into { &mut s.ring_in } else { &mut s.ring_out };
            trbs[p] = ring.push(*phys, n as u32 | td_size << 17, control);
        }
        write32(self.doorbells + slot as u64 * 4, dci as u32);
        let mine = |t: &super::Trb| t.kind() == TRB_TRANSFER && t.slot() == slot && t.endpoint() == dci;
        loop {
            let trb = self.wait_event(ms, mine)?;
            let Some(k) = trbs[..count].iter().position(|&t| t == trb.parameter) else { continue };
            match trb.code() {
                // A short packet ends the transfer there (xHCI 4.10.1.1): the pages before its
                // TRB came whole, its own but what was left.
                SHORT_PACKET => {
                    let left = (trb.status & 0xff_ffff) as u64;
                    return Some(k as u64 * PAGE + (bytes - k as u64 * PAGE).min(PAGE) - left);
                }
                SUCCESS if k + 1 == count => return Some(bytes),
                SUCCESS => continue,
                code => {
                    say(&format!("the stick: endpoint {dci}: completion code {code}"));
                    let d = self.devices.iter().position(|u| u.as_ref().is_some_and(|u| u.slot == slot))?;
                    self.recover_stick(d, into);
                    return None;
                }
            }
        }
    }

    /// The stick's endpoint that stopped on an error goes on from the end of its ring.
    fn recover_stick(&mut self, _d: usize, into: bool) {
        let Some(s) = self.system_stick.as_ref() else { return };
        let (dci, dequeue) = if into { (s.dci_in, s.ring_in.dequeue()) } else { (s.dci_out, s.ring_out.dequeue()) };
        let target = (dci as u32) << 16 | (s.slot as u32) << 24;
        self.command(0, super::TRB_RESET_ENDPOINT << 10 | target);
        self.command(dequeue, super::TRB_SET_DEQUEUE << 10 | target);
    }

    fn bot_page(&self) -> u64 {
        self.virt[P_BOT]
    }

    /// A SCSI command by Bulk-Only (5): its wrapper, its data from or into the window, then
    /// the status wrapper: whether the stick says it went well.
    fn stick_scsi(&mut self, command: &[u8], into: bool, bytes: u64) -> bool {
        let window: [u64; WINDOW_PAGES as usize] = core::array::from_fn(|p| self.phys[P_WINDOW + p]);
        self.scsi_with(command, into, &window, bytes)
    }

    /// A SCSI command that writes, its data from `pages` (the log's, P2).
    fn scsi_out(&mut self, command: &[u8], pages: &[u64], bytes: u64) -> bool {
        self.scsi_with(command, false, pages, bytes)
    }

    fn scsi_with(&mut self, command: &[u8], into: bool, pages: &[u64], bytes: u64) -> bool {
        let Some(tag) = self.system_stick.as_mut().map(|s| {
            s.tag = s.tag.wrapping_add(1);
            s.tag
        }) else {
            return false;
        };
        let cbw = self.bot_page() + CBW_AT;
        unsafe { core::ptr::write_bytes(cbw as *mut u8, 0, 31) };
        write32(cbw, CBW_SIGNATURE);
        write32(cbw + 4, tag);
        write32(cbw + 8, bytes as u32);
        let at = |i: u64, b: u8| unsafe { ((cbw + i) as *mut u8).write_volatile(b) };
        at(12, if into { 0x80 } else { 0 });
        at(14, command.len() as u8);
        for (i, b) in command.iter().enumerate() {
            at(15 + i as u64, *b);
        }
        let cbw_phys = self.phys[P_BOT] + CBW_AT;
        if self.stick_bulk(false, &[cbw_phys], 31, 2000) != Some(31) {
            return false;
        }
        if bytes > 0 {
            // A short or failed data stage is still followed by the status (5.3.3).
            self.stick_bulk(into, pages, bytes, 20_000);
        }
        let csw_phys = self.phys[P_BOT] + CSW_AT;
        if self.stick_bulk(true, &[csw_phys], 13, 2000) != Some(13) {
            return false;
        }
        let csw = self.bot_page() + CSW_AT;
        let status = unsafe { ((csw + 12) as *const u8).read_volatile() };
        read32(csw) == CSW_SIGNATURE && read32(csw + 4) == tag && status == 0
    }

    /// The stick ready: TEST UNIT READY until it is (with REQUEST SENSE after each no, which
    /// clears what it had to say), then READ CAPACITY (10).
    fn open_stick(&mut self) -> bool {
        let mut ready = false;
        for _ in 0..20 {
            if self.stick_scsi(&[0x00, 0, 0, 0, 0, 0], false, 0) {
                ready = true;
                break;
            }
            let _ = self.stick_scsi(&[0x03, 0, 0, 0, 18, 0], true, 18);
            wait_ms(100);
        }
        if !ready || !self.stick_scsi(&[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], true, 8) {
            return false;
        }
        let w = self.virt[P_WINDOW];
        let be = |at: u64| u32::from_be(read32(w + at)) as u64;
        let (blocks, block_size) = (be(0) + 1, be(4));
        say(&format!("the stick: {blocks} blocks of {block_size} bytes ({} MiB)", (blocks * block_size) >> 20));
        let s = self.system_stick.as_mut().unwrap();
        (s.blocks, s.block_size) = (blocks, block_size);
        block_size == SECTOR
    }

    /// READ (10): `count` blocks from block `first` into the window.
    fn read_blocks(&mut self, first: u64, count: u64) -> bool {
        let Some(blocks) = self.system_stick.as_ref().map(|s| s.blocks) else { return false };
        if count == 0 || count > WINDOW_SECTORS || first.checked_add(count).is_none_or(|e| e > blocks) {
            return false;
        }
        let f = (first as u32).to_be_bytes();
        let n = (count as u16).to_be_bytes();
        self.stick_scsi(&[0x28, 0, f[0], f[1], f[2], f[3], 0, n[0], n[1], 0], true, count * SECTOR)
    }

    /// The GPT's first four partitions: each one's first and last block.
    fn partitions(&mut self) -> Option<[(u64, u64); 4]> {
        let w = self.virt[P_WINDOW];
        let u64_at = |at: u64| read32(at) as u64 | (read32(at + 4) as u64) << 32;
        if !self.read_blocks(1, 1) || u64_at(w) != u64::from_le_bytes(*b"EFI PART") {
            say("the stick has no GPT");
            return None;
        }
        let (entries, size) = (u64_at(w + 72), read32(w + 84));
        if size != 128 || !self.read_blocks(entries, 1) {
            return None;
        }
        Some(core::array::from_fn(|i| (u64_at(w + i as u64 * 128 + 32), u64_at(w + i as u64 * 128 + 40))))
    }

    /// Reads `count` sectors of the partition from `at` on, a window at a time, each window
    /// given to `each`: the cycles the reads took.
    fn read_partition(&mut self, at: u64, count: u64, mut each: impl FnMut(&[u8])) -> u64 {
        let first = self.system_stick.as_ref().map_or(0, |s| s.first);
        let (mut done, mut spent) = (0, 0);
        while done < count {
            let n = (count - done).min(WINDOW_SECTORS);
            let t0 = cycles();
            if !self.read_blocks(first + at + done, n) {
                fail("the stick: a read failed");
            }
            spent += cycles() - t0;
            let bytes = (n * SECTOR) as usize;
            for p in 0..bytes.div_ceil(PAGE as usize) {
                let len = (bytes - p * PAGE as usize).min(PAGE as usize);
                each(unsafe { core::slice::from_raw_parts(self.virt[P_WINDOW + p] as *const u8, len) });
            }
            done += n;
        }
        spent
    }

    /// Once the stick is set up: opened, its second partition found, the self-test if the
    /// kernel asked for it (as `virtio-blk`'s, N5.1 and N5.6: the whole disk read and hashed,
    /// then its first 8 MiB read alone), and the partition served from then on.
    pub fn open_and_serve(&mut self, arg: u64) {
        if self.system_stick.as_ref().is_none_or(|s| s.serving) {
            return;
        }
        if !self.open_stick() {
            fail("the stick did not answer");
        }
        let Some(parts) = self.partitions() else { fail("no partitions on the stick") };
        say(&format!(
            "the stick's partitions: blocks {}-{}, {}-{}, {}-{}",
            parts[0].0, parts[0].1, parts[1].0, parts[1].1, parts[2].0, parts[2].1
        ));
        let (first, last) = parts[1];
        if first == 0 || last < first {
            fail("the stick has no second partition");
        }
        let sectors = last - first + 1;
        {
            let s = self.system_stick.as_mut().unwrap();
            (s.first, s.sectors) = (first, sectors);
        }
        if arg & block::start::SELF_TEST != 0 {
            let mut sha = Sha256::new();
            let whole = self.read_partition(0, sectors, |b| sha.update(b));
            let eight = self.read_partition(0, ((8 << 20) / SECTOR).min(sectors), |_| {});
            let report =
                block::Report { sha256: sha.finish(), bytes: sectors * SECTOR, cycles: whole, cycles_8mib: eight };
            send(REPORTS, &block::report(&report));
        }
        // P2: the results file, on the third partition.
        let results = self.find_results(parts[2]);
        match results {
            Some(r) => say(&format!("the results file: at block {}, {} bytes", r.first, r.capacity)),
            None => say("no results file on the third partition: the log is not saved"),
        }
        let ready = block::ready(sectors, arg & block::start::NUMBER, block::ready::READ_ONLY);
        if share(ANSWERS, &ready, self.virt[P_WINDOW], WINDOW_PAGES, true) != 0 {
            fail("cannot share its window");
        }
        let s = self.system_stick.as_mut().unwrap();
        (s.serving, s.results) = (true, results);
        say(&format!("the stick's second partition served: {sectors} sectors, read only"));
    }

    /// The results file: the first block of the partition (`first`, `last`), in its first
    /// LOOK_SECTORS, that starts with MAGIC, and the capacity it says, if the file fits.
    fn find_results(&mut self, (first, last): (u64, u64)) -> Option<Results> {
        if first == 0 || last < first {
            return None;
        }
        let end = (last + 1).min(first + LOOK_SECTORS);
        let mut at = first;
        while at < end {
            let n = (end - at).min(WINDOW_SECTORS);
            if !self.read_blocks(at, n) {
                return None;
            }
            for k in 0..n {
                let sector = self.virt[P_WINDOW + (k / 8) as usize] + (k % 8) * SECTOR;
                let bytes = unsafe { core::slice::from_raw_parts(sector as *const u8, 64) };
                let Some(rest) = bytes.strip_prefix(MAGIC) else { continue };
                let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                let capacity = core::str::from_utf8(&rest[..digits]).ok()?.parse::<u64>().ok()?;
                let block = at + k;
                // The file's line, then its capacity: all of it inside the partition.
                if block + 1 + capacity.div_ceil(SECTOR) > last + 1 {
                    say("the results file does not fit in its partition");
                    return None;
                }
                return Some(Results { first: block, capacity, saved: 0, when: 0, done: false });
            }
            at += n;
        }
        None
    }

    /// WRITE (10): `count` blocks at block `first` from the log's DMA pages, only if all of
    /// them are the results file's (its line's block and the CAPACITY bytes after it). Done,
    /// or why not: READ_ONLY anywhere else.
    fn write_blocks(&mut self, first: u64, count: u64) -> Result<(), u8> {
        let Some(r) = self.system_stick.as_ref().and_then(|s| s.results) else { return Err(READ_ONLY) };
        let allowed = r.first..r.first + 1 + r.capacity.div_ceil(SECTOR);
        if count == 0
            || count > LOG_PAGES as u64 * PAGE / SECTOR
            || first < allowed.start
            || first.checked_add(count).is_none_or(|e| e > allowed.end)
        {
            return Err(READ_ONLY);
        }
        let f = (first as u32).to_be_bytes();
        let n = (count as u16).to_be_bytes();
        let pages: [u64; LOG_PAGES] = core::array::from_fn(|p| self.phys[P_LOG + p]);
        if self.scsi_out(&[0x2a, 0, f[0], f[1], f[2], f[3], 0, n[0], n[1], 0], &pages, count * SECTOR) {
            Ok(())
        } else {
            Err(FAILED)
        }
    }

    /// The log's bytes from `at`, `bytes` of them, into the log's DMA pages, the rest of the
    /// last sector zero.
    fn copy_log(&self, at: u64, bytes: u64) {
        let padded = bytes.div_ceil(SECTOR) * SECTOR;
        for i in 0..padded {
            let b = if i < bytes { unsafe { ((LOG_AT + PAGE + at + i) as *const u8).read_volatile() } } else { 0 };
            unsafe { ((self.virt[P_LOG + (i / PAGE) as usize] + i % PAGE) as *mut u8).write_volatile(b) };
        }
    }

    /// P2: what the kernel has said since the last time, onto the results file (each time
    /// from the sector the last one ended in), then the file's first line with how much is
    /// on it. At most every SAVE_EVERY_MS while it grows; at the end (log.rs), all of it, and
    /// the kernel is told. Whether it wrote.
    pub fn save_log(&mut self) -> bool {
        let Some(mut r) = self.system_stick.as_ref().filter(|s| s.serving).and_then(|s| s.results) else {
            return false;
        };
        if r.done {
            return false;
        }
        let (kept, end) = (read64(LOG_AT), read64(LOG_AT + 8) != 0);
        let now = time();
        if !end && (kept == r.saved || now < r.when + SAVE_EVERY_MS * TICKS_PER_MS) {
            return false;
        }
        let upto = kept.min(r.capacity);
        let per_write = LOG_PAGES as u64 * PAGE;
        let mut at = r.saved / SECTOR * SECTOR;
        while at < upto {
            let n = (upto - at).min(per_write);
            self.copy_log(at, n);
            if let Err(why) = self.write_blocks(r.first + 1 + at / SECTOR, n.div_ceil(SECTOR)) {
                say(&format!("the results file: a write failed ({why:#x})"));
                return false;
            }
            at += n;
        }
        // Its first line: the capacity, then how many bytes of the log are on it.
        let line = format!("HELIX-RESULTS 1 {} {upto}\n", r.capacity);
        let page = self.virt[P_LOG];
        unsafe { core::ptr::write_bytes(page as *mut u8, 0, SECTOR as usize) };
        for (i, b) in line.bytes().enumerate() {
            unsafe { ((page + i as u64) as *mut u8).write_volatile(b) };
        }
        if let Err(why) = self.write_blocks(r.first, 1) {
            say(&format!("the results file: its first line not written ({why:#x})"));
            return false;
        }
        (r.saved, r.when) = (upto, now);
        if end {
            r.done = true;
            send(REPORTS, &block::log_saved(upto));
        }
        self.system_stick.as_mut().unwrap().results = Some(r);
        true
    }

    /// P2's test: the kernel asks for block `at` of the stick to be written (with the log's
    /// bytes that go there, if it is the results file's): done, or why not.
    fn write_for_kernel(&mut self, at: u64) -> u8 {
        let Some(r) = self.system_stick.as_ref().and_then(|s| s.results) else { return READ_ONLY };
        if at > r.first && at <= r.first + r.capacity.div_ceil(SECTOR) {
            self.copy_log((at - r.first - 1) * SECTOR, SECTOR);
        } else {
            // Its first line, or anywhere else: write_blocks says whether it may.
            unsafe { core::ptr::write_bytes(self.virt[P_LOG] as *mut u8, 0, SECTOR as usize) };
        }
        match self.write_blocks(at, 1) {
            Ok(()) => 0,
            Err(why) => why,
        }
    }

    /// Every request waiting, answered: whether there was one.
    pub fn serve(&mut self) -> bool {
        if !self.system_stick.as_ref().is_some_and(|s| s.serving) {
            return false;
        }
        let mut any = false;
        let mut message = [0u8; 64];
        loop {
            let got = try_receive(REQUESTS, &mut message);
            if got.len <= 0 {
                return any;
            }
            any = true;
            let m = &message[..got.len as usize];
            if let Some(count) = block::read_fail_after(m) {
                self.system_stick.as_mut().unwrap().fail_after = (count > 0).then_some(count);
                continue;
            }
            let Some((kind, tag, sector, count)) = block::read_io(m) else { continue };
            if kind == block::kind::WRITE && tag & block::KERNEL_TAG != 0 {
                // P2's test, from the kernel: answered to it.
                let status = self.write_for_kernel(sector);
                say(&format!("the kernel asked to write block {sector}: {status:#x}"));
                send(REPORTS, &block::done(tag, status));
                continue;
            }
            let sectors = self.system_stick.as_ref().unwrap().sectors;
            if let Some(left) = self.system_stick.as_mut().unwrap().fail_after.as_mut() {
                *left -= 1;
                if *left == 0 {
                    // Stopped in the middle of a request (N5.5): the stick told to read first.
                    if kind == block::kind::READ && count > 0 && count <= WINDOW_SECTORS {
                        self.start_read(sector, count);
                    }
                    let byte = unsafe { (self.beyond as *const u8).read_volatile() };
                    exit(byte as u64);
                }
            }
            let status = match kind {
                block::kind::READ
                    if count > 0
                        && count <= WINDOW_SECTORS
                        && sector.checked_add(count).is_some_and(|e| e <= sectors) =>
                {
                    let first = self.system_stick.as_ref().unwrap().first;
                    if self.read_blocks(first + sector, count) { 0 } else { FAILED }
                }
                block::kind::READ => BAD_REQUEST,
                block::kind::FLUSH => 0,
                _ => READ_ONLY,
            };
            send(ANSWERS, &block::done(tag, status));
        }
    }

    /// A READ (10)'s wrapper sent and its data asked for, without waiting for them (N5.5).
    fn start_read(&mut self, sector: u64, count: u64) {
        let Some(s) = self.system_stick.as_mut() else { return };
        s.tag = s.tag.wrapping_add(1);
        let (tag, slot, dci_out, dci_in) = (s.tag, s.slot, s.dci_out, s.dci_in);
        let f = ((s.first + sector) as u32).to_be_bytes();
        let n = (count as u16).to_be_bytes();
        let command = [0x28, 0, f[0], f[1], f[2], f[3], 0, n[0], n[1], 0];
        let cbw = self.bot_page() + CBW_AT;
        unsafe { core::ptr::write_bytes(cbw as *mut u8, 0, 31) };
        write32(cbw, CBW_SIGNATURE);
        write32(cbw + 4, tag);
        write32(cbw + 8, (count * SECTOR) as u32);
        let at = |i: u64, b: u8| unsafe { ((cbw + i) as *mut u8).write_volatile(b) };
        at(12, 0x80);
        at(14, command.len() as u8);
        for (i, b) in command.iter().enumerate() {
            at(15 + i as u64, *b);
        }
        let cbw_phys = self.phys[P_BOT] + CBW_AT;
        let s = self.system_stick.as_mut().unwrap();
        s.ring_out.push(cbw_phys, 31, TRB_NORMAL << 10 | TRB_IOC);
        write32(self.doorbells + slot as u64 * 4, dci_out as u32);
        let bytes = count * SECTOR;
        let pages = bytes.div_ceil(PAGE) as usize;
        let s = self.system_stick.as_mut().unwrap();
        for p in 0..pages {
            let n = (bytes - p as u64 * PAGE).min(PAGE) as u32;
            let control = TRB_NORMAL << 10 | if p + 1 == pages { TRB_IOC } else { TRB_CHAIN };
            s.ring_in.push(self.phys[P_WINDOW + p], n, control);
        }
        write32(self.doorbells + slot as u64 * 4, dci_in as u32);
    }
}
