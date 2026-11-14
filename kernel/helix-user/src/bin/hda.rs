//! The driver of a PC's sound (docs/ampliacion.md, H1): an Intel High Definition Audio controller
//! and its codecs, by Intel's High Definition Audio Specification 1.0a, as a task in ring 3, as
//! the other drivers are. It does not wait for interrupts: it looks at its controller every few
//! ticks and sleeps in between.
//!
//! It speaks to the kernel as virtio-snd does (sound-protocol.rs): its buffer shared with the
//! kernel, the kernel's commands (the stream's parameters, prepare, start, stop), each answered,
//! and how much has played. What its converter can do it says with virtio's numbers, which are
//! the kernel's. The codecs' graph, the path through it and the rest that touches no hardware
//! are in hda/codec.rs, which is tested on the host too (hda/tests.rs).
//!
//! An HD Audio stream's DMA runs round its cyclic buffer without waiting to be given anything,
//! as virtio's device does. So what it went through is set to zero before the kernel hears of
//! it: a DMA that passes what was written plays silence, never old samples.
//!
//! Slot 0: to the kernel. Slot 1: the controller. Slot 2: the kernel's commands. Started with
//! ROGUE, it touches the byte after its controller's registers and is stopped there.
//!
//! Not here: recording, jack sensing, HDMI and S/PDIF, more than two channels, 20 and 24 bits,
//! the DMA position buffer, interrupts, power saving, and makers' own settings.
#![no_std]
#![no_main]

extern crate alloc;

#[path = "hda/codec.rs"]
mod codec;

use alloc::format;
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};

use codec::{Group, Kind, Path, Widget, caps, get_parameter, id, param, verb};
use helix_user::heap::Heap;
use helix_user::sound::{self, BUFFER_MAX, BUFFER_PAGES, Command, Info, SHARED_PAGES, kind, start};
use helix_user::{device_config, dma, error, exit, map_device, send, share, sleep_until, time, try_receive, write};

#[global_allocator]
static HEAP: Heap = Heap::new(0x1000_0000_0000);

const SOUND: u64 = 0;
const DEVICE: u64 = 1;
const CONTROL: u64 = 2;

/// Where its controller's registers go, and its DMA pages: the CORB and the RIRB; the buffer
/// descriptor list; then the pages shared with the kernel (the control page, then the buffer).
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
const P_RINGS: usize = 0;
const P_BDL: usize = 1;
const P_SHARED: usize = 2;
const DMA_PAGES: usize = P_SHARED + SHARED_PAGES as usize;
const SHARED_AT: u64 = DMA_AT + P_SHARED as u64 * 4096;
const BUFFER_AT: u64 = SHARED_AT + 4096;
/// The CORB (up to 256 entries of 4 bytes) and the RIRB (up to 256 of 8) in their page.
const CORB: u64 = 0;
const RIRB: u64 = 0x400;

/// Timer ticks in a second (a tick is about half a millisecond), and between two looks.
const TICKS_PER_SECOND: u64 = 1907;
const LOOK_EVERY: u64 = 8;
/// How long a verb's answer, a reset and a stream's stop are waited for, in ticks.
const ANSWER_TICKS: u64 = 200;
const RESET_TICKS: u64 = 400;
/// The stream number its stream descriptor and its converter share (1 to 15).
const STREAM: u8 = 1;

// The controller's registers (3.3).
const GCAP: u64 = 0x00;
const GCTL: u64 = 0x08;
const WAKEEN: u64 = 0x0c;
const STATESTS: u64 = 0x0e;
const INTCTL: u64 = 0x20;
const CORBLBASE: u64 = 0x40;
const CORBUBASE: u64 = 0x44;
const CORBWP: u64 = 0x48;
const CORBRP: u64 = 0x4a;
const CORBCTL: u64 = 0x4c;
const CORBSIZE: u64 = 0x4e;
const RIRBLBASE: u64 = 0x50;
const RIRBUBASE: u64 = 0x54;
const RIRBWP: u64 = 0x58;
const RINTCNT: u64 = 0x5a;
const RIRBCTL: u64 = 0x5c;
const RIRBSTS: u64 = 0x5d;
const RIRBSIZE: u64 = 0x5e;
const DPLBASE: u64 = 0x70;
const DPUBASE: u64 = 0x74;
/// The stream descriptors, 0x20 bytes each from 0x80: the input ones, the output ones, then the
/// bidirectional ones (3.3.35).
const STREAMS: u64 = 0x80;
const SD_CTL: u64 = 0x00;
const SD_STS: u64 = 0x03;
const SD_LPIB: u64 = 0x04;
const SD_CBL: u64 = 0x08;
const SD_LVI: u64 = 0x0c;
const SD_FMT: u64 = 0x12;
const SD_BDPL: u64 = 0x18;
const SD_BDPU: u64 = 0x1c;

