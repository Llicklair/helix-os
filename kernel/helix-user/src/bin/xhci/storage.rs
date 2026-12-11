//! USB mass storage in the xHCI driver (docs/ampliacion.md, D8): class 08, subclass 06 (SCSI
//! transparent), protocol 50 (Bulk-Only Transport 1.0), LUN 0. Each command is its CBW on the bulk
//! OUT endpoint, its data on one of the two, and its CSW on the bulk IN one, one stage after the
//! other. The commands are SPC-4's and SBC-3's: INQUIRY, TEST UNIT READY, REQUEST SENSE, READ
//! CAPACITY (10) and (16), MODE SENSE (6), READ and WRITE (10) and (16), SYNCHRONIZE CACHE (10) and
//! START STOP UNIT. A stalled endpoint is reset on both sides (Reset Endpoint, Set TR Dequeue,
//! CLEAR_FEATURE(HALT)); a CSW that is not one, or that says phase error, gets BOT's reset
//! recovery (5.3.4), and the command is tried once more.
//!
//! The stick is served to its file server with the block protocol (block-protocol.rs): READY with
//! a window of 32 pages for DMA, READ, WRITE and FLUSH in 512-byte sectors, at most 120 KiB a
//! command (Linux's usb-storage max_sectors, 240). The kernel hears of it on the notices channel
//! (media-protocol.rs): ATTACHED, DETACHED, EJECTED. One stick at a time.

use alloc::format;
use alloc::vec::Vec;

use helix_user::block::{self, WINDOW_PAGES};
use helix_user::media::{self, Attached};
use helix_user::{dma, send, share, time, try_receive};

use crate::{
    DEVICE, P_DEVICES, PORT_CONNECTED, Ring, SHORT_PACKET, SUCCESS, TICKS_PER_MS, TIMED_OUT, TRB_CONFIGURE_ENDPOINT,
    TRB_IOC, TRB_NORMAL, TRB_RESET_ENDPOINT, TRB_SET_DEQUEUE, TRB_SHORT_OK, TRB_TRANSFER, Xhci, read32, say, write32,
    write64,
};

/// The block requests from the stick's file server (and the kernel's EJECT), the answers to the
/// server, and the notices to the kernel.
pub const REQUESTS: u64 = 2;
pub const ANSWERS: u64 = 3;
pub const NOTICES: u64 = 4;

/// The window, for DMA, shared with the file server.
const WINDOW_AT: u64 = 0x62_0000_0000;
/// The most blocks of 512 bytes in one SCSI command (Linux's usb-storage).
const MOST_SECTORS: u64 = 240;
/// Where the CBW, the CSW and small replies go in the device's first page (after its output
/// context, which takes 2 KiB at most).
const CBW_AT: u64 = 2048;
const CSW_AT: u64 = 2112;
const SMALL_AT: u64 = 2176;
const SMALL: usize = 512;

const TRB_CHAIN: u32 = 1 << 4;
const TRB_STOP_ENDPOINT: u32 = 15;
const STALL: u8 = 6;
const CLASS_STORAGE: u8 = 8;
const SUBCLASS_SCSI: u8 = 6;
const PROTOCOL_BOT: u8 = 0x50;

/// A bulk endpoint: its DCI, its ring, its packets and its address (for CLEAR_FEATURE).
pub struct Pipe {
    dci: u8,
    ring: Ring,
    max_packet: u32,
    address: u8,
}

pub struct Stick {
    /// Its place among the controller's devices.
    pub place: usize,
    pub number: u32,
    interface: u8,
    input: Pipe,
    output: Pipe,
    block: u32,
    blocks: u64,
    read_only: bool,
    tag: u32,
    ejected: bool,
}

/// What a configuration says of a Bulk-Only interface: its number and its two endpoints
/// (address, max packet, max burst).
pub struct Found {
    interface: u8,
    input: (u8, u32, u8),
    output: (u8, u32, u8),
}

