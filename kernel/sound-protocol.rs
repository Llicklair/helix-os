// How the sound driver and the kernel talk (docs/ampliacion.md, D4). Included by helix-user's
// `virtio-snd` (the driver) and by the kernel (sound.rs), which gives the Linux personality its
// ALSA device. Messages are 64 bytes at most.
//
// The samples: no messages for them. The driver's DMA pages, shared with the kernel with its
// READY message: a control page, then the buffer (BUFFER_PAGES pages). The kernel copies what a
// program writes into the buffer and says in the control page how far the stream goes (GIVEN);
// the driver hands the device each whole period as soon as it is there, and tells the kernel in a
// PLAYED message how much the device has given back.
//
// What the device does (its parameters, prepare, start, stop): the kernel's commands, on the
// driver's control channel (its third capability), each answered with DONE.
//
// G2 (docs/ampliacion.md): recording. A driver whose device has an input stream says so with
// READY_IN after its READY, and shares SHARED_PAGES_CAPTURE pages instead: after the playback
// buffer, the capture buffer. Each command says its stream (`Command::capture`). The driver hands
// the device the capture buffer's periods, and tells the kernel in a CAPTURED message how many
// bytes came; the kernel says in the control page how far it has read (TAKEN), and the driver
// hands a period again only once it has been read. A driver without one (hda) changes nothing.

/// The buffer: 64 KiB at most.
pub const BUFFER_PAGES: u64 = 16;
pub const BUFFER_MAX: usize = BUFFER_PAGES as usize * 4096;
/// What the driver shares with the kernel: the control page, then the buffer.
pub const SHARED_PAGES: u64 = 1 + BUFFER_PAGES;
/// G2: with an input stream, the capture buffer after the playback one.
pub const SHARED_PAGES_CAPTURE: u64 = 1 + 2 * BUFFER_PAGES;
/// G2: the capture buffer's first page, among the shared ones.
pub const CAPTURE_FIRST: usize = 1 + BUFFER_PAGES as usize;

/// The control page.
pub mod control {
    /// The kernel to the driver, a u64: bytes of the stream given since the last PREPARE, always
    /// whole periods (DRAIN completes the last one with silence). Written after the samples.
    pub const GIVEN: usize = 0;
    /// G2, the kernel to the driver, a u64: bytes of the capture stream the kernel has read since
    /// the last PREPARE of it. The driver hands the device a period again only once it is read.
    pub const TAKEN: usize = 8;
}

pub mod kind {
    /// The driver to the kernel: it is ready, with what its output stream can do; the shared
    /// pages come with it.
    pub const READY: u8 = 1;
    /// The driver to the kernel: a command done, with its tag and the device's status.
    pub const DONE: u8 = 2;
    /// The driver to the kernel: bytes the device has played since a PREPARE (its tag).
    pub const PLAYED: u8 = 3;
    /// G2, the driver to the kernel: bytes the device has captured since a PREPARE of the capture
    /// stream (its tag), in the capture buffer.
    pub const CAPTURED: u8 = 4;
    /// G2, the driver to the kernel, after READY: what its input stream can do (as READY says).
    pub const READY_IN: u8 = 5;
    /// The kernel to the driver: the stream's parameters (VIRTIO_SND_R_PCM_SET_PARAMS).
    pub const SET_PARAMS: u8 = 10;
    /// Releases what the device still holds if it was started since, then prepares the stream;
    /// the stream starts again from byte 0.
    pub const PREPARE: u8 = 11;
    pub const START: u8 = 12;
    pub const STOP: u8 = 13;
}

/// The virtio status of a command that went well (virtio 1.2, 5.14.6.1).
pub const OK: u32 = 0x8000;

/// What the driver is started with, as its argument.
pub mod start {
    /// Touch the first byte after its device's registers, which is nobody's: it must be stopped
    /// there (as N5.1).
    pub const ROGUE: u64 = 1 << 61;
}