const CRST: u32 = 1;
const CORBRUN: u8 = 1 << 1;
const CORBRPRST: u16 = 1 << 15;
const RIRBDMAEN: u8 = 1 << 1;
/// RIRBCTL: the response interrupt control (RINTCTL), which lets RINTCNT's count end and start
/// again (4.4.2): with it off, QEMU's controller stops taking verbs after RINTCNT responses.
const RINTCTL: u8 = 1;
const RIRBWPRST: u16 = 1 << 15;
/// RIRBSTS: a response came (RINTFL), the RIRB overran (RIRBOIS); written 1 to clear.
const RIRB_STATUS: u8 = 1 | 1 << 2;
const SRST: u8 = 1;
const RUN: u8 = 1 << 1;
/// SDnCTL's interrupt enables (IOCE, FEIE, DEIE): kept off.
const SD_INTERRUPTS: u8 = 0b1_1100;
/// SDnCTL's stream number (23:20), and a bidirectional stream's direction, output (DIR).
const SD_STREAM_SHIFT: u32 = 20;
const SD_OUTPUT: u32 = 1 << 19;
/// SDnSTS: buffer complete, FIFO error, descriptor error, written 1 to clear.
const SD_STATUS: u8 = 0b1_1100;
const FIFO_ERROR: u8 = 1 << 3;
const DESCRIPTOR_ERROR: u8 = 1 << 4;

/// virtio's statuses of commands that went wrong (virtio 1.2, 5.14.6.1), which the kernel reads
/// as «not OK».
const NOT_SUPPORTED: u32 = 0x8002;
const IO_ERROR: u32 = 0x8003;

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

fn fail(why: &str) -> ! {
    write(why);
    write("\n");
    exit(1)
}

fn trespass(beyond: u64) -> ! {
    let byte = unsafe { (beyond as *const u8).read_volatile() };
    exit(byte as u64)
}

