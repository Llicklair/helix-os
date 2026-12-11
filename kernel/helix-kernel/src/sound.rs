//! Sound (docs/ampliacion.md, D4). The sound card's driver is a task in ring 3 (helix-user's
//! virtio-snd) that shares its buffer with the kernel (sound-protocol.rs). The kernel gives the
//! Linux personality ALSA's PCM device, /dev/snd/pcmC0D0p, with the calls of `asound.h` to play
//! by writing (no mmap), and follows ALSA's states as Linux 6.8 does (sound/core/pcm_native.c and
//! pcm_lib.c): it starts at the threshold, a write after the device ran dry gives EPIPE until
//! another PREPARE, DRAIN waits until everything is played. What the device offers is what
//! Linux's virtio_snd makes of what the device says (sound/virtio/virtio_pcm.c), with a buffer
//! of 64 KiB at most. One at a time opens it.
//!
//! G2 (ampliacion.md): recording. A card whose driver says it has an input stream (READY_IN)
//! has a second device, /dev/snd/pcmC0D0c, with the same calls and READI_FRAMES to read. Each
//! direction is a `Pcm` of its own; they share the driver and its pages (sound-protocol.rs).
//!
//! On a PC (ampliacion.md, H1) the card is an Intel HD Audio controller, and its driver
//! helix-user's hda, which speaks the same protocol and says what it can do with virtio's numbers:
//! nothing here knows which card is below, but for INFO's name.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, Cap, DEVICE, GRANT, MESSAGE, Message, RECEIVE, SEND};
use crate::linux::Step;
use crate::syscall::{copy_from_user, copy_to_user};
use crate::{memory, pci, programs, sched, task};

// Both sides include the same file, each using its half.
#[allow(dead_code)]
pub mod protocol {
    include!("../../sound-protocol.rs");
}

use protocol::{BUFFER_MAX, CAPTURE_FIRST, Command, Info, SHARED_PAGES, SHARED_PAGES_CAPTURE, control, kind};

/// virtio-sound (virtio 1.2, a modern device).
const VENDOR: u16 = 0x1af4;
const DEVICE_ID: u16 = 0x1059;
/// ampliacion.md, H1: a PC's Intel High Definition Audio controller, whoever made it (class 04,
/// subclass 03), whose driver is helix-user's hda. Used when there is no virtio-sound.
const HD_AUDIO: [u8; 2] = [0x04, 0x03];

/// The sound card: its PCI number, its driver's name and its program. virtio-sound first, then
/// an HD Audio controller.
fn card() -> Option<(u16, &'static str, &'static [u8])> {
    if let Some(n) = pci::find(VENDOR, DEVICE_ID) {
        return Some((n, "virtio-snd", programs::VIRTIO_SND));
    }
    (0..pci::count() as u16)
        .find(|&n| pci::get(n).is_some_and(|d| d.class[..2] == HD_AUDIO))
        .map(|n| (n, "hda", programs::HDA))
}

const EINVAL: i64 = 22;
const EFAULT: i64 = 14;
const EBUSY: i64 = 16;
const EPIPE: i64 = 32;
const EAGAIN: i64 = 11;
const EIO: i64 = 5;
const ENOTTY: i64 = 25;
const EBADFD: i64 = 77;

/// ALSA's PCM calls (include/uapi/sound/asound.h, x86_64).
mod call {
    pub const PVERSION: u64 = 0x8004_4100;
    pub const INFO: u64 = 0x8120_4101;
    pub const TSTAMP: u64 = 0x4004_4102;
    pub const TTSTAMP: u64 = 0x4004_4103;
    pub const USER_PVERSION: u64 = 0x4004_4104;
    pub const HW_REFINE: u64 = 0xc260_4110;
    pub const HW_PARAMS: u64 = 0xc260_4111;
    pub const HW_FREE: u64 = 0x4112;
    pub const SW_PARAMS: u64 = 0xc088_4113;
    pub const DELAY: u64 = 0x8008_4121;
    pub const HWSYNC: u64 = 0x4122;
    pub const PREPARE: u64 = 0x4140;
    pub const START: u64 = 0x4142;
    pub const DROP: u64 = 0x4143;
    pub const DRAIN: u64 = 0x4144;
    pub const WRITEI_FRAMES: u64 = 0x4018_4150;
    /// G2: reading what was captured (struct snd_xferi, as WRITEI).
    pub const READI_FRAMES: u64 = 0x8018_4151;
}

/// SNDRV_PCM_VERSION of Linux 6.8: 2.0.17.
const VERSION: u32 = 2 << 16 | 17;

/// struct snd_pcm_hw_params (608 bytes): its masks, its intervals and the rest.
mod hw {
    pub const SIZE: usize = 608;
    pub const ACCESS: usize = 0;
    pub const FORMAT: usize = 1;
    pub const SUBFORMAT: usize = 2;
    pub const SAMPLE_BITS: usize = 8;
    pub const FRAME_BITS: usize = 9;
    pub const CHANNELS: usize = 10;
    pub const RATE: usize = 11;
    pub const PERIOD_TIME: usize = 12;
    pub const PERIOD_SIZE: usize = 13;
    pub const PERIOD_BYTES: usize = 14;
    pub const PERIODS: usize = 15;
    pub const BUFFER_TIME: usize = 16;
    pub const BUFFER_SIZE: usize = 17;
    pub const BUFFER_BYTES: usize = 18;
    pub const TICK_TIME: usize = 19;
    pub const RMASK: usize = 512;
    pub const CMASK: usize = 516;
    pub const INFO: usize = 520;
    pub const MSBITS: usize = 524;
    pub const RATE_NUM: usize = 528;
    pub const RATE_DEN: usize = 532;
    pub const FIFO_SIZE: usize = 536;
    /// SNDRV_PCM_ACCESS_RW_INTERLEAVED, SNDRV_PCM_SUBFORMAT_STD.
    pub const RW_INTERLEAVED: u32 = 3;
    pub const STD: u32 = 0;
}

