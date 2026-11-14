//! helix-sound (docs/ampliacion.md, D4): Hélix's sound server. A service of helix-launch, on
//! demand, at /tmp/helix/sound.sock (/etc/helix/services.d/sonido); started by hand, it makes
//! that socket itself. It mixes what its clients send (helix_sound's protocol) into 48000 Hz,
//! 16-bit stereo, a sum that saturates, and plays it on ALSA's device, which it opens when the
//! first client comes and lets go, after a drain, when none is left. A client that falls behind
//! misses what it did not send in time, which plays as silence; the others go on. It ends after
//! IDLE_MS with no client.
//!
//! S2: the volume (helix_sound::volume), applied here to every sample of the mix. A client that
//! starts with "HVOL" asks for it or changes it, and goes. It starts at 100 and not silenced, or as
//! /tmp/helix/sound.state says, where every change is kept while the machine is on.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

use helix_sound::alsa::{self, Params, Pcm};
use helix_sound::volume::{self, VOLUME_MAGIC, Volume};
use helix_sound::{BITS, CHANNELS, HEADER, RATE, SOCKET, read_header};

const DEVICE: &str = "/dev/snd/pcmC0D0p";
/// Frames in a period, and periods in the device's buffer (85 ms).
const PERIOD: usize = 1024;
const PERIODS: u32 = 4;
/// The most frames kept for a client: its socket holds the rest.
const KEEP: usize = 16 * PERIOD;
const IDLE_MS: u64 = 30_000;
const EINVAL: i32 = 22;
const EPIPE: i64 = -32;

struct Client {
    stream: UnixStream,
    header: Vec<u8>,
    channels: usize,
    /// Bytes of a frame not whole yet, and the frames waiting to be mixed.
    partial: Vec<u8>,
    frames: VecDeque<[i16; 2]>,
    ended: bool,
    taken: u32,
    /// S2: it asked for the volume or changed it, was answered, and goes.
    control: bool,
}