/// Waits until `done`, a few spins and then a tick at a time, for at most `ticks`: whether it
/// came.
fn until(mut done: impl FnMut() -> bool, ticks: u64) -> bool {
    for _ in 0..200 {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    let end = time() + ticks;
    while time() < end {
        if done() {
            return true;
        }
        sleep_until(time() + 1);
    }
    done()
}

/// The controller: its registers, and its CORB and RIRB (4.4.1).
struct Controller {
    regs: u64,
    rings: u64,
    corb_entries: u32,
    rirb_entries: u32,
    /// The last CORB entry written, and the last RIRB entry read.
    corb_wp: u32,
    rirb_rp: u32,
    /// Verbs that got no answer.
    unanswered: u32,
}

/// A ring's size register (CORBSIZE, RIRBSIZE): the largest size its capabilities (7:4) allow,
/// as (the value for 1:0, entries). A register that says no capability is taken as 256.
fn ring_size(register: u8) -> (u8, u32) {
    let capability = register >> 4;
    if capability & 0b100 != 0 || capability == 0 {
        (0b10, 256)
    } else if capability & 0b010 != 0 {
        (0b01, 16)
    } else {
        (0b00, 2)
    }
}

impl Controller {
    fn r8(&self, at: u64) -> u8 {
        read8(self.regs + at)
    }
    fn r16(&self, at: u64) -> u16 {
        read16(self.regs + at)
    }
    fn w8(&self, at: u64, v: u8) {
        write8(self.regs + at, v)
    }
    fn w16(&self, at: u64, v: u16) {
        write16(self.regs + at, v)
    }
    fn w32(&self, at: u64, v: u32) {
        write32(self.regs + at, v)
    }

    /// The CORB and the RIRB at their page (`phys`), and their DMA started (4.4.1.3, 4.4.1.5).
    fn start_rings(&mut self, phys: u64) {
        let regs = self.regs;
        self.w8(CORBCTL, 0);
        self.w8(RIRBCTL, 0);
        until(|| read8(regs + CORBCTL) & CORBRUN == 0 && read8(regs + RIRBCTL) & RIRBDMAEN == 0, RESET_TICKS);
        let (corb_size, corb_entries) = ring_size(self.r8(CORBSIZE));
        self.w8(CORBSIZE, self.r8(CORBSIZE) & !0b11 | corb_size);
        let (rirb_size, rirb_entries) = ring_size(self.r8(RIRBSIZE));
        self.w8(RIRBSIZE, self.r8(RIRBSIZE) & !0b11 | rirb_size);
        (self.corb_entries, self.rirb_entries) = (corb_entries, rirb_entries);
        let corb = phys + CORB;
        self.w32(CORBLBASE, corb as u32);
        self.w32(CORBUBASE, (corb >> 32) as u32);
        self.w16(CORBWP, 0);
        // The read pointer to 0: the bit set, seen set, cleared, seen clear. Some controllers do
        // not show it set; then the wait just ends.
        self.w16(CORBRP, CORBRPRST);
        until(|| read16(regs + CORBRP) & CORBRPRST != 0, 4);
        self.w16(CORBRP, 0);
        if !until(|| read16(regs + CORBRP) & CORBRPRST == 0, RESET_TICKS) {
            fail("hda: the CORB's read pointer stays in reset");
        }
        let rirb = phys + RIRB;
        self.w32(RIRBLBASE, rirb as u32);
        self.w32(RIRBUBASE, (rirb >> 32) as u32);
        self.w16(RIRBWP, RIRBWPRST);
        // A response a time is counted (RINTCNT 1, RINTCTL on), and RIRBSTS is cleared after each,
        // which starts the count again. No interrupt reaches anyone: INTCTL stays 0 (GIE off).
        self.w16(RINTCNT, 1);
        self.w8(RIRBSTS, RIRB_STATUS);
        (self.corb_wp, self.rirb_rp) = (0, 0);
        self.w8(RIRBCTL, RIRBDMAEN | RINTCTL);
        self.w8(CORBCTL, CORBRUN);
        if !until(|| read8(regs + CORBCTL) & CORBRUN != 0, RESET_TICKS) {
            fail("hda: the CORB does not run");
        }
    }

    /// The next response of codec `cad` in the RIRB, past unsolicited ones and other codecs'.
    fn response(&mut self, cad: u8) -> Option<u32> {
        let written = self.r16(RIRBWP) as u32 & 0xff;
        while self.rirb_rp != written % self.rirb_entries {
            self.rirb_rp = (self.rirb_rp + 1) % self.rirb_entries;
            fence(Ordering::SeqCst);
            let at = self.rings + RIRB + self.rirb_rp as u64 * 8;
            let (answer, extended) = (read32(at), read32(at + 4));
            self.w8(RIRBSTS, RIRB_STATUS);
            let (from, unsolicited) = codec::response_from(extended);
            if !unsolicited && from == cad {
                return Some(answer);
            }
        }
        None
    }

    /// Sends a verb and waits for its answer: None if the codec gave none.
    fn ask(&mut self, command: u32) -> Option<u32> {
        let cad = (command >> 28) as u8;
        // A late answer to a verb given up on is nobody's now (no codec has address 15).
        while self.response(0xf).is_some() {}
        self.w8(RIRBSTS, RIRB_STATUS);
        self.corb_wp = (self.corb_wp + 1) % self.corb_entries;
        write32(self.rings + CORB + self.corb_wp as u64 * 4, command);
        fence(Ordering::SeqCst);
        self.w16(CORBWP, self.corb_wp as u16);
        let end = time() + ANSWER_TICKS;
        let mut spins = 0;
        loop {
            if let Some(answer) = self.response(cad) {
                return Some(answer);
            }
            if spins < 500 {
                spins += 1;
                core::hint::spin_loop();
                continue;
            }
            if time() >= end {
                self.unanswered += 1;
                return None;
            }
            sleep_until(time() + 1);
        }
    }

    fn parameter(&mut self, cad: u8, nid: u8, which: u8) -> u32 {
        self.ask(get_parameter(cad, nid, which)).unwrap_or(0)
    }
}

/// A codec's audio function group and its widgets, as the codec says them (7.3.4); None if it
/// has none.
fn read_group(c: &mut Controller, cad: u8) -> Option<Group> {
    let (first, count) = codec::subordinates(c.ask(get_parameter(cad, 0, param::NODE_COUNT))?);
    let group = (first as u16..first as u16 + count as u16)
        .map(|n| n as u8)
        .find(|&n| c.parameter(cad, n, param::FUNCTION_GROUP_TYPE) & 0xff == codec::AUDIO_GROUP)?;
    c.ask(verb(cad, group, id::SET_POWER_STATE, codec::D0));
    // Its power state reached (PS-Act, 7:4) before its widgets are asked.
    until(|| c.ask(verb(cad, group, id::GET_POWER_STATE, 0)).is_none_or(|s| s >> 4 & 0xf == 0), 200);
    let (amp_in, amp_out) = (c.parameter(cad, group, param::AMP_IN_CAPS), c.parameter(cad, group, param::AMP_OUT_CAPS));
    let (pcm, formats) = (c.parameter(cad, group, param::PCM), c.parameter(cad, group, param::STREAM_FORMATS));
    let (first, count) = codec::subordinates(c.ask(get_parameter(cad, group, param::NODE_COUNT))?);
    let mut widgets = Vec::new();
    for nid in (first as u16..(first as u16 + count as u16).min(0x100)).map(|n| n as u8) {
        let Some(widget_caps) = c.ask(get_parameter(cad, nid, param::AUDIO_WIDGET_CAPS)) else { continue };
        let mut w = Widget { nid, caps: widget_caps, ..Widget::default() };
        let kind = w.kind();
        if kind == Kind::Pin {
            w.pin_caps = c.parameter(cad, nid, param::PIN_CAPS);
            w.config = c.ask(verb(cad, nid, id::GET_CONFIG_DEFAULT, 0)).unwrap_or(0);
        }
        if widget_caps & caps::CONNECTIONS != 0 {
            let length = c.parameter(cad, nid, param::CONNECTION_LIST_LENGTH);
            let (entries, per) = codec::connection_list(length);
            let responses: Vec<u32> = (0..entries)
                .step_by(per)
                .map(|offset| c.ask(verb(cad, nid, id::GET_CONNECTION_LIST_ENTRY, offset as u8)).unwrap_or(0))
                .collect();
            w.connections = codec::connections(length, &responses);
        }
        (w.amp_in, w.amp_out) = if widget_caps & caps::AMP_OVERRIDE != 0 {
            (c.parameter(cad, nid, param::AMP_IN_CAPS), c.parameter(cad, nid, param::AMP_OUT_CAPS))
        } else {
            (amp_in, amp_out)
        };
        if matches!(kind, Kind::Output | Kind::Input) {
            (w.pcm, w.formats) = if widget_caps & caps::FORMAT_OVERRIDE != 0 {
                (c.parameter(cad, nid, param::PCM), c.parameter(cad, nid, param::STREAM_FORMATS))
            } else {
                (pcm, formats)
            };
        }
        widgets.push(w);
    }
    Some(Group { cad, nid: group, widgets })
}

struct Driver {
    c: Controller,
    /// The stream descriptor's registers, and whether it is a bidirectional one.
    sd: u64,
    bidirectional: bool,
    /// The codec and the converter of the path.
    cad: u8,
    converter: u8,
    /// The buffer descriptor list's page, and the buffer's pages, physical.
    bdl_phys: u64,
    buffer: [u64; BUFFER_PAGES as usize],
    /// The stream's parameters, as the kernel set them: its format, bytes a second, the buffer's
    /// and a period's bytes.
    format: u16,
    bytes_per_second: u64,
    buffer_bytes: u32,
    period_bytes: u32,
    /// Since the last PREPARE (its tag): whether it may start, whether it runs, the bytes the
    /// DMA went through and those told to the kernel.
    prepare: u32,
    prepared: bool,
    running: bool,
    consumed: u64,
    reported: u64,
    /// The position seen at the last look, and when.
    last_lpib: u32,
    last_look: u64,
    warned: bool,
}

impl Driver {
    fn sd8(&self, at: u64) -> u8 {
        read8(self.sd + at)
    }

    /// SET_PARAMS: the format for the converter and the stream, and the buffer's sizes.
    fn set_params(&mut self, c: &Command) -> u32 {
        let Some(format) = codec::format_for(c.format, c.rate, c.channels) else { return NOT_SUPPORTED };
        let Some((rate, bits, channels)) = codec::read_format(format) else { return NOT_SUPPORTED };
        let (buffer, period) = (c.buffer_bytes, c.period_bytes);
        if period == 0
            || buffer as usize > BUFFER_MAX
            || buffer % period != 0
            || codec::bdl(&self.buffer, buffer).is_none()
        {
            return NOT_SUPPORTED;
        }
        self.stop();
        self.format = format;
        self.bytes_per_second = rate as u64 * (bits as u64 / 8) * channels as u64;
        (self.buffer_bytes, self.period_bytes) = (buffer, period);
        self.prepared = false;
        sound::OK
    }

    /// PREPARE: the stream stopped and reset, the buffer zeroed, its list and format written, and
    /// the converter on the stream; it starts again from byte 0 (4.5.3).
    fn prepare(&mut self, tag: u32) -> u32 {
        self.stop();
        self.prepared = false;
        let Some(entries) = codec::bdl(&self.buffer, self.buffer_bytes) else { return IO_ERROR };
        let sd = self.sd;
        write8(sd + SD_CTL, self.sd8(SD_CTL) & !SD_INTERRUPTS | SRST);
        if !until(|| read8(sd + SD_CTL) & SRST != 0, RESET_TICKS) {
            write("hda: the stream did not go into reset\n");
            return IO_ERROR;
        }
        write8(sd + SD_CTL, self.sd8(SD_CTL) & !SRST);
        if !until(|| read8(sd + SD_CTL) & SRST == 0, RESET_TICKS) {
            write("hda: the stream did not come out of reset\n");
            return IO_ERROR;
        }
        unsafe { core::ptr::write_bytes(BUFFER_AT as *mut u8, 0, BUFFER_MAX) };
        let list = DMA_AT + P_BDL as u64 * 4096;
        for (i, &(address, length)) in entries.iter().enumerate() {
            let at = list + i as u64 * 16;
            write32(at, address as u32);
            write32(at + 4, (address >> 32) as u32);
            write32(at + 8, length);
            write32(at + 12, 0); // no interrupt on completion: the driver looks
        }
        fence(Ordering::SeqCst);
        write8(sd + SD_STS, SD_STATUS);
        write32(sd + SD_BDPL, self.bdl_phys as u32);
        write32(sd + SD_BDPU, (self.bdl_phys >> 32) as u32);
        write32(sd + SD_CBL, self.buffer_bytes);
        write16(sd + SD_LVI, entries.len() as u16 - 1);
        write16(sd + SD_FMT, self.format);
        // The stream number, and for a bidirectional stream its direction. SDnCTL is three
        // bytes: the fourth (SDnSTS) is written 0, which clears nothing.
        let mut ctl = read32(sd + SD_CTL) & 0x00ff_ffff & !(SD_INTERRUPTS as u32) & !(0xf << SD_STREAM_SHIFT);
        ctl |= (STREAM as u32) << SD_STREAM_SHIFT | if self.bidirectional { SD_OUTPUT } else { 0 };
        write32(sd + SD_CTL, ctl);
        for v in codec::stream_verbs(self.cad, self.converter, self.format, STREAM) {
            self.c.ask(v);
        }
        (self.prepare, self.prepared, self.consumed, self.reported, self.warned) = (tag, true, 0, 0, false);
        sound::OK
    }

    /// START: the DMA runs.
    fn start(&mut self) -> u32 {
        if !self.prepared {
            return IO_ERROR;
        }
        (self.last_lpib, self.last_look) = (read32(self.sd + SD_LPIB), time());
        write8(self.sd + SD_CTL, self.sd8(SD_CTL) | RUN);
        self.running = true;
        sound::OK
    }

    /// STOP: the DMA stops, and is seen stopped; a PREPARE comes before it runs again.
    fn stop(&mut self) {
        let sd = self.sd;
        write8(sd + SD_CTL, self.sd8(SD_CTL) & !RUN);
        if !until(|| read8(sd + SD_CTL) & RUN == 0, RESET_TICKS) {
            write("hda: the stream does not stop\n");
        }
        self.running = false;
        self.prepared = false;
    }

    /// A command of the kernel's: done, and answered.
    fn command(&mut self, c: &Command) {
        let status = match c.kind {
            kind::SET_PARAMS => self.set_params(c),
            kind::PREPARE => self.prepare(c.tag),
            kind::START => self.start(),
            _ => {
                self.stop();
                sound::OK
            }
        };
        send(SOUND, &sound::done(c.tag, status));
    }

    /// Where the DMA is: what it went through since the last look is set to zero, and the
    /// kernel told each time the count crosses the end of a period.
    fn look(&mut self) {
        if !self.running {
            return;
        }
        let status = self.sd8(SD_STS);
        if status & (FIFO_ERROR | DESCRIPTOR_ERROR) != 0 && !self.warned {
            write(&format!("hda: the stream says an error (SDnSTS {status:#04x})\n"));
            self.warned = true;
        }
        let now = time();
        let lpib = read32(self.sd + SD_LPIB);
        let moved = codec::advanced(
            self.last_lpib,
            lpib,
            self.buffer_bytes,
            now - self.last_look,
            self.bytes_per_second,
            TICKS_PER_SECOND,
        );
        (self.last_lpib, self.last_look) = (lpib, now);
        if moved == 0 {
            return;
        }
        for (at, length) in codec::ring_pieces(self.consumed, moved, self.buffer_bytes) {
            if length > 0 {
                unsafe { core::ptr::write_bytes((BUFFER_AT + at as u64) as *mut u8, 0, length as usize) };
            }
        }
        self.consumed += moved;
        let period = self.period_bytes.max(1) as u64;
        if self.consumed / period > self.reported / period {
            fence(Ordering::SeqCst);
            send(SOUND, &sound::played(self.prepare, self.consumed));
            self.reported = self.consumed;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let mut config = [0u8; 256];
    if device_config(DEVICE, &mut config) != 256 {
        fail("hda: no device");
    }
    if config[0x0b] != 0x04 || config[0x0a] != 0x03 {
        fail("hda: the device is not an HD Audio controller (class 04, subclass 03)");
    }
    let size = map_device(DEVICE, 0, DEVICE_AT);
    if size <= 0 {
        fail("hda: cannot map the controller's registers");
    }
    if arg & start::ROGUE != 0 {
        // Not its own, and not its controller's: it is stopped here.
        trespass(DEVICE_AT + size as u64);
    }
    let regs = DEVICE_AT;
    let gcap = read16(regs + GCAP);
    let (outputs, inputs, both) = ((gcap >> 12 & 0xf) as u64, (gcap >> 8 & 0xf) as u64, (gcap >> 3 & 0x1f) as u64);
    // Everything stopped, then the controller into reset (4.2.2).
    for n in 0..inputs + outputs + both {
        let ctl = regs + STREAMS + n * 0x20 + SD_CTL;
        write8(ctl, read8(ctl) & !(RUN | SD_INTERRUPTS));
    }
    write8(regs + CORBCTL, 0);
    write8(regs + RIRBCTL, 0);
    write32(regs + DPLBASE, 0);
    write32(regs + DPUBASE, 0);
    write32(regs + INTCTL, 0);
    write32(regs + GCTL, read32(regs + GCTL) & !CRST);
    if !until(|| read32(regs + GCTL) & CRST == 0, RESET_TICKS) {
        fail("hda: the controller does not go into reset");
    }
    // Its pages once it reaches no memory.
    let mut phys = [0u64; DMA_PAGES];
    if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
        fail("hda: no pages for DMA");
    }
    if gcap & 1 == 0 && phys.iter().any(|&p| p >> 32 != 0) {
        fail("hda: the controller has 32-bit addresses only, and its pages are above 4 GiB");
    }
    sleep_until(time() + 2);
    write32(regs + GCTL, read32(regs + GCTL) | CRST);
    if !until(|| read32(regs + GCTL) & CRST != 0, RESET_TICKS) {
        fail("hda: the controller does not come out of reset");
    }
    // The codecs say they are there within 521 µs of the reset (4.3); a few ticks more.
    sleep_until(time() + 4);
    until(|| read16(regs + STATESTS) & 0x7fff != 0, 100);
    let codecs = read16(regs + STATESTS) & 0x7fff;
    write16(regs + STATESTS, codecs);
    write16(regs + WAKEEN, 0);
    write32(regs + INTCTL, 0);
    let mut c = Controller {
        regs,
        rings: DMA_AT + P_RINGS as u64 * 4096,
        corb_entries: 256,
        rirb_entries: 256,
        corb_wp: 0,
        rirb_rp: 0,
        unanswered: 0,
    };
    c.start_rings(phys[P_RINGS]);
    let mut groups = Vec::new();
    for cad in (0..15u8).filter(|&cad| codecs & 1 << cad != 0) {
        let vendor = c.parameter(cad, 0, param::VENDOR_ID);
        match read_group(&mut c, cad) {
            Some(g) => {
                write(&format!(
                    "hda: codec {cad}: vendor {vendor:#010x}, audio function group {:#04x}, {} widgets\n",
                    g.nid,
                    g.widgets.len()
                ));
                groups.push(g);
            }
            None => {
                write(&format!("hda: codec {cad}: vendor {vendor:#010x}, no audio function group\n"));
            }
        }
    }
    if codecs == 0 {
        fail("hda: no codec on the link");
    }
    let Some(path) = codec::find_path(&groups) else { fail("hda: no codec has a path from a converter to an output") };
    let group = groups.iter().find(|g| g.cad == path.cad).unwrap();
    for v in codec::path_verbs(group, &path) {
        c.ask(v);
    }
    let converter = group.widget(path.converter()).unwrap();
    let Some((formats, rates)) = codec::offer(converter.pcm, converter.formats) else {
        fail("hda: the converter offers nothing")
    };
    // The first output stream descriptor, behind the input ones; or the first bidirectional.
    let (index, bidirectional) = if outputs > 0 {
        (inputs, false)
    } else if both > 0 {
        (inputs + outputs, true)
    } else {
        fail("hda: the controller has no output stream")
    };
    let mut buffer = [0u64; BUFFER_PAGES as usize];
    buffer.copy_from_slice(&phys[P_SHARED + 1..]);
    let mut d = Driver {
        sd: regs + STREAMS + index * 0x20,
        bidirectional,
        cad: path.cad,
        converter: path.converter(),
        bdl_phys: phys[P_BDL],
        buffer,
        format: 0,
        bytes_per_second: 0,
        buffer_bytes: 0,
        period_bytes: 0,
        prepare: 0,
        prepared: false,
        running: false,
        consumed: 0,
        reported: 0,
        last_lpib: 0,
        last_look: 0,
        warned: false,
        c,
    };
    d.stop();
    let info = Info { stream: index as u32, formats, rates, channels_min: 2, channels_max: 2 };
    loop {
        match share(SOUND, &sound::ready(&info), SHARED_AT, SHARED_PAGES, true) {
            0 => break,
            error::AGAIN => sleep_until(time() + 1),
            _ => fail("hda: cannot share its pages with the kernel"),
        }
    }
    say_ready(&d, &path, &info, (inputs, outputs, both));
    let mut message = [0u8; 64];
    loop {
        let mut busy = false;
        loop {
            let got = try_receive(CONTROL, &mut message);
            if got.len < 0 {
                break;
            }
            if let Some(command) = Command::decode(&message[..got.len as usize]) {
                d.command(&command);
                busy = true;
            }
        }
        d.look();
        if !busy {
            sleep_until(time() + LOOK_EVERY);
        }
    }
}

/// "hda: ready, ...": the path, the stream, and what it offers.
fn say_ready(d: &Driver, path: &Path, info: &Info, (inputs, outputs, both): (u64, u64, u64)) {
    let hops: Vec<alloc::string::String> = path.hops.iter().map(|h| format!("{:#04x}", h.nid)).collect();
    write(&format!(
        "hda: ready, codec {}: {} (pin {:#04x}, {:?}); stream descriptor {} ({inputs} in, {outputs} out, {both} both); formats {:#x}, rates {:#x}, 2 channels; {} verbs unanswered\n",
        path.cad,
        hops.join(" -> "),
        path.pin(),
        path.device,
        info.stream,
        info.formats,
        info.rates,
        d.c.unanswered
    ));
}