/// struct snd_pcm_sw_params (136 bytes): where avail_min, start_threshold, stop_threshold and
/// boundary are.
mod sw {
    pub const SIZE: usize = 136;
    pub const AVAIL_MIN: usize = 16;
    pub const START_THRESHOLD: usize = 32;
    pub const STOP_THRESHOLD: usize = 40;
    pub const BOUNDARY: usize = 64;
}

/// What the device's stream says of itself as ALSA's info bits, as virtio_snd: interleaved,
/// block transfer, batch, pause, no rewinds and sync of the application's pointer. Without
/// mmap: Hélix does not map the buffer.
const INFO_BITS: u32 = 0x0100 | 0x0001_0000 | 0x0010 | 0x0008_0000 | 0x0040_0000 | 0x0080_0000;

/// ALSA's formats virtio has (virtio_snd's g_v2a_format_map): (virtio's number, ALSA's, physical
/// bits, significant bits).
const FORMATS: [(u8, u32, u32, u32); 12] = [
    (1, 20, 8, 8),    // MU_LAW
    (2, 21, 8, 8),    // A_LAW
    (3, 0, 8, 8),     // S8
    (4, 1, 8, 8),     // U8
    (5, 2, 16, 16),   // S16_LE
    (6, 4, 16, 16),   // U16_LE
    (15, 6, 32, 24),  // S24_LE
    (16, 8, 32, 24),  // U24_LE
    (17, 10, 32, 32), // S32_LE
    (18, 12, 32, 32), // U32_LE
    (19, 14, 32, 32), // FLOAT_LE
    (20, 16, 64, 64), // FLOAT64_LE
];

/// virtio's rates, by their number, that ALSA has (virtio_snd's g_v2a_rate_map). The 6.8 of
/// kernel.org stops at 192000; the yardstick, Ubuntu's 6.8.0-149, offers 384000 too.
const RATES: [u32; 14] =
    [5512, 8000, 11025, 16000, 22050, 32000, 44100, 48000, 64000, 88200, 96000, 176400, 192000, 384000];

/// virtio_snd's module parameters, as Linux 6.8 has them by default.
const BUFFER_MS: u64 = 160;
const PERIODS_MIN: u64 = 2;
const PERIODS_MAX: u64 = 16;
const PERIOD_MS_MIN: u64 = 10;
const PERIOD_MS_MAX: u64 = 80;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Open,
    Setup,
    Prepared,
    Running,
    Xrun,
    Draining,
}

/// The stream's parameters, as HW_PARAMS chose them.
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub format: u32,
    pub virtio_format: u8,
    pub width: u32,
    pub virtio_rate: u8,
    pub channels: u32,
    pub frame_bytes: u64,
    /// In frames.
    pub period: u64,
    pub buffer: u64,
}

/// G2: the two directions, each a `Pcm`.
pub const PLAYBACK: usize = 0;
pub const CAPTURE: usize = 1;

struct Pcm {
    /// G2: whether it is the capture stream, and its buffer's first page among the shared ones.
    capture: bool,
    base: usize,
    driver: u64,
    /// The driver's commands go here.
    commands: u16,
    info: Option<Info>,
    /// The shared pages: the control page, then the buffer.
    frames: Vec<u64>,
    open: bool,
    /// Tasks waiting for it to be closed, to open it.
    openers: Vec<u64>,
    state: State,
    setup: Option<Setup>,
    start_threshold: u64,
    stop_threshold: u64,
    /// Frames written, played, and given to the driver, since the last PREPARE (capture: read,
    /// captured; `given` unused).
    appl: u64,
    hw: u64,
    given: u64,
    /// The last PREPARE's tag: the driver's PLAYED messages of another are old.
    generation: u32,
    /// The command a task waits for (its tag and kind), and its answer when it came.
    pending: Option<(u32, u8)>,
    answer: Option<(u8, u32)>,
    /// A command whose task went (it closed the device first): its answer is nobody's.
    stale: Option<u32>,
    waiting: Vec<u64>,
}

/// A direction's stream, closed.
const fn new_pcm(capture: bool, base: usize) -> Pcm {
    Pcm {
        capture,
        base,
        driver: 0,
        commands: 0,
        info: None,
        frames: Vec::new(),
        open: false,
        openers: Vec::new(),
        state: State::Open,
        setup: None,
        start_threshold: 1,
        stop_threshold: 0,
        appl: 0,
        hw: 0,
        given: 0,
        generation: 0,
        pending: None,
        answer: None,
        stale: None,
        waiting: Vec::new(),
    }
}
static PCMS: Global<[Pcm; 2]> = Global::new([new_pcm(false, 1), new_pcm(true, CAPTURE_FIRST)]);
/// The commands' tags, both directions': a DONE says only its tag.
static NEXT_TAG: AtomicU32 = AtomicU32::new(1);
/// The channel the driver speaks on, which only the kernel takes (u16::MAX: none).
static CHANNEL: AtomicU16 = AtomicU16::new(u16::MAX);
static DRIVER: AtomicU64 = AtomicU64::new(0);
/// Which driver was started (H1): 0 none, 1 virtio-snd, 2 hda.
static KIND: AtomicU8 = AtomicU8::new(0);

fn pcm(dir: usize) -> &'static mut Pcm {
    unsafe { &mut (*PCMS.get())[dir & 1] }
}

/// The name of the driver that was started, if one was.
pub fn driver() -> Option<&'static str> {
    match KIND.load(Ordering::Relaxed) {
        1 => Some("virtio-snd"),
        2 => Some("hda"),
        _ => None,
    }
}

