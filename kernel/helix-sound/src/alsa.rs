//! ALSA's PCM device, to play, by its calls as Linux's include/uapi/sound/asound.h says them
//! (x86_64), without alsa-lib: what helix-sound uses, and `linux-check sonido` (ampliacion.md,
//! D4), the same on Hélix and on Linux. Errors are Linux's numbers, negative.

#[cfg(target_arch = "x86_64")]
use std::arch::asm;
use std::ffi::CString;

pub const S16_LE: u32 = 2;
const RW_INTERLEAVED: u32 = 3;

const PVERSION: u64 = 0x8004_4100;
const INFO: u64 = 0x8120_4101;
const HW_REFINE: u64 = 0xc260_4110;
const HW_PARAMS: u64 = 0xc260_4111;
const SW_PARAMS: u64 = 0xc088_4113;
const DELAY: u64 = 0x8008_4121;
const PREPARE: u64 = 0x4140;
const START: u64 = 0x4142;
const DROP: u64 = 0x4143;
const DRAIN: u64 = 0x4144;
const WRITEI_FRAMES: u64 = 0x4018_4150;
/// G2: reading what the device recorded (struct snd_xferi).
const READI_FRAMES: u64 = 0x8018_4151;
/// G2: the device to record (the kernel's sound.rs, ALSA's pcmC0D0c).
pub const CAPTURE_DEVICE: &str = "/dev/snd/pcmC0D0c";

// struct snd_pcm_hw_params: its masks, from 4 (32 bytes each), and its intervals, from 260
// (12 bytes each, from SAMPLE_BITS on).
const HW_SIZE: usize = 608;
const ACCESS: usize = 0;
const FORMAT: usize = 1;
const SUBFORMAT: usize = 2;
const SAMPLE_BITS: usize = 8;
const CHANNELS: usize = 10;
const RATE: usize = 11;
const PERIOD_SIZE: usize = 13;
const PERIODS: usize = 15;
const BUFFER_SIZE: usize = 17;
const LAST_INTERVAL: usize = 19;
const RMASK: usize = 512;

const O_RDWR: u64 = 2;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;