/// What the output stream can do, as the device says it (virtio_snd_pcm_info): its formats and
/// rates as virtio's bits, and its channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub stream: u32,
    pub formats: u64,
    pub rates: u64,
    pub channels_min: u8,
    pub channels_max: u8,
}

/// A command of the kernel's. SET_PARAMS uses every field (the format and the rate as virtio's
/// numbers); the others, only the tag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Command {
    pub kind: u8,
    pub tag: u32,
    pub buffer_bytes: u32,
    pub period_bytes: u32,
    pub channels: u8,
    pub format: u8,
    pub rate: u8,
    /// G2: for the capture stream (byte 19, which was 0: playback).
    pub capture: bool,
}

fn word32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn word64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

pub fn ready(info: &Info) -> [u8; 32] {
    let mut m = [0u8; 32];
    m[0] = kind::READY;
    put32(&mut m, 4, info.stream);
    put64(&mut m, 8, info.formats);
    put64(&mut m, 16, info.rates);
    m[24] = info.channels_min;
    m[25] = info.channels_max;
    m
}
/// G2: READY_IN, what the input stream can do.
pub fn ready_in(info: &Info) -> [u8; 32] {
    let mut m = ready(info);
    m[0] = kind::READY_IN;
    m
}

/// What a READY or a READY_IN says.
pub fn read_ready(m: &[u8]) -> Option<Info> {
    (m.len() >= 32 && (m[0] == kind::READY || m[0] == kind::READY_IN)).then(|| Info {
        stream: word32(m, 4),
        formats: word64(m, 8),
        rates: word64(m, 16),
        channels_min: m[24],
        channels_max: m[25],
    })
}

pub fn done(tag: u32, status: u32) -> [u8; 12] {
    let mut m = [0u8; 12];
    m[0] = kind::DONE;
    put32(&mut m, 4, tag);
    put32(&mut m, 8, status);
    m
}
/// (tag, status)
pub fn read_done(m: &[u8]) -> Option<(u32, u32)> {
    (m.len() >= 12 && m[0] == kind::DONE).then(|| (word32(m, 4), word32(m, 8)))
}

pub fn played(prepare: u32, bytes: u64) -> [u8; 16] {
    let mut m = [0u8; 16];
    m[0] = kind::PLAYED;
    put32(&mut m, 4, prepare);
    put64(&mut m, 8, bytes);
    m
}
/// (the PREPARE's tag, bytes)
pub fn read_played(m: &[u8]) -> Option<(u32, u64)> {
    (m.len() >= 16 && m[0] == kind::PLAYED).then(|| (word32(m, 4), word64(m, 8)))
}

/// G2: CAPTURED, bytes captured since the capture stream's PREPARE (its tag).
pub fn captured(prepare: u32, bytes: u64) -> [u8; 16] {
    let mut m = played(prepare, bytes);
    m[0] = kind::CAPTURED;
    m
}
/// (the PREPARE's tag, bytes)
pub fn read_captured(m: &[u8]) -> Option<(u32, u64)> {
    (m.len() >= 16 && m[0] == kind::CAPTURED).then(|| (word32(m, 4), word64(m, 8)))
}

impl Command {
    pub fn encode(&self) -> [u8; 20] {
        let mut m = [0u8; 20];
        m[0] = self.kind;
        put32(&mut m, 4, self.tag);
        put32(&mut m, 8, self.buffer_bytes);
        put32(&mut m, 12, self.period_bytes);
        m[16] = self.channels;
        m[17] = self.format;
        m[18] = self.rate;
        m[19] = self.capture as u8;
        m
    }
    pub fn decode(m: &[u8]) -> Option<Command> {
        (m.len() >= 20 && (kind::SET_PARAMS..=kind::STOP).contains(&m[0])).then(|| Command {
            kind: m[0],
            tag: word32(m, 4),
            buffer_bytes: word32(m, 8),
            period_bytes: word32(m, 12),
            channels: m[16],
            format: m[17],
            rate: m[18],
            capture: m[19] == 1,
        })
    }
}