/// Starts the sound card's driver, if there is a card: its task.
pub fn start() -> Result<u64, &'static str> {
    if DRIVER.load(Ordering::Relaxed) != 0 {
        return Err("started already");
    }
    let (n, name, program) = card().ok_or("no sound card (virtio-sound or HD Audio)")?;
    let channel = ipc::create().ok_or("no room for another channel")?;
    let commands = ipc::create().ok_or("no room for another channel")?;
    CHANNEL.store(channel, Ordering::Relaxed);
    KIND.store(if name == "hda" { 2 } else { 1 }, Ordering::Relaxed);
    let driver = task::spawn(
        name,
        program,
        0,
        false,
        &[
            Cap { channel, rights: SEND | GRANT },
            Cap { channel: n, rights: DEVICE },
            Cap { channel: commands, rights: RECEIVE },
        ],
    )?;
    DRIVER.store(driver, Ordering::Relaxed);
    without_interrupts(|| {
        for dir in [PLAYBACK, CAPTURE] {
            let p = pcm(dir);
            (p.driver, p.commands) = (driver, commands);
        }
    });
    Ok(driver)
}

/// A driver started to misbehave (as N5.1): with its card and nothing else, it touches the
/// first byte after its registers. Its task.
pub fn rogue() -> Result<u64, &'static str> {
    let (n, name, program) = card().ok_or("no sound card (virtio-sound or HD Audio)")?;
    let none = Cap { channel: 0, rights: 0 };
    task::spawn(name, program, protocol::start::ROGUE, false, &[none, Cap { channel: n, rights: DEVICE }])
}

/// What the driver said its output stream can do, once it is ready.
pub fn info() -> Option<Info> {
    without_interrupts(|| pcm(PLAYBACK).info.filter(|_| pcm(PLAYBACK).frames.len() >= SHARED_PAGES as usize))
}

/// G2: what its input stream can do, if it has one and shared the capture buffer.
pub fn capture_info() -> Option<Info> {
    without_interrupts(|| pcm(CAPTURE).info.filter(|_| pcm(CAPTURE).frames.len() == SHARED_PAGES_CAPTURE as usize))
}

/// Whether there is a device to open in direction `dir` (/dev/snd/pcmC0D0p, G2: pcmC0D0c).
pub fn present(dir: usize) -> bool {
    if dir == CAPTURE { capture_info().is_some() } else { info().is_some() }
}

/// What poll says of the device: POLLOUT with room for a frame (G2: POLLIN with a frame to
/// read), POLLERR after it ran dry (or over).
pub fn poll(dir: usize, events: u16) -> u16 {
    without_interrupts(|| {
        let p = pcm(dir);
        match (p.state, p.setup) {
            (State::Xrun, _) => 8,
            (State::Prepared | State::Running, Some(_)) if p.capture && p.hw > p.appl => events & 1,
            (State::Prepared | State::Running, Some(s)) if !p.capture && s.buffer > p.appl - p.hw => events & 4,
            _ => 0,
        }
    })
}

/// Whether the kernel takes the messages sent to `channel`: the driver's. In line, on the way
/// of every send.
#[inline(always)]
pub fn listens(channel: u16) -> bool {
    CHANNEL.load(Ordering::Relaxed) == channel
}

/// A message of the driver's (sound-protocol.rs): it is ready, with its pages; a command done;
/// or how much the device has played.
pub fn deliver(m: &Message) {
    let data = &m.data[..m.len.min(MESSAGE)];
    let grant = m.grant.map(ipc::take_grant);
    without_interrupts(|| {
        match data.first().copied() {
            Some(kind::READY) => {
                let p = pcm(PLAYBACK);
                if let (Some(info), Some(g)) = (protocol::read_ready(data), grant)
                    && (g.count == SHARED_PAGES as usize || g.count == SHARED_PAGES_CAPTURE as usize)
                {
                    for &f in &p.frames {
                        memory::let_go(f);
                    }
                    p.frames = g.frames[..g.count].to_vec();
                    p.info = Some(info);
                    // G2: the capture stream's pages come with READY_IN, if it has one.
                    let c = pcm(CAPTURE);
                    (c.frames, c.info) = (Vec::new(), None);
                    return;
                }
            }
            // G2: the input stream, on the same pages (they had room for its buffer).
            Some(kind::READY_IN) => {
                let frames = pcm(PLAYBACK).frames.clone();
                if let Some(info) = protocol::read_ready(data)
                    && frames.len() == SHARED_PAGES_CAPTURE as usize
                {
                    let c = pcm(CAPTURE);
                    (c.frames, c.info) = (frames, Some(info));
                }
            }
            Some(kind::DONE) => {
                let Some((tag, status)) = protocol::read_done(data) else { return };
                for dir in [PLAYBACK, CAPTURE] {
                    let p = pcm(dir);
                    if p.stale == Some(tag) {
                        p.stale = None;
                    } else if let Some((waited, what)) = p.pending
                        && waited == tag
                    {
                        p.pending = None;
                        p.answer = Some((what, status));
                    }
                }
            }
            Some(kind::PLAYED) => {
                let p = pcm(PLAYBACK);
                let Some((generation, bytes)) = protocol::read_played(data) else { return };
                let Some(s) = p.setup else { return };
                if generation != p.generation || !matches!(p.state, State::Running | State::Draining) {
                    return;
                }
                // Never past what was given or written, whichever is further. virtio's device
                // never plays past what it was given; HD Audio's DMA runs on (H1), and reaching
                // what was written is an xrun, as ALSA has it.
                p.hw = (bytes / s.frame_bytes).min(p.given.max(p.appl));
                if p.state == State::Draining && p.hw >= p.appl {
                    // Everything is played: the stream stops (SETUP, as after a drain on Linux).
                    p.state = State::Setup;
                    command(p, kind::STOP);
                } else if p.state == State::Running && s.buffer - (p.appl - p.hw) >= p.stop_threshold {
                    // The device ran dry (an xrun): stopped until another PREPARE.
                    p.state = State::Xrun;
                    command(p, kind::STOP);
                }
            }
            // G2: what the device captured. More than the buffer unread is an overrun (an xrun):
            // stopped until another PREPARE, as ALSA has it.
            Some(kind::CAPTURED) => {
                let p = pcm(CAPTURE);
                let Some((generation, bytes)) = protocol::read_captured(data) else { return };
                let Some(s) = p.setup else { return };
                if generation != p.generation || p.state != State::Running {
                    return;
                }
                p.hw = p.hw.max(bytes / s.frame_bytes);
                if p.hw - p.appl > s.buffer {
                    p.state = State::Xrun;
                    command(p, kind::STOP);
                }
            }
            _ => {}
        }
        for dir in [PLAYBACK, CAPTURE] {
            for id in pcm(dir).waiting.drain(..) {
                sched::wake_task(id);
            }
        }
    });
    // Pages that came with anything else are not kept.
    if let Some(g) = grant
        && without_interrupts(|| pcm(PLAYBACK).frames.first() != g.frames.first())
    {
        for &f in &g.frames[..g.count] {
            memory::let_go(f);
        }
    }
}