/// The Bulk-Only SCSI interface of a configuration descriptor, if it has one (alternate 0).
pub fn interface(config: &[u8]) -> Option<Found> {
    let mut inside: Option<u8> = None;
    let mut input = None;
    let mut output = None;
    let mut last: Option<bool> = None;
    let mut at = 0;
    while at + 2 <= config.len() {
        let (n, kind) = (config[at] as usize, config[at + 1]);
        if n < 2 || at + n > config.len() {
            break;
        }
        let d = &config[at..at + n];
        match kind {
            4 if n >= 9 => {
                if inside.is_some() && input.is_some() && output.is_some() {
                    break;
                }
                inside = (d[3] == 0 && d[5] == CLASS_STORAGE && d[6] == SUBCLASS_SCSI && d[7] == PROTOCOL_BOT)
                    .then_some(d[2]);
                input = None;
                output = None;
                last = None;
            }
            5 if n >= 7 && inside.is_some() && d[3] & 3 == 2 => {
                let e = (d[2], u16::from_le_bytes([d[4], d[5]]) as u32 & 0x7ff, 0u8);
                if d[2] & 0x80 != 0 {
                    input = input.or(Some(e));
                    last = Some(true);
                } else {
                    output = output.or(Some(e));
                    last = Some(false);
                }
            }
            // SuperSpeed Endpoint Companion: the max burst of the endpoint before it.
            0x30 if n >= 6 && inside.is_some() => match last {
                Some(true) => {
                    if let Some(e) = input.as_mut() {
                        e.2 = d[2];
                    }
                }
                Some(false) => {
                    if let Some(e) = output.as_mut() {
                        e.2 = d[2];
                    }
                }
                None => {}
            },
            _ => {}
        }
        at += n;
    }
    Some(Found { interface: inside?, input: input?, output: output? })
}

/// Why a command did not work.
#[derive(Debug, Clone, Copy)]
enum Fail {
    /// The stick is not on its port any more.
    Gone,
    /// CHECK CONDITION: sense key, ASC, ASCQ.
    Check(u8, u8, u8),
    /// The transport did not work (a CSW that is not one, a timeout, a code).
    Transport(u8),
}

impl Fail {
    fn said(&self) -> alloc::string::String {
        match *self {
            Fail::Gone => alloc::string::String::from("the stick is not there"),
            Fail::Check(key, asc, ascq) => format!("sense key {key:#x}, ASC {asc:#04x}, ASCQ {ascq:#04x}"),
            Fail::Transport(code) => format!("transport, code {code}"),
        }
    }
}

/// Where a command's data goes.
enum Data {
    None,
    /// `n` bytes in, to the small buffer.
    InSmall(usize),
    /// In (true) or out, these pages of the window: (physical address, bytes) each.
    Pages(bool, Vec<(u64, u32)>),
}

const fn be32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

impl Xhci {
    fn device_page(&self, place: usize) -> (u64, u64) {
        (self.virt[P_DEVICES + 2 * place], self.phys[P_DEVICES + 2 * place])
    }