impl Client {
    /// Reads what it sent: its header first, then its samples. False if it went wrong (the
    /// client goes).
    fn read(&mut self, level: &mut Volume) -> bool {
        let mut buf = [0u8; 16 << 10];
        while !self.ended && self.frames.len() < KEEP {
            match self.stream.read(&mut buf) {
                Ok(0) => self.ended = true,
                Ok(n) => {
                    let mut data = &buf[..n];
                    if self.header.len() < HEADER {
                        let k = (HEADER - self.header.len()).min(data.len());
                        self.header.extend_from_slice(&data[..k]);
                        data = &data[k..];
                        if self.header.len() == HEADER && self.header[..4] == VOLUME_MAGIC[..] {
                            self.volume(level);
                            return true;
                        }
                        if self.header.len() == HEADER && !self.accept() {
                            return false;
                        }
                    }
                    self.partial.extend_from_slice(data);
                    let size = 2 * self.channels.max(1);
                    let whole = self.partial.len() / size * size;
                    for f in self.partial[..whole].chunks_exact(size) {
                        let left = i16::from_le_bytes([f[0], f[1]]);
                        let right = if self.channels == 2 { i16::from_le_bytes([f[2], f[3]]) } else { left };
                        self.frames.push_back([left, right]);
                        self.taken += 1;
                    }
                    self.partial.drain(..whole);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// Its header: what the server plays, or EINVAL.
    fn accept(&mut self) -> bool {
        let fits = matches!(read_header(&self.header), Some((RATE, 1 | 2, BITS)));
        let answer: i32 = if fits { 0 } else { -EINVAL };
        let _ = self.stream.set_nonblocking(false);
        let sent = self.stream.write_all(&answer.to_le_bytes()).is_ok();
        let _ = self.stream.set_nonblocking(true);
        if fits {
            self.channels = read_header(&self.header).map_or(2, |h| h.1 as usize);
        }
        fits && sent
    }

    /// S2: a request for the volume: answered (and the volume changed, if it asked and may be), and
    /// the client goes.
    fn volume(&mut self, level: &mut Volume) {
        let status = match volume::read_request(&self.header) {
            Some((volume::SET, v)) => {
                *level = v;
                let _ = std::fs::write(volume::STATE, v.to_text());
                eprintln!("helix-sound: volume {} {}", v.level, if v.muted { "muted" } else { "not muted" });
                0
            }
            Some(_) => 0,
            None => -EINVAL,
        };
        let _ = self.stream.set_nonblocking(false);
        let _ = self.stream.write_all(&volume::answer(status, *level));
        self.control = true;
        self.ended = true;
    }

    /// Whether it has a period to mix, or will never have more.
    fn ready(&self) -> bool {
        self.frames.len() >= PERIOD || self.ended || self.header.len() < HEADER
    }

    /// It sent all it had and all of it is played or written: the frames it took, and it goes.
    fn finish(mut self) {
        let _ = self.stream.set_nonblocking(false);
        let _ = self.stream.write_all(&self.taken.to_le_bytes());
    }
}

/// The socket helix-launch handed it (LISTEN_FDS=1, LISTEN_PID, fd 3), or its own.
fn listener() -> std::io::Result<UnixListener> {
    let handed = std::env::var("LISTEN_FDS").ok().as_deref() == Some("1")
        && std::env::var("LISTEN_PID").ok().and_then(|p| p.parse::<u32>().ok()) == Some(std::process::id());
    if handed {
        return Ok(unsafe { UnixListener::from_raw_fd(3) });
    }
    let _ = std::fs::create_dir_all("/tmp/helix");
    let _ = std::fs::remove_file(SOCKET);
    UnixListener::bind(SOCKET)
}

/// Waits at most `ms` for something to read on any of `fds`.
fn wait(fds: &[i32], ms: i32) {
    let mut p: Vec<u64> = fds.iter().map(|&fd| fd as u32 as u64 | 1 << 32).collect(); // POLLIN
    unsafe {
        std::arch::asm!("syscall", inlateout("rax") 7i64 => _, in("rdi") p.as_mut_ptr(), in("rsi") p.len(),
             in("rdx") ms as i64, out("rcx") _, out("r11") _, options(nostack));
    }
}

/// The device, set for what the server plays, prepared; the stream starts with its buffer full.
fn open() -> Result<(Pcm, Params), String> {
    let pcm = Pcm::open(DEVICE, false).map_err(|e| format!("cannot open {DEVICE}: {e}"))?;
    let p = pcm
        .set(alsa::S16_LE, RATE, CHANNELS as u32, PERIOD as u32, PERIODS)
        .map_err(|e| format!("the device does not take 48000 Hz, 16 bits, stereo: {e}"))?;
    pcm.start_at(p.buffer, &p).map_err(|e| format!("SW_PARAMS: {e}"))?;
    match pcm.prepare() {
        0 => Ok((pcm, p)),
        e => Err(format!("PREPARE: {e}")),
    }
}

/// A period mixed: each client's next frames added, at the volume (S2), saturating; what one lacks
/// is silence.
fn mix(clients: &mut [Client], level: Volume) -> Vec<i16> {
    let mut sum = vec![0i64; PERIOD * 2];
    for c in clients.iter_mut() {
        for f in 0..PERIOD {
            let Some([l, r]) = c.frames.pop_front() else { break };
            sum[2 * f] += l as i64;
            sum[2 * f + 1] += r as i64;
        }
    }
    sum.iter().map(|&s| level.apply(s)).collect()
}

fn main() {
    let listener = match listener() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("helix-sound: cannot listen at {SOCKET}: {e}");
            std::process::exit(2);
        }
    };
    let _ = listener.set_nonblocking(true);
    eprintln!("helix-sound: listening at {SOCKET}");
    let mut clients: Vec<Client> = Vec::new();
    let mut device: Option<(Pcm, Params)> = None;
    let mut level = std::fs::read_to_string(volume::STATE).ok().and_then(|t| Volume::from_text(&t)).unwrap_or_default();
    let mut idle = Instant::now();
    let mut underruns = 0u64;
    loop {
        while let Ok((stream, _)) = listener.accept() {
            let _ = stream.set_nonblocking(true);
            clients.push(Client {
                stream,
                header: Vec::new(),
                channels: 2,
                partial: Vec::new(),
                frames: VecDeque::new(),
                ended: false,
                taken: 0,
                control: false,
            });
        }
        let mut kept = Vec::new();
        for mut c in clients.drain(..) {
            if !c.read(&mut level) || c.control {
                continue;
            }
            if c.ended && c.frames.is_empty() {
                c.finish();
            } else {
                kept.push(c);
            }
        }
        clients = kept;
        if clients.is_empty() {
            if let Some((pcm, _)) = device.take() {
                let drained = pcm.drain();
                drop(pcm);
                eprintln!("helix-sound: drained ({drained}), the device let go; underruns: {underruns}");
            }
            if idle.elapsed() > Duration::from_millis(IDLE_MS) {
                eprintln!("helix-sound: idle, ends");
                return;
            }
            wait(&[listener.as_raw_fd()], 1000);
            continue;
        }
        idle = Instant::now();
        let ready = clients.iter().all(Client::ready);
        let queued = device.as_ref().map_or(0, |(pcm, _)| pcm.delay().unwrap_or(0));
        // S2: nobody has said yet that it plays (a volume request may be on its way): the device is
        // not opened for it.
        let players = clients.iter().any(|c| c.header.len() == HEADER);
        if (!ready || !players) && (device.is_none() || queued > 2 * PERIOD as i64) {
            let mut fds: Vec<i32> = clients.iter().map(|c| c.stream.as_raw_fd()).collect();
            fds.push(listener.as_raw_fd());
            wait(&fds, 2);
            continue;
        }
        if device.is_none() {
            match open() {
                Ok(d) => device = Some(d),
                Err(why) => {
                    eprintln!("helix-sound: {why}");
                    clients.clear();
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            }
        }
        let period = mix(&mut clients, level);
        let (pcm, _) = device.as_ref().unwrap();
        loop {
            match pcm.write(&period, 2) {
                Err(EPIPE) => {
                    underruns += 1;
                    pcm.prepare();
                }
                Err(e) => {
                    eprintln!("helix-sound: a write to the device: {e}");
                    break;
                }
                Ok(_) => break,
            }
        }
    }
}