/// Sends the driver a command of `kind` (for SET_PARAMS, with the setup): its tag.
fn command(p: &mut Pcm, what: u8) -> u32 {
    let tag = NEXT_TAG.fetch_add(1, Ordering::Relaxed).max(1);
    let mut c = Command { kind: what, tag, capture: p.capture, ..Command::default() };
    if what == kind::SET_PARAMS
        && let Some(s) = p.setup
    {
        c.buffer_bytes = (s.buffer * s.frame_bytes) as u32;
        c.period_bytes = (s.period * s.frame_bytes) as u32;
        (c.channels, c.format, c.rate) = (s.channels as u8, s.virtio_format, s.virtio_rate);
    }
    let data = c.encode();
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    ipc::push(p.commands, message);
    sched::wake(p.commands);
    tag
}

/// Task `id` asks the driver for `what` and waits for its answer: the device's status once it
/// came, or None (it waits, and makes the same call again).
fn ask(p: &mut Pcm, id: u64, what: u8) -> Option<u32> {
    if let Some((done, status)) = p.answer
        && done == what
    {
        p.answer = None;
        return Some(status);
    }
    if p.pending.is_none() {
        p.answer = None;
        let tag = command(p, what);
        p.pending = Some((tag, what));
        if what == kind::PREPARE {
            p.generation = tag;
        }
    }
    if !p.waiting.contains(&id) {
        p.waiting.push(id);
    }
    None
}

/// Opening /dev/snd/pcmC0D0p (G2: or pcmC0D0c, `dir`): Ok(true) if it is the caller's now;
/// Ok(false) if it waits for whoever has it (and makes the call again); EBUSY with O_NONBLOCK, as
/// ALSA's snd_pcm_open.
pub fn open(dir: usize, id: u64, nonblocking: bool) -> Result<bool, i64> {
    without_interrupts(|| {
        let p = pcm(dir);
        if !p.open {
            p.open = true;
            p.openers.retain(|&o| o != id);
            p.state = State::Open;
            p.setup = None;
            p.stale = p.pending.take().map(|(tag, _)| tag);
            p.answer = None;
            return Ok(true);
        }
        if nonblocking {
            return Err(-EBUSY);
        }
        if !p.openers.contains(&id) {
            p.openers.push(id);
        }
        Ok(false)
    })
}

/// The last descriptor of it closed: what plays (or records) stops (DROP), and whoever waits to
/// open it may.
pub fn close(dir: usize) {
    without_interrupts(|| {
        let p = pcm(dir);
        if matches!(p.state, State::Running | State::Draining) {
            command(p, kind::STOP);
        }
        p.open = false;
        p.state = State::Open;
        p.setup = None;
        for id in p.openers.drain(..).chain(p.waiting.drain(..)) {
            sched::wake_task(id);
        }
    })
}

fn get32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn get64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// A mask of hw_params, its first 64 bits (ALSA's formats and accesses all fit).
fn mask(b: &[u8], param: usize) -> u64 {
    let at = 4 + param * 32;
    get32(b, at) as u64 | (get32(b, at + 4) as u64) << 32
}
fn set_mask(b: &mut [u8], param: usize, bits: u64) {
    let at = 4 + param * 32;
    b[at..at + 32].fill(0);
    put32(b, at, bits as u32);
    put32(b, at + 4, (bits >> 32) as u32);
}

/// An interval of hw_params, as whole numbers: (lowest, highest); empty if lowest > highest.
/// Its open ends are the next whole numbers in.
fn interval(b: &[u8], param: usize) -> (u64, u64) {
    let at = 260 + (param - hw::SAMPLE_BITS) * 12;
    let (min, max, flags) = (get32(b, at) as u64, get32(b, at + 4) as u64, get32(b, at + 8));
    if flags & 8 != 0 {
        return (1, 0);
    }
    let max = if max == u32::MAX as u64 { u64::MAX } else { max };
    (min + (flags & 1) as u64, max.saturating_sub((flags >> 1 & 1) as u64))
}
fn set_interval(b: &mut [u8], param: usize, lo: u64, hi: u64) {
    let at = 260 + (param - hw::SAMPLE_BITS) * 12;
    put32(b, at, lo.min(u32::MAX as u64) as u32);
    put32(b, at + 4, hi.min(u32::MAX as u64) as u32);
    put32(b, at + 8, 4); // integer
}

fn div_up(a: u64, b: u64) -> u64 {
    a.div_ceil(b.max(1))
}

/// What the device offers, as virtio_snd builds it (virtsnd_pcm_build_hw).
struct Offer {
    formats: Vec<(u32, u32, u32, u8)>, // ALSA's number, physical bits, significant bits, virtio's
    rates: Vec<(u32, u8)>,
    channels: (u64, u64),
    period_bytes: (u64, u64),
    buffer_bytes_max: u64,
}