    /// Sets up a Bulk-Only stick on device `d` (addressed, its configuration read): its two
    /// endpoints, then SCSI, and the kernel is told. What it says, or why not.
    pub(crate) fn stick_set_up(
        &mut self,
        d: usize,
        port: u8,
        speed: u8,
        vendor: u16,
        product: u16,
        config: &[u8],
        f: Found,
    ) -> Result<alloc::string::String, alloc::string::String> {
        if !self.storage_lane {
            return Err(format!("{vendor:04x}:{product:04x} is a USB stick, and this controller serves none"));
        }
        if self.stick.is_some() {
            return Err(format!("{vendor:04x}:{product:04x} is a USB stick, and one is served already"));
        }
        if self.window.is_none() {
            let mut phys = [0u64; WINDOW_PAGES as usize];
            if dma(DEVICE, WINDOW_AT, &mut phys) != WINDOW_PAGES as i64 {
                return Err(alloc::string::String::from("no pages for the stick's window"));
            }
            self.window = Some(phys);
        }
        let slot = self.devices[d].as_ref().unwrap().slot;
        self.control(d, 0x00, crate::SET_CONFIGURATION, config[5] as u16, 0, 0)
            .map_err(|c| format!("Set Configuration failed ({c})"))?;
        let (rings, rings_phys) = (self.virt[P_DEVICES + 2 * d + 1], self.phys[P_DEVICES + 2 * d + 1]);
        let pipe = |(address, max_packet, _): (u8, u32, u8), k: u64| Pipe {
            dci: (address & 0xf) * 2 + (address >> 7),
            ring: Ring::new(rings + k * 1024, rings_phys + k * 1024, crate::RING_TRBS),
            max_packet,
            address,
        };
        let input = pipe(f.input, 1);
        let output = pipe(f.output, 2);
        // Configure Endpoint: bulk IN (type 6) and bulk OUT (type 2).
        let add = 1u32 | 1 << input.dci | 1 << output.dci;
        let last = input.dci.max(output.dci);
        self.input_context(add);
        write32(self.input_at(0), (speed as u32) << 20 | (last as u32) << 27);
        write32(self.input_at(0) + 4, (port as u32) << 16);
        for (p, kind, burst) in [(&input, 6u32, f.input.2), (&output, 2u32, f.output.2)] {
            let ctx = self.input_at(p.dci as u64);
            write32(ctx, 0);
            write32(ctx + 4, 3 << 1 | kind << 3 | (burst as u32) << 8 | p.max_packet << 16);
            write64(ctx + 8, p.ring.phys | 1);
            write32(ctx + 16, 3072);
        }
        let (code, _) = self.command(self.phys[crate::P_INPUT], TRB_CONFIGURE_ENDPOINT << 10 | (slot as u32) << 24);
        if code != SUCCESS {
            return Err(format!("Configure Endpoint failed (completion code {code})"));
        }
        // Get Max LUN (a STALL is LUN 0); only LUN 0 is served.
        let _ = self.control(d, 0xa1, 0xfe, 0, f.interface as u16, 1);
        let number = self.next_stick;
        self.next_stick += 1;
        self.stick = Some(Stick {
            place: d,
            number,
            interface: f.interface,
            input,
            output,
            block: 512,
            blocks: 0,
            read_only: false,
            tag: 1,
            ejected: false,
        });
        match self.scsi_start() {
            Ok((said, removable, inquiry)) => {
                let s = self.stick.as_ref().unwrap();
                let a = Attached {
                    number,
                    sectors: s.blocks * s.block as u64 / 512,
                    block: s.block,
                    read_only: s.read_only,
                    removable,
                    vendor,
                    product,
                    inquiry,
                };
                send(NOTICES, &media::attached(&a));
                Ok(format!(
                    "a USB stick ({vendor:04x}:{product:04x}), speed {speed}, slot {slot}, as stick {number}: {said}"
                ))
            }
            Err(why) => {
                self.stick = None;
                Err(format!("a USB stick ({vendor:04x}:{product:04x}) that does not answer: {why:?}"))
            }
        }
    }

    /// `n` bytes of the small buffer from `from`.
    fn small(&self, n: usize, from: usize) -> Vec<u8> {
        let place = self.stick.as_ref().map_or(0, |s| s.place);
        let (page, _) = self.device_page(place);
        (0..n).map(|i| unsafe { ((page + SMALL_AT + (from + i) as u64) as *const u8).read_volatile() }).collect()
    }