#[cfg(target_arch = "x86_64")]
unsafe fn syscall3(n: u64, a: u64, b: u64, c: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

/// W1: the library is also built on the host, for its tests (pulse); there is no device there.
#[cfg(not(target_arch = "x86_64"))]
unsafe fn syscall3(_: u64, _: u64, _: u64, _: u64) -> i64 {
    -38 // ENOSYS
}

/// What the device offers: its formats (a mask of ALSA's), its rates and its channels.
#[derive(Debug, PartialEq, Eq)]
pub struct Offer {
    pub formats: u64,
    pub rates: (u32, u32),
    pub channels: (u32, u32),
}

/// What HW_PARAMS chose.
#[derive(Debug, PartialEq, Eq)]
pub struct Params {
    pub format: u32,
    pub rate: u32,
    pub channels: u32,
    pub period: u64,
    pub buffer: u64,
}

pub struct Pcm {
    fd: i32,
}

impl Drop for Pcm {
    fn drop(&mut self) {
        unsafe { syscall3(3, self.fd as u64, 0, 0) };
    }
}

fn all_open() -> [u8; HW_SIZE] {
    let mut b = [0u8; HW_SIZE];
    for m in ACCESS..=SUBFORMAT {
        b[4 + m * 32..4 + m * 32 + 32].fill(0xff);
    }
    for i in SAMPLE_BITS..=LAST_INTERVAL {
        let at = 260 + (i - SAMPLE_BITS) * 12;
        b[at + 4..at + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    }
    b[RMASK..RMASK + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    b
}

fn interval(b: &[u8], param: usize) -> (u32, u32) {
    let at = 260 + (param - SAMPLE_BITS) * 12;
    (u32::from_le_bytes(b[at..at + 4].try_into().unwrap()), u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()))
}

fn set_interval(b: &mut [u8], param: usize, v: u32) {
    let at = 260 + (param - SAMPLE_BITS) * 12;
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    b[at + 4..at + 8].copy_from_slice(&v.to_le_bytes());
    b[at + 8..at + 12].copy_from_slice(&4u32.to_le_bytes()); // integer
}

fn set_mask(b: &mut [u8], param: usize, bit: u32) {
    let at = 4 + param * 32;
    b[at..at + 32].fill(0);
    b[at + (bit / 32) as usize * 4..at + (bit / 32) as usize * 4 + 4]
        .copy_from_slice(&(1u32 << (bit % 32)).to_le_bytes());
}

impl Pcm {
    /// Opens `path` to play: with `nonblocking`, O_NONBLOCK (a device someone has gives EBUSY).
    pub fn open(path: &str, nonblocking: bool) -> Result<Pcm, i64> {
        let c = CString::new(path).map_err(|_| -22i64)?;
        let flags = O_RDWR | O_CLOEXEC | if nonblocking { O_NONBLOCK } else { 0 };
        let fd = unsafe { syscall3(2, c.as_ptr() as u64, flags, 0) };
        if fd < 0 { Err(fd) } else { Ok(Pcm { fd: fd as i32 }) }
    }

    fn ioctl(&self, request: u64, arg: u64) -> i64 {
        unsafe { syscall3(16, self.fd as u64, request, arg) }
    }

    fn ioctl_ok(&self, request: u64, arg: u64) -> Result<(), i64> {
        match self.ioctl(request, arg) {
            0 => Ok(()),
            e => Err(e),
        }
    }

    /// Its descriptor, for poll (G2: the server waits on what it records).
    pub fn fd(&self) -> i32 {
        self.fd
    }

    /// The protocol's version: (major, minor, subminor).
    pub fn version(&self) -> Result<(u32, u32, u32), i64> {
        let mut v = 0u32;
        self.ioctl_ok(PVERSION, &mut v as *mut u32 as u64)?;
        Ok((v >> 16, v >> 8 & 0xff, v & 0xff))
    }

    /// The device's id and name (struct snd_pcm_info).
    pub fn info(&self) -> Result<(String, String), i64> {
        let mut i = [0u8; 288];
        self.ioctl_ok(INFO, i.as_mut_ptr() as u64)?;
        let text =
            |b: &[u8]| String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned();
        Ok((text(&i[16..80]), text(&i[80..160])))
    }

    /// What it offers, asked with every parameter open (HW_REFINE).
    pub fn offer(&self) -> Result<Offer, i64> {
        let mut b = all_open();
        self.ioctl_ok(HW_REFINE, b.as_mut_ptr() as u64)?;
        let at = 4 + FORMAT * 32;
        let formats = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as u64
            | (u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as u64) << 32;
        Ok(Offer { formats, rates: interval(&b, RATE), channels: interval(&b, CHANNELS) })
    }

    /// Sets interleaved access, the format, the rate, the channels, the period (frames) and
    /// how many periods the buffer has (HW_PARAMS): what it chose.
    pub fn set(&self, format: u32, rate: u32, channels: u32, period: u32, periods: u32) -> Result<Params, i64> {
        let mut b = all_open();
        set_mask(&mut b, ACCESS, RW_INTERLEAVED);
        set_mask(&mut b, FORMAT, format);
        set_interval(&mut b, CHANNELS, channels);
        set_interval(&mut b, RATE, rate);
        set_interval(&mut b, PERIOD_SIZE, period);
        set_interval(&mut b, PERIODS, periods);
        self.ioctl_ok(HW_PARAMS, b.as_mut_ptr() as u64)?;
        let at = 4 + FORMAT * 32;
        let mask = u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        Ok(Params {
            format: mask.trailing_zeros(),
            rate: interval(&b, RATE).0,
            channels: interval(&b, CHANNELS).0,
            period: interval(&b, PERIOD_SIZE).0 as u64,
            buffer: interval(&b, BUFFER_SIZE).0 as u64,
        })
    }

    /// The stream starts once `start` frames are written (SW_PARAMS), and stops when it runs
    /// dry; it wakes a writer when a period has room.
    pub fn start_at(&self, start: u64, p: &Params) -> Result<(), i64> {
        let mut b = [0u8; 136];
        b[4..8].copy_from_slice(&1u32.to_le_bytes()); // period_step
        b[16..24].copy_from_slice(&p.period.to_le_bytes()); // avail_min
        b[24..32].copy_from_slice(&1u64.to_le_bytes()); // xfer_align
        b[32..40].copy_from_slice(&start.to_le_bytes());
        b[40..48].copy_from_slice(&p.buffer.to_le_bytes()); // stop_threshold
        b[72..76].copy_from_slice(&(2u32 << 16 | 17).to_le_bytes()); // proto
        self.ioctl_ok(SW_PARAMS, b.as_mut_ptr() as u64)
    }

    pub fn prepare(&self) -> i64 {
        self.ioctl(PREPARE, 0)
    }
    pub fn start(&self) -> i64 {
        self.ioctl(START, 0)
    }
    pub fn drop_now(&self) -> i64 {
        self.ioctl(DROP, 0)
    }
    pub fn drain(&self) -> i64 {
        self.ioctl(DRAIN, 0)
    }

    /// Frames written and not played yet.
    pub fn delay(&self) -> Result<i64, i64> {
        let mut d = 0i64;
        self.ioctl_ok(DELAY, &mut d as *mut i64 as u64)?;
        Ok(d)
    }

    /// Writes interleaved samples, `channels` to a frame (WRITEI_FRAMES): how many frames went,
    /// all of them unless a signal or an error cut it short.
    pub fn write(&self, samples: &[i16], channels: usize) -> Result<u64, i64> {
        let frames = (samples.len() / channels) as u64;
        let mut x = [0u64; 3];
        x[1] = samples.as_ptr() as u64;
        x[2] = frames;
        self.ioctl_ok(WRITEI_FRAMES, x.as_mut_ptr() as u64)?;
        Ok(x[0])
    }

    /// G2: reads interleaved samples, `channels` to a frame (READI_FRAMES), into `out`: how many
    /// frames came. Opened with O_NONBLOCK, as many as there are, and EAGAIN (-11) with none.
    pub fn read(&self, out: &mut [i16], channels: usize) -> Result<u64, i64> {
        let frames = (out.len() / channels) as u64;
        let mut x = [0u64; 3];
        x[1] = out.as_mut_ptr() as u64;
        x[2] = frames;
        self.ioctl_ok(READI_FRAMES, x.as_mut_ptr() as u64)?;
        Ok(x[0])
    }
}