fn offer(info: &Info) -> Offer {
    let formats: Vec<_> = FORMATS
        .iter()
        .filter(|f| info.formats & (1 << f.0) != 0)
        .map(|&(v, alsa, width, bits)| (alsa, width, bits, v))
        .collect();
    let rates: Vec<_> =
        RATES.iter().enumerate().filter(|(i, _)| info.rates & (1 << i) != 0).map(|(i, &r)| (r, i as u8)).collect();
    let sample_min = formats.iter().map(|f| f.1 as u64 / 8).min().unwrap_or(1);
    let sample_max = formats.iter().map(|f| f.1 as u64 / 8).max().unwrap_or(1);
    let rate_min = rates.first().map_or(0, |r| r.0 as u64);
    let rate_max = rates.last().map_or(0, |r| r.0 as u64);
    let (cmin, cmax) = (info.channels_min as u64, info.channels_max as u64);
    let page_align = |b: u64| b.div_ceil(4096) * 4096;
    Offer {
        formats,
        rates,
        channels: (cmin, cmax),
        period_bytes: (
            sample_min * cmin * PERIOD_MS_MIN * (rate_min / 1000),
            sample_max * cmax * PERIOD_MS_MAX * (rate_max / 1000),
        ),
        buffer_bytes_max: page_align(sample_max * cmax * BUFFER_MS * (rate_max / 1000)).min(BUFFER_MAX as u64),
    }
}

/// HW_REFINE: what is left of each parameter once the device's limits are applied. Approximate
/// for the sizes and times, as their rules are many; exact for the access, the formats, the
/// channels and the rates.
fn refine(b: &mut [u8], o: &Offer) -> Result<(), i64> {
    if mask(b, hw::ACCESS) & 1 << hw::RW_INTERLEAVED == 0 {
        return Err(-EINVAL);
    }
    let (bits_lo, bits_hi) = interval(b, hw::SAMPLE_BITS);
    let wanted = mask(b, hw::FORMAT);
    let formats: Vec<_> =
        o.formats.iter().filter(|f| wanted & 1 << f.0 != 0 && (bits_lo..=bits_hi).contains(&(f.1 as u64))).collect();
    let (clo, chi) = interval(b, hw::CHANNELS);
    let channels = (clo.max(o.channels.0), chi.min(o.channels.1));
    let (rlo, rhi) = interval(b, hw::RATE);
    let rates: Vec<u32> = o.rates.iter().map(|r| r.0).filter(|&r| (rlo..=rhi).contains(&(r as u64))).collect();
    if formats.is_empty() || channels.0 > channels.1 || rates.is_empty() {
        return Err(-EINVAL);
    }
    let width = (formats.iter().map(|f| f.1 as u64).min().unwrap(), formats.iter().map(|f| f.1 as u64).max().unwrap());
    let fb = (width.0 / 8 * channels.0, width.1 / 8 * channels.1);
    let rate = (*rates.first().unwrap() as u64, *rates.last().unwrap() as u64);
    let sizes = sizes(b, o, fb, rate)?;
    set_mask(b, hw::ACCESS, 1 << hw::RW_INTERLEAVED);
    set_mask(b, hw::FORMAT, formats.iter().fold(0, |m, f| m | 1 << f.0));
    set_mask(b, hw::SUBFORMAT, mask(b, hw::SUBFORMAT) & 1 << hw::STD);
    set_interval(b, hw::SAMPLE_BITS, width.0, width.1);
    set_interval(b, hw::FRAME_BITS, width.0 * channels.0, width.1 * channels.1);
    set_interval(b, hw::CHANNELS, channels.0, channels.1);
    set_interval(b, hw::RATE, rate.0, rate.1);
    write_sizes(b, &sizes, fb, rate);
    let single = |lo: u64, hi: u64| lo == hi;
    put32(b, hw::CMASK, get32(b, hw::RMASK));
    put32(b, hw::INFO, INFO_BITS);
    put32(b, hw::MSBITS, if formats.len() == 1 { formats[0].2 } else { 0 });
    let (num, den) = if single(rate.0, rate.1) { (rate.0 as u32, 1) } else { (0, 0) };
    put32(b, hw::RATE_NUM, num);
    put32(b, hw::RATE_DEN, den);
    put64(b, hw::FIFO_SIZE, 0);
    Ok(())
}

/// The periods' and the buffer's sizes left: (period lowest, highest, periods lowest, highest,
/// buffer lowest, highest), in frames, for frames of `fb` bytes and rates in `rate`.
struct Sizes {
    period: (u64, u64),
    periods: (u64, u64),
    buffer: (u64, u64),
}

fn sizes(b: &[u8], o: &Offer, fb: (u64, u64), rate: (u64, u64)) -> Result<Sizes, i64> {
    let us = 1_000_000u64;
    let (s_lo, s_hi) = interval(b, hw::PERIOD_SIZE);
    let (pb_lo, pb_hi) = interval(b, hw::PERIOD_BYTES);
    let (pt_lo, pt_hi) = interval(b, hw::PERIOD_TIME);
    let period = (
        s_lo.max(div_up(pb_lo, fb.1)).max(div_up(o.period_bytes.0, fb.1)).max(pt_lo.saturating_mul(rate.0) / us),
        s_hi.min(pb_hi / fb.0.max(1)).min(o.period_bytes.1 / fb.0.max(1)).min(pt_hi.saturating_mul(rate.1) / us),
    );
    let (n_lo, n_hi) = interval(b, hw::PERIODS);
    let periods = (n_lo.max(PERIODS_MIN), n_hi.min(PERIODS_MAX));
    let (z_lo, z_hi) = interval(b, hw::BUFFER_SIZE);
    let (bb_lo, bb_hi) = interval(b, hw::BUFFER_BYTES);
    let (bt_lo, bt_hi) = interval(b, hw::BUFFER_TIME);
    let buffer = (
        z_lo.max(div_up(bb_lo, fb.1)).max(bt_lo.saturating_mul(rate.0) / us).max(period.0.saturating_mul(periods.0)),
        z_hi.min(bb_hi / fb.0.max(1))
            .min(o.buffer_bytes_max / fb.0.max(1))
            .min(bt_hi.saturating_mul(rate.1) / us)
            .min(period.1.saturating_mul(periods.1)),
    );
    if period.0 == 0 || period.0 > period.1 || periods.0 > periods.1 || buffer.0 > buffer.1 {
        return Err(-EINVAL);
    }
    Ok(Sizes { period, periods, buffer })
}