    /// INQUIRY, TEST UNIT READY until it is ready, READ CAPACITY and MODE SENSE: (what it is,
    /// whether its medium is removable, INQUIRY's vendor and product).
    fn scsi_start(&mut self) -> Result<(alloc::string::String, bool, [u8; 24]), Fail> {
        self.scsi(&[0x12, 0, 0, 0, 36, 0], Data::InSmall(36))?;
        let inquiry = self.small(36, 0);
        let removable = inquiry[1] & 0x80 != 0;
        let text = |b: &[u8]| -> alloc::string::String {
            b.iter()
                .map(|&c| if (32..127).contains(&c) { c as char } else { ' ' })
                .collect::<alloc::string::String>()
                .trim()
                .into()
        };
        let (maker, model) = (text(&inquiry[8..16]), text(&inquiry[16..32]));
        let mut ready = false;
        for _ in 0..20 {
            match self.scsi(&[0, 0, 0, 0, 0, 0], Data::None) {
                Ok(_) => {
                    ready = true;
                    break;
                }
                Err(Fail::Gone) => return Err(Fail::Gone),
                Err(_) => crate::wait_ms(100),
            }
        }
        if !ready {
            return Err(Fail::Check(2, 4, 0));
        }
        let mut cdb = [0u8; 10];
        cdb[0] = 0x25;
        self.scsi(&cdb, Data::InSmall(8))?;
        let cap = self.small(8, 0);
        let (mut last, mut block) = (
            u32::from_be_bytes(cap[0..4].try_into().unwrap()) as u64,
            u32::from_be_bytes(cap[4..8].try_into().unwrap()),
        );
        if last == 0xffff_ffff {
            let mut cdb = [0u8; 16];
            cdb[0] = 0x9e;
            cdb[1] = 0x10;
            cdb[10..14].copy_from_slice(&be32(32));
            self.scsi(&cdb, Data::InSmall(32))?;
            let cap = self.small(32, 0);
            last = u64::from_be_bytes(cap[0..8].try_into().unwrap());
            block = u32::from_be_bytes(cap[8..12].try_into().unwrap());
        }
        if !matches!(block, 512 | 1024 | 2048 | 4096) {
            return Err(Fail::Check(5, 0, 0));
        }
        // MODE SENSE (6), all pages, its header only: bit 7 of byte 2 is write protect.
        let read_only = match self.scsi(&[0x1a, 0, 0x3f, 0, 4, 0], Data::InSmall(4)) {
            Ok(_) => self.small(4, 0)[2] & 0x80 != 0,
            Err(Fail::Gone) => return Err(Fail::Gone),
            Err(_) => false,
        };
        let s = self.stick.as_mut().unwrap();
        s.blocks = last + 1;
        s.block = block;
        s.read_only = read_only;
        let id: [u8; 24] = inquiry[8..32].try_into().unwrap();
        let mib = ((last + 1) * block as u64) >> 20;
        Ok((
            format!(
                "{maker} {model}, {} blocks of {block} bytes ({mib} MiB){}{}",
                last + 1,
                if read_only { ", write-protected" } else { "" },
                if removable { ", removable" } else { "" }
            ),
            removable,
            id,
        ))
    }

    /// Whether the stick is still on its port.
    fn stick_there(&self) -> bool {
        let Some(s) = self.stick.as_ref() else { return false };
        let Some(usb) = self.devices[s.place].as_ref() else { return false };
        read32(self.portsc(usb.port)) & PORT_CONNECTED != 0
    }

    /// One transfer on a bulk pipe (`input`: the IN one): its pieces (physical address, bytes),
    /// chained. The bytes it moved, or why not.
    fn bulk(&mut self, input: bool, pieces: &[(u64, u32)], ms: u64) -> Result<u32, Fail> {
        let s = self.stick.as_mut().ok_or(Fail::Gone)?;
        let slot = self.devices[s.place].as_ref().ok_or(Fail::Gone)?.slot;
        let pipe = if input { &mut s.input } else { &mut s.output };
        let total: u32 = pieces.iter().map(|p| p.1).sum();
        let mut trbs = Vec::with_capacity(pieces.len());
        let mut left = total;
        for (i, &(at, n)) in pieces.iter().enumerate() {
            left -= n;
            let last = i + 1 == pieces.len();
            let td_size = (left.div_ceil(pipe.max_packet.max(1))).min(31);
            let control =
                TRB_NORMAL << 10 | if last { TRB_IOC } else { TRB_CHAIN } | if input { TRB_SHORT_OK } else { 0 };
            trbs.push(pipe.ring.push(at, n | td_size << 17, control));
        }
        let dci = pipe.dci;
        write32(self.doorbells + slot as u64 * 4, dci as u32);
        let end = time() + ms * TICKS_PER_MS;
        loop {
            while let Some(t) = self.next_event() {
                if t.kind() == TRB_TRANSFER && t.slot() == slot && t.endpoint() == dci && trbs.contains(&t.parameter) {
                    let k = trbs.iter().position(|&a| a == t.parameter).unwrap();
                    let before: u32 = pieces[..k].iter().map(|p| p.1).sum();
                    let moved = before + pieces[k].1.saturating_sub(t.status & 0xff_ffff);
                    return match t.code() {
                        SUCCESS | SHORT_PACKET => Ok(moved),
                        code => {
                            self.reset_pipe(input, code == STALL);
                            Err(Fail::Transport(code))
                        }
                    };
                }
                self.other(t);
            }
            if !self.stick_there() {
                return Err(Fail::Gone);
            }
            if time() > end {
                self.stop_pipe(input);
                return Err(Fail::Transport(TIMED_OUT));
            }
            // D3: the controller's next event, a tick at most (as before without interrupts).
            self.wait_a_little();
        }
    }