fn write_sizes(b: &mut [u8], s: &Sizes, fb: (u64, u64), rate: (u64, u64)) {
    let us = 1_000_000u64;
    set_interval(b, hw::PERIOD_SIZE, s.period.0, s.period.1);
    set_interval(b, hw::PERIOD_BYTES, s.period.0 * fb.0, s.period.1 * fb.1);
    set_interval(b, hw::PERIOD_TIME, s.period.0 * us / rate.1.max(1), div_up(s.period.1 * us, rate.0));
    set_interval(b, hw::PERIODS, s.periods.0, s.periods.1);
    set_interval(b, hw::BUFFER_SIZE, s.buffer.0, s.buffer.1);
    set_interval(b, hw::BUFFER_BYTES, s.buffer.0 * fb.0, s.buffer.1 * fb.1);
    set_interval(b, hw::BUFFER_TIME, s.buffer.0 * us / rate.1.max(1), div_up(s.buffer.1 * us, rate.0));
    set_interval(b, hw::TICK_TIME, 0, 0);
}

/// HW_PARAMS: one value of each, as Linux's snd_pcm_hw_params_choose takes them: the first
/// access, format, channels and rate left, the shortest period, then the largest buffer.
fn choose(b: &mut [u8], o: &Offer) -> Result<Setup, i64> {
    refine(b, o)?;
    let format = o.formats.iter().find(|f| mask(b, hw::FORMAT) & 1 << f.0 != 0).copied().ok_or(-EINVAL)?;
    set_mask(b, hw::FORMAT, 1 << format.0);
    let channels = interval(b, hw::CHANNELS).0;
    let (rlo, rhi) = interval(b, hw::RATE);
    let rate = o.rates.iter().find(|r| (rlo..=rhi).contains(&(r.0 as u64))).copied().ok_or(-EINVAL)?;
    let fb = format.1 as u64 / 8 * channels;
    set_interval(b, hw::SAMPLE_BITS, format.1 as u64, format.1 as u64);
    set_interval(b, hw::FRAME_BITS, fb * 8, fb * 8);
    set_interval(b, hw::CHANNELS, channels, channels);
    set_interval(b, hw::RATE, rate.0 as u64, rate.0 as u64);
    let s = sizes(b, o, (fb, fb), (rate.0 as u64, rate.0 as u64))?;
    let period = s.period.0;
    let periods = (s.periods.0..=s.periods.1)
        .rev()
        .find(|&n| (s.buffer.0..=s.buffer.1).contains(&(period * n)))
        .ok_or(-EINVAL)?;
    let chosen =
        Sizes { period: (period, period), periods: (periods, periods), buffer: (period * periods, period * periods) };
    write_sizes(b, &chosen, (fb, fb), (rate.0 as u64, rate.0 as u64));
    put32(b, hw::MSBITS, format.2);
    put32(b, hw::RATE_NUM, rate.0);
    put32(b, hw::RATE_DEN, 1);
    Ok(Setup {
        format: format.0,
        virtio_format: format.3,
        width: format.1,
        virtio_rate: rate.1,
        channels: channels as u32,
        frame_bytes: fb,
        period,
        buffer: period * periods,
    })
}

/// The control page's GIVEN, after the samples it says are there.
fn give(p: &mut Pcm, frames: u64) {
    let Some(s) = p.setup else { return };
    p.given = frames;
    let at = memory::virt(p.frames[0]) as usize + control::GIVEN;
    unsafe { &*(at as *const AtomicU64) }.store(frames * s.frame_bytes, Ordering::Release);
}

/// Copies `n` frames from the program at `from` into the buffer, where the stream is: false if
/// its memory cannot be read.
fn copy_in(p: &Pcm, s: &Setup, from: u64, n: u64) -> bool {
    let buffer_bytes = s.buffer * s.frame_bytes;
    let mut at = p.appl % s.buffer * s.frame_bytes;
    let (mut from, mut left) = (from, n * s.frame_bytes);
    while left > 0 {
        let page = (at / 4096) as usize;
        let len = left.min(4096 - at % 4096).min(buffer_bytes - at);
        let to = unsafe {
            core::slice::from_raw_parts_mut(
                memory::virt(p.frames[p.base + page]).add((at % 4096) as usize),
                len as usize,
            )
        };
        if !copy_from_user(from, to) {
            return false;
        }
        (from, left, at) = (from + len, left - len, (at + len) % buffer_bytes);
    }
    true
}

/// Silence from the stream's end to the end of its period (DRAIN, as Linux 6.8 fills it).
fn fill_silence(p: &Pcm, s: &Setup, upto: u64) {
    let buffer_bytes = s.buffer * s.frame_bytes;
    let silent = match s.format {
        1 => 0x80u8, // U8
        _ => 0,
    };
    let mut frame = p.appl;
    while frame < upto {
        let at = frame % s.buffer * s.frame_bytes;
        for i in 0..s.frame_bytes {
            let byte = (at + i) % buffer_bytes;
            // The unsigned formats' silence is their middle: 0x80 at the top byte of each sample.
            let top = (i + 1) % (s.width as u64 / 8) == 0;
            let v = if matches!(s.format, 4 | 8 | 12) && top { 0x80 } else { silent };
            unsafe { *memory::virt(p.frames[p.base + (byte / 4096) as usize]).add((byte % 4096) as usize) = v };
        }
        frame += 1;
    }
}

/// G2: copies `n` frames of the capture buffer, where the stream is read up to, to the program at
/// `to`: false if its memory cannot be written.
fn copy_out(p: &Pcm, s: &Setup, to: u64, n: u64) -> bool {
    let buffer_bytes = s.buffer * s.frame_bytes;
    let mut at = p.appl % s.buffer * s.frame_bytes;
    let (mut to, mut left) = (to, n * s.frame_bytes);
    while left > 0 {
        let page = (at / 4096) as usize;
        let len = left.min(4096 - at % 4096).min(buffer_bytes - at);
        let from = unsafe {
            core::slice::from_raw_parts(memory::virt(p.frames[p.base + page]).add((at % 4096) as usize), len as usize)
        };
        if !copy_to_user(to, from) {
            return false;
        }
        (to, left, at) = (to + len, left - len, (at + len) % buffer_bytes);
    }
    true
}