    /// The pipe goes on from the end of its ring: Reset Endpoint (after an error) and Set TR
    /// Dequeue; and with a STALL, the stick's own endpoint too (CLEAR_FEATURE(ENDPOINT_HALT)).
    fn reset_pipe(&mut self, input: bool, stalled: bool) {
        let Some(s) = self.stick.as_ref() else { return };
        let Some(slot) = self.devices[s.place].as_ref().map(|u| u.slot) else { return };
        let pipe = if input { &s.input } else { &s.output };
        let (dci, dequeue, address, place) = (pipe.dci, pipe.ring.dequeue(), pipe.address, s.place);
        let target = (dci as u32) << 16 | (slot as u32) << 24;
        self.command(0, TRB_RESET_ENDPOINT << 10 | target);
        self.command(dequeue, TRB_SET_DEQUEUE << 10 | target);
        if stalled {
            let _ = self.control(place, 0x02, 1, 0, address as u16, 0);
        }
    }

    /// A transfer that never ended: the endpoint stops, and goes on from the end of its ring.
    fn stop_pipe(&mut self, input: bool) {
        let Some(s) = self.stick.as_ref() else { return };
        let Some(slot) = self.devices[s.place].as_ref().map(|u| u.slot) else { return };
        let pipe = if input { &s.input } else { &s.output };
        let (dci, dequeue) = (pipe.dci, pipe.ring.dequeue());
        let target = (dci as u32) << 16 | (slot as u32) << 24;
        self.command(0, TRB_STOP_ENDPOINT << 10 | target);
        self.command(dequeue, TRB_SET_DEQUEUE << 10 | target);
    }

    /// BOT's reset recovery: Bulk-Only Mass Storage Reset, and CLEAR_FEATURE(HALT) on both
    /// endpoints, with the controller's side of each reset too.
    fn recover_bot(&mut self) {
        let Some(s) = self.stick.as_ref() else { return };
        let (place, interface) = (s.place, s.interface);
        let _ = self.control(place, 0x21, 0xff, 0, interface as u16, 0);
        self.reset_pipe(true, true);
        self.reset_pipe(false, true);
    }

    /// The window's pages for `n` bytes from byte `from` (a multiple of 4096): (physical
    /// address, bytes) each.
    fn window_pieces(&self, from: usize, n: usize) -> Vec<(u64, u32)> {
        let phys = self.window.unwrap_or([0; WINDOW_PAGES as usize]);
        let mut out = Vec::new();
        let mut done = 0;
        let mut page = from / 4096;
        while done < n && page < phys.len() {
            let k = (n - done).min(4096);
            out.push((phys[page], k as u32));
            done += k;
            page += 1;
        }
        out
    }

    /// A SCSI command, its CBW, data and CSW: the bytes its data stage moved, or why not. A CSW
    /// that says it failed is asked about (REQUEST SENSE); a transport that broke, recovered and
    /// tried once more.
    fn scsi(&mut self, cdb: &[u8], data: Data) -> Result<u32, Fail> {
        match self.scsi_once(cdb, &data) {
            Err(Fail::Transport(code)) => {
                say(&format!("stick: command {:#04x}: transport failed (code {code}); reset recovery", cdb[0]));
                self.recover_bot();
                self.scsi_once(cdb, &data)
            }
            other => other,
        }
    }

    fn scsi_once(&mut self, cdb: &[u8], data: &Data) -> Result<u32, Fail> {
        let s = self.stick.as_mut().ok_or(Fail::Gone)?;
        let tag = s.tag;
        s.tag = s.tag.wrapping_add(1);
        let place = s.place;
        let (page, page_phys) = self.device_page(place);
        let (length, input) = match data {
            Data::None => (0, false),
            Data::InSmall(n) => (*n, true),
            Data::Pages(i, p) => (p.iter().map(|x| x.1 as usize).sum(), *i),
        };
        let mut cbw = [0u8; 31];
        cbw[0..4].copy_from_slice(b"USBC");
        cbw[4..8].copy_from_slice(&tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(length as u32).to_le_bytes());
        cbw[12] = if input { 0x80 } else { 0 };
        cbw[14] = cdb.len() as u8;
        cbw[15..15 + cdb.len()].copy_from_slice(cdb);
        for (i, b) in cbw.iter().enumerate() {
            unsafe { ((page + CBW_AT + i as u64) as *mut u8).write_volatile(*b) };
        }
        self.bulk(false, &[(page_phys + CBW_AT, 31)], 2000)?;
        let mut moved = 0;
        if length > 0 {
            let pieces = match data {
                Data::InSmall(n) => alloc::vec![(page_phys + SMALL_AT, (*n).min(SMALL) as u32)],
                Data::Pages(_, p) => p.clone(),
                Data::None => Vec::new(),
            };
            match self.bulk(input, &pieces, 10_000) {
                Ok(n) => moved = n,
                Err(Fail::Transport(STALL)) => {} // its endpoint is cleared: the CSW says why
                Err(e) => return Err(e),
            }
        }
        // The CSW; a STALL on it, once more after clearing.
        let csw = match self.bulk(true, &[(page_phys + CSW_AT, 13)], 5000) {
            Err(Fail::Transport(STALL)) => self.bulk(true, &[(page_phys + CSW_AT, 13)], 5000),
            other => other,
        }?;
        let b: Vec<u8> = (0..13).map(|i| unsafe { ((page + CSW_AT + i) as *const u8).read_volatile() }).collect();
        if csw != 13 || &b[0..4] != b"USBS" || u32::from_le_bytes(b[4..8].try_into().unwrap()) != tag || b[12] > 1 {
            return Err(Fail::Transport(b[12]));
        }
        if b[12] == 1 {
            // REQUEST SENSE: what went wrong.
            if cdb[0] == 0x03 {
                return Err(Fail::Check(0, 0, 0));
            }
            self.scsi_once(&[0x03, 0, 0, 0, 18, 0], &Data::InSmall(18))?;
            let sense = self.small(18, 0);
            return Err(Fail::Check(sense[2] & 0xf, sense[12], sense[13]));
        }
        Ok(moved)
    }