/// G2: the control page's TAKEN: how far the capture stream is read, for the driver to hand the
/// device those periods again.
fn take(p: &mut Pcm) {
    let Some(s) = p.setup else { return };
    let at = memory::virt(p.frames[0]) as usize + control::TAKEN;
    unsafe { &*(at as *const AtomicU64) }.store(p.appl * s.frame_bytes, Ordering::Release);
}

/// Starts the stream (SNDRV_PCM_TRIGGER_START).
fn start_stream(p: &mut Pcm) {
    p.state = State::Running;
    command(p, kind::START);
}

/// An ioctl on /dev/snd/pcmC0D0p (G2: pcmC0D0c, `dir`) by task `id`; `written`: the frames of a
/// WRITEI_FRAMES (or READI_FRAMES) that waited, done already.
pub fn ioctl(dir: usize, id: u64, request: u64, at: u64, nonblocking: bool, written: u64) -> Step {
    without_interrupts(|| {
        let p = pcm(dir);
        let Some(info) = p.info else { return Step::Done(-EIO) };
        let state = p.state;
        let done = |r: i64| Step::Done(r);
        match request {
            call::PVERSION => done(if copy_to_user(at, &VERSION.to_le_bytes()) { 0 } else { -EFAULT }),
            call::TSTAMP | call::TTSTAMP | call::USER_PVERSION => done(0),
            call::INFO => {
                let mut i = [0u8; 288];
                // The driver's name, and its stream's (H1: hda's for an HD Audio card).
                let (id, name): (&[u8], &[u8]) = if driver() == Some("hda") {
                    (b"hda", b"HD Audio PCM 0")
                } else {
                    (b"virtio-snd", b"VirtIO PCM 0")
                };
                i[16..16 + id.len()].copy_from_slice(id);
                i[80..80 + name.len()].copy_from_slice(name);
                i[160..172].copy_from_slice(b"subdevice #0");
                put32(&mut i, 8, p.capture as u32); // stream: SNDRV_PCM_STREAM_PLAYBACK or _CAPTURE
                put32(&mut i, 200, 1); // subdevices_count; none available, it is open
                done(if copy_to_user(at, &i) { 0 } else { -EFAULT })
            }
            call::HW_REFINE | call::HW_PARAMS => {
                let mut b = [0u8; hw::SIZE];
                if !copy_from_user(at, &mut b) {
                    return done(-EFAULT);
                }
                let o = offer(&info);
                if request == call::HW_REFINE {
                    return done(match refine(&mut b, &o) {
                        Ok(()) if copy_to_user(at, &b) => 0,
                        Ok(()) => -EFAULT,
                        Err(e) => e,
                    });
                }
                if !matches!(state, State::Open | State::Setup | State::Prepared) {
                    return done(-EBADFD);
                }
                let setup = match choose(&mut b, &o) {
                    Ok(s) => s,
                    Err(e) => return done(e),
                };
                p.setup = Some(setup);
                match ask(p, id, kind::SET_PARAMS) {
                    None => Step::Block,
                    Some(status) if status != protocol::OK => {
                        p.setup = None;
                        p.state = State::Open;
                        done(-EINVAL)
                    }
                    Some(_) => {
                        p.state = State::Setup;
                        (p.start_threshold, p.stop_threshold) = (1, setup.buffer);
                        done(if copy_to_user(at, &b) { 0 } else { -EFAULT })
                    }
                }
            }
            call::HW_FREE => match state {
                State::Open | State::Setup | State::Prepared | State::Xrun => {
                    p.setup = None;
                    p.state = State::Open;
                    done(0)
                }
                _ => done(-EBADFD),
            },
            call::SW_PARAMS => {
                let Some(s) = p.setup else { return done(-EBADFD) };
                let mut b = [0u8; sw::SIZE];
                if !copy_from_user(at, &mut b) {
                    return done(-EFAULT);
                }
                let (avail_min, start, stop) =
                    (get64(&b, sw::AVAIL_MIN), get64(&b, sw::START_THRESHOLD), get64(&b, sw::STOP_THRESHOLD));
                if avail_min == 0 {
                    return done(-EINVAL);
                }
                (p.start_threshold, p.stop_threshold) = (start, stop);
                let mut boundary = s.buffer;
                while boundary * 2 <= i64::MAX as u64 - s.buffer {
                    boundary *= 2;
                }
                put64(&mut b, sw::BOUNDARY, boundary);
                done(if copy_to_user(at, &b) { 0 } else { -EFAULT })
            }
            call::PREPARE => match state {
                State::Open => done(-EBADFD),
                State::Running | State::Draining if p.pending.is_none() && p.answer.is_none() => done(-EBUSY),
                _ => {
                    if p.pending.is_none() && p.answer.is_none() {
                        (p.appl, p.hw) = (0, 0);
                        if p.capture {
                            take(p);
                        } else {
                            give(p, 0);
                        }
                    }
                    match ask(p, id, kind::PREPARE) {
                        None => Step::Block,
                        Some(status) if status != protocol::OK => done(-EIO),
                        Some(_) => {
                            p.state = State::Prepared;
                            done(0)
                        }
                    }
                }
            },
            call::START => match state {
                // G2: a capture stream starts with nothing written, as on Linux.
                State::Prepared if p.capture => {
                    start_stream(p);
                    done(0)
                }
                State::Prepared if p.appl == 0 => done(-EPIPE),
                State::Prepared => {
                    start_stream(p);
                    done(0)
                }
                _ => done(-EBADFD),
            },
            call::DROP => match state {
                State::Open => done(-EBADFD),
                State::Setup => done(0),
                _ => {
                    if matches!(state, State::Running | State::Draining) {
                        command(p, kind::STOP);
                    }
                    p.state = State::Setup;
                    for w in p.waiting.drain(..) {
                        sched::wake_task(w);
                    }
                    done(0)
                }
            },
            // G2: a capture stream's drain stops it (what was captured stays to be read until
            // another PREPARE).
            call::DRAIN if p.capture => match state {
                State::Open => done(-EBADFD),
                _ => {
                    if state == State::Running {
                        command(p, kind::STOP);
                    }
                    p.state = State::Setup;
                    done(0)
                }
            },
            call::DRAIN => {
                let Some(s) = p.setup else { return done(-EBADFD) };
                match state {
                    State::Open => return done(-EBADFD),
                    State::Prepared if p.appl == 0 => p.state = State::Setup,
                    State::Xrun => p.state = State::Setup,
                    State::Prepared | State::Running => {
                        // The last period completed with silence, and given.
                        let end = p.appl.div_ceil(s.period) * s.period;
                        fill_silence(p, &s, end);
                        give(p, end);
                        if state == State::Prepared {
                            start_stream(p);
                        }
                        p.state = State::Draining;
                    }
                    _ => {}
                }
                if p.state != State::Draining {
                    return done(0);
                }
                if nonblocking {
                    return done(-EAGAIN);
                }
                if !p.waiting.contains(&id) {
                    p.waiting.push(id);
                }
                Step::Block
            }
            call::DELAY => match state {
                State::Prepared | State::Running | State::Draining => {
                    // G2: for capture, what is captured and not read yet.
                    let delay = if p.capture { (p.hw - p.appl) as i64 } else { (p.appl - p.hw) as i64 };
                    done(if copy_to_user(at, &delay.to_le_bytes()) { 0 } else { -EFAULT })
                }
                State::Xrun => done(-EPIPE),
                _ => done(-EBADFD),
            },
            call::HWSYNC => match state {
                State::Prepared | State::Running | State::Draining => done(0),
                State::Xrun => done(-EPIPE),
                _ => done(-EBADFD),
            },
            call::WRITEI_FRAMES if !p.capture => write_frames(p, id, at, nonblocking, written),
            call::READI_FRAMES if p.capture => read_frames(p, id, at, nonblocking, written),
            call::WRITEI_FRAMES | call::READI_FRAMES => done(-EBADFD),
            _ => done(-ENOTTY),
        }
    })
}

/// WRITEI_FRAMES (struct snd_xferi: result, buf, frames), as snd_pcm_lib_write1: as much as
/// there is room for, and waits for more until all of it is written; the stream starts at its
/// threshold. Waiting, it has written `written` frames already.
fn write_frames(p: &mut Pcm, id: u64, at: u64, nonblocking: bool, written: u64) -> Step {
    let mut x = [0u8; 24];
    if !copy_from_user(at, &mut x) {
        return Step::Done(-EFAULT);
    }
    let (from, frames) = (get64(&x, 8), get64(&x, 16));
    let Some(s) = p.setup else { return Step::Done(-EBADFD) };
    let finish = |n: u64, error: i64| -> Step {
        if n == 0 && error != 0 {
            return Step::Done(error);
        }
        let mut x = x;
        put64(&mut x, 0, n);
        Step::Done(if copy_to_user(at, &x) { 0 } else { -EFAULT })
    };
    match p.state {
        State::Prepared | State::Running => {}
        State::Xrun => return finish(written, -EPIPE),
        _ => return finish(written, -EBADFD),
    }
    let mut done = written;
    while done < frames {
        let avail = s.buffer - (p.appl - p.hw);
        if avail == 0 {
            if nonblocking {
                return finish(done, -EAGAIN);
            }
            if !p.waiting.contains(&id) {
                p.waiting.push(id);
            }
            // As far as it got, should a signal cut it short.
            let mut x = x;
            put64(&mut x, 0, done);
            copy_to_user(at, &x);
            return if done == 0 { Step::Block } else { Step::Wrote(done) };
        }
        let n = avail.min(frames - done);
        if !copy_in(p, &s, from + done * s.frame_bytes, n) {
            return finish(done, -EFAULT);
        }
        p.appl += n;
        done += n;
        let whole = p.appl - p.appl % s.period;
        if whole > p.given {
            give(p, whole);
        }
        if p.state == State::Prepared && p.appl >= p.start_threshold {
            start_stream(p);
        }
    }
    finish(done, 0)
}

/// G2: READI_FRAMES (struct snd_xferi), as snd_pcm_lib_read1: what is captured, and waits for
/// more until all asked is read; a prepared stream starts on the first read. Waiting, it has read
/// `read` frames already.
fn read_frames(p: &mut Pcm, id: u64, at: u64, nonblocking: bool, read: u64) -> Step {
    let mut x = [0u8; 24];
    if !copy_from_user(at, &mut x) {
        return Step::Done(-EFAULT);
    }
    let (to, frames) = (get64(&x, 8), get64(&x, 16));
    let Some(s) = p.setup else { return Step::Done(-EBADFD) };
    let finish = |n: u64, error: i64| -> Step {
        if n == 0 && error != 0 {
            return Step::Done(error);
        }
        let mut x = x;
        put64(&mut x, 0, n);
        Step::Done(if copy_to_user(at, &x) { 0 } else { -EFAULT })
    };
    match p.state {
        State::Prepared => start_stream(p),
        State::Running => {}
        State::Xrun => return finish(read, -EPIPE),
        _ => return finish(read, -EBADFD),
    }
    let mut done = read;
    while done < frames {
        let avail = p.hw - p.appl;
        if avail == 0 {
            if nonblocking {
                return finish(done, -EAGAIN);
            }
            if !p.waiting.contains(&id) {
                p.waiting.push(id);
            }
            // As far as it got, should a signal cut it short.
            let mut x = x;
            put64(&mut x, 0, done);
            copy_to_user(at, &x);
            return if done == 0 { Step::Block } else { Step::Wrote(done) };
        }
        let n = avail.min(frames - done);
        if !copy_out(p, &s, to + done * s.frame_bytes, n) {
            return finish(done, -EFAULT);
        }
        p.appl += n;
        done += n;
        take(p);
    }
    finish(done, 0)
}