    /// Serves what waits on the block requests channel: whether there was something.
    pub(crate) fn serve_blocks(&mut self) -> bool {
        if !self.storage_lane {
            return false;
        }
        let mut m = [0u8; 64];
        let got = try_receive(REQUESTS, &mut m);
        if got.len <= 0 {
            return false;
        }
        let m = &m[..got.len as usize];
        if let Some((kind, number)) = media::read_about(m) {
            let here = self.stick.as_ref().filter(|s| s.number == number && !s.ejected).is_some() && self.stick_there();
            match kind {
                media::kind::ATTACH if here => {
                    let s = self.stick.as_ref().unwrap();
                    let can = block::ready::FLUSH | if s.read_only { block::ready::READ_ONLY } else { 0 };
                    let sectors = s.blocks * s.block as u64 / 512;
                    share(ANSWERS, &block::ready(sectors, number as u64, can), WINDOW_AT, WINDOW_PAGES, true);
                }
                media::kind::ATTACH => {
                    send(ANSWERS, &block::done(0, 1));
                }
                media::kind::EJECT if here => {
                    let _ = self.scsi(&[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], Data::None);
                    let _ = self.scsi(&[0x1b, 0, 0, 0, 0x02, 0], Data::None);
                    self.stick.as_mut().unwrap().ejected = true;
                    say(&format!("stick {number}: ejected"));
                    send(NOTICES, &media::about(media::kind::EJECTED, number));
                }
                media::kind::EJECT => {
                    send(NOTICES, &media::about(media::kind::EJECTED, number));
                }
                _ => {}
            }
            return true;
        }
        let Some((kind, tag, sector, sectors)) = block::read_io(m) else { return true };
        let result = match kind {
            _ if !self.stick.as_ref().is_some_and(|s| !s.ejected) => Err(Fail::Gone),
            block::kind::READ | block::kind::WRITE => self.io(kind == block::kind::READ, sector, sectors),
            _ => self.scsi(&[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], Data::None).map(|_| ()),
        };
        if let Err(e) = &result
            && !matches!(e, Fail::Gone)
        {
            say(&format!("stick: request {kind} of {sectors} sectors at {sector}: {}", e.said()));
        }
        send(ANSWERS, &block::done(tag, if result.is_ok() { 0 } else { 1 }));
        true
    }

    /// Reads or writes `sectors` sectors of 512 bytes from `sector`, through the window, in
    /// commands of at most 120 KiB.
    fn io(&mut self, read: bool, sector: u64, sectors: u64) -> Result<(), Fail> {
        let s = self.stick.as_ref().ok_or(Fail::Gone)?;
        let per = s.block as u64 / 512;
        if sectors == 0
            || sectors > block::WINDOW_SECTORS
            || !sector.is_multiple_of(per)
            || !sectors.is_multiple_of(per)
        {
            return Err(Fail::Check(5, 0x24, 0));
        }
        if !read && s.read_only {
            return Err(Fail::Check(7, 0x27, 0));
        }
        if (sector + sectors) / per > s.blocks {
            return Err(Fail::Check(5, 0x21, 0));
        }
        let mut done = 0;
        while done < sectors {
            let n = (sectors - done).min(MOST_SECTORS / per * per);
            let (lba, count) = ((sector + done) / per, n / per);
            let bytes = (n * 512) as usize;
            // The data starts where `done` is in the window (a whole page: 240 sectors are 30).
            let pieces = self.window_pieces((done * 512) as usize, bytes);
            let cdb: Vec<u8> = if lba + count > u32::MAX as u64 {
                let mut c = alloc::vec![0u8; 16];
                c[0] = if read { 0x88 } else { 0x8a };
                c[2..10].copy_from_slice(&lba.to_be_bytes());
                c[10..14].copy_from_slice(&be32(count as u32));
                c
            } else {
                let mut c = alloc::vec![0u8; 10];
                c[0] = if read { 0x28 } else { 0x2a };
                c[2..6].copy_from_slice(&be32(lba as u32));
                c[7..9].copy_from_slice(&(count as u16).to_be_bytes());
                c
            };
            match self.scsi(&cdb, Data::Pages(read, pieces)) {
                Ok(moved) if moved as usize == bytes => {}
                Ok(_) => return Err(Fail::Transport(SHORT_PACKET)),
                Err(e) => return Err(e),
            }
            done += n;
        }
        Ok(())
    }

    /// The stick on device `d` was pulled out.
    pub(crate) fn stick_gone(&mut self, d: usize) {
        if let Some(s) = self.stick.as_ref().filter(|s| s.place == d) {
            let number = s.number;
            self.stick = None;
            say(&format!("stick {number}: pulled out"));
            send(NOTICES, &media::about(media::kind::DETACHED, number));
        }
    }
}
