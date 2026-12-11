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
//!
//! W1: a connection that starts with neither "HSND" nor "HVOL" speaks PulseAudio's native protocol
//! (helix_sound::pulse): Wine's winepulse.drv and any program with libpulse. Its streams are mixed
//! with the rest. The device is open while something plays: a PulseAudio client that is connected
//! but corked does not hold it.
//!
//! G2: recording. While a PulseAudio client records, the server reads the card's capture device
//! (/dev/snd/pcmC0D0c, opened without blocking) at 48000 Hz, 16 bits, stereo, and gives what came
//! to each record stream, in its own spec. With nobody recording, it lets the device go.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

use helix_sound::alsa::{self, Params, Pcm};
use helix_sound::pulse::{self, connection::Connection, connection::Sink, connection::SinkChange};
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
/// W1: what a PulseAudio client may leave unread before it is let go.
const PULSE_BACKLOG: usize = 1 << 20;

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

/// W1: a connection that has not said yet which protocol it speaks (its first four bytes).
struct Fresh {
    stream: UnixStream,
    first: Vec<u8>,
}

/// W1: a PulseAudio client, and what is still to be sent to it.
struct Pulse {
    stream: UnixStream,
    conn: Connection,
    out: Vec<u8>,
}

impl Pulse {
    /// What it sent, handled; false if it went or broke the protocol (it is let go).
    fn read(&mut self, sink: &Sink, ids: &mut u32, level: &mut Volume) -> bool {
        let mut buf = [0u8; 16 << 10];
        loop {
            match self.stream.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => {
                    if let Err(why) = self.conn.receive(&buf[..n], sink, ids) {
                        eprintln!("helix-sound: a PulseAudio client: {why}");
                        return false;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        // S2: the sink's volume or mute, from a PulseAudio client.
        if let Some(change) = self.conn.sink_change.take() {
            match change {
                SinkChange::Volume(v) => level.level = ((v as u64 * 100).div_ceil(0x10000) as u16).min(volume::FULL),
                SinkChange::Muted(m) => level.muted = m,
            }
            let _ = std::fs::write(volume::STATE, level.to_text());
        }
        self.flush()
    }

    /// Writes what it can of what is to be sent; false if the client is gone or never reads.
    fn flush(&mut self) -> bool {
        self.out.extend_from_slice(&self.conn.output());
        while !self.out.is_empty() {
            match self.stream.write(&self.out) {
                Ok(0) => return false,
                Ok(n) => {
                    self.out.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        self.out.len() <= PULSE_BACKLOG
    }
}

/// W1: the sink as PulseAudio's clients see it now (G2: and the source, if the card records).
fn sink_now(device: &Option<(Pcm, Params)>, capture: &Option<Pcm>, records: bool, level: Volume, cookie: u32) -> Sink {
    let queued = device.as_ref().map_or(0, |(pcm, _)| pcm.delay().unwrap_or(0).max(0) as u64);
    let recorded = capture.as_ref().map_or(0, |pcm| pcm.delay().unwrap_or(0).max(0) as u64);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Sink {
        latency_usec: queued * 1_000_000 / RATE as u64,
        running: device.is_some(),
        volume: (level.level as u64 * pulse::connection::VOLUME_NORM as u64 / volume::FULL as u64) as u32,
        muted: level.muted,
        now: (now.as_secs() as u32, now.subsec_micros()),
        cookie,
        capture: records,
        capture_latency_usec: recorded * 1_000_000 / RATE as u64,
    }
}

/// G2: whether the card records: its capture device opens (or someone has it). Asked once: the
/// kernel knows the path only when opening it, and cards do not come and go.
fn card_records() -> bool {
    match Pcm::open(alsa::CAPTURE_DEVICE, true) {
        Ok(_) => true,      // closed again as it goes
        Err(e) => e == -16, // EBUSY
    }
}

/// G2: the capture device, set as the server records: 48000 Hz, 16 bits, stereo, without
/// blocking; started.
fn open_capture() -> Result<Pcm, String> {
    let pcm =
        Pcm::open(alsa::CAPTURE_DEVICE, true).map_err(|e| format!("cannot open {}: {e}", alsa::CAPTURE_DEVICE))?;
    pcm.set(alsa::S16_LE, RATE, CHANNELS as u32, PERIOD as u32, PERIODS)
        .map_err(|e| format!("the capture device does not take 48000 Hz, 16 bits, stereo: {e}"))?;
    match (pcm.prepare(), pcm.start()) {
        (0, 0) => Ok(pcm),
        (p, s) => Err(format!("the capture device did not start: PREPARE {p}, START {s}")),
    }
}

/// G2: what the card recorded since the last look, to every PulseAudio client that records. The
/// device is opened when one starts and let go when none does; `failed` keeps a device that would
/// not open from being tried on every turn (once in five seconds).
fn record(capture: &mut Option<Pcm>, failed: &mut Option<Instant>, pulses: &mut [Pulse]) {
    if !pulses.iter().any(|p| p.conn.recording()) {
        if let Some(pcm) = capture.take() {
            pcm.drop_now();
            eprintln!("helix-sound: nobody records: the capture device let go");
        }
        return;
    }
    if capture.is_none() {
        if failed.is_some_and(|at| at.elapsed() < Duration::from_secs(5)) {
            return;
        }
        match open_capture() {
            Ok(pcm) => {
                *capture = Some(pcm);
                *failed = None;
            }
            Err(why) => {
                eprintln!("helix-sound: {why}");
                *failed = Some(Instant::now());
                return;
            }
        }
    }
    let Some(pcm) = capture.as_ref() else { return };
    let mut buf = vec![0i16; PERIOD * CHANNELS as usize];
    loop {
        match pcm.read(&mut buf, CHANNELS as usize) {
            Ok(n) if n > 0 => {
                let frames: Vec<[i16; 2]> = buf[..n as usize * 2].as_chunks::<2>().0.to_vec();
                for p in pulses.iter_mut() {
                    p.conn.record(&frames);
                }
                if (n as usize) < PERIOD {
                    break;
                }
            }
            // An overrun: what was not read is lost, and it records on.
            Err(EPIPE) => {
                pcm.prepare();
                pcm.start();
                break;
            }
            _ => break, // nothing yet (EAGAIN)
        }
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

/// A period mixed: each client's next frames added (W1: and each PulseAudio stream's), at the
/// volume (S2), saturating; what one lacks is silence.
fn mix(clients: &mut [Client], pulses: &mut [Pulse], level: Volume) -> Vec<i16> {
    let mut sum = vec![0i64; PERIOD * 2];
    for c in clients.iter_mut() {
        for f in 0..PERIOD {
            let Some([l, r]) = c.frames.pop_front() else { break };
            sum[2 * f] += l as i64;
            sum[2 * f + 1] += r as i64;
        }
    }
    for p in pulses.iter_mut() {
        p.conn.mix_into(&mut sum, PERIOD);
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
    let mut fresh: Vec<Fresh> = Vec::new();
    let mut clients: Vec<Client> = Vec::new();
    let mut pulses: Vec<Pulse> = Vec::new();
    let mut device: Option<(Pcm, Params)> = None;
    let mut level = std::fs::read_to_string(volume::STATE).ok().and_then(|t| Volume::from_text(&t)).unwrap_or_default();
    let mut idle = Instant::now();
    let mut underruns = 0u64;
    // W1: the PulseAudio clients' numbers (clients, streams, sink inputs), and the server's cookie.
    let mut ids = 0u32;
    let cookie = std::process::id().wrapping_mul(2_654_435_761);
    // G2: the capture device while someone records, and when it last would not open.
    let mut capture: Option<Pcm> = None;
    let mut capture_failed: Option<Instant> = None;
    let records = card_records();
    loop {
        while let Ok((stream, _)) = listener.accept() {
            let _ = stream.set_nonblocking(true);
            fresh.push(Fresh { stream, first: Vec::new() });
        }
        // W1: which protocol each new connection speaks, by its first four bytes.
        let mut still = Vec::new();
        for mut f in fresh.drain(..) {
            let mut b = [0u8; 4];
            let want = 4 - f.first.len();
            match f.stream.read(&mut b[..want]) {
                Ok(0) => continue,
                Ok(n) => f.first.extend_from_slice(&b[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => {}
                Err(_) => continue,
            }
            if f.first.len() < 4 {
                still.push(f);
                continue;
            }
            let first: [u8; 4] = f.first[..4].try_into().unwrap();
            if pulse::is_pulse(&first) {
                ids += 1;
                let mut p = Pulse { stream: f.stream, conn: Connection::new(ids), out: Vec::new() };
                let sink = sink_now(&device, &capture, records, level, cookie);
                if p.conn.receive(&first, &sink, &mut ids).is_ok() {
                    pulses.push(p);
                }
            } else {
                clients.push(Client {
                    stream: f.stream,
                    header: first.to_vec(),
                    channels: 2,
                    partial: Vec::new(),
                    frames: VecDeque::new(),
                    ended: false,
                    taken: 0,
                    control: false,
                });
            }
        }
        fresh = still;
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
        let sink = sink_now(&device, &capture, records, level, cookie);
        pulses.retain_mut(|p| p.read(&sink, &mut ids, &mut level));
        // G2: what was recorded, to whoever records.
        record(&mut capture, &mut capture_failed, &mut pulses);
        pulses.retain_mut(Pulse::flush);
        // S2: nobody has said yet that it plays (a volume request may be on its way), and no
        // PulseAudio stream plays: the device is not opened, or is let go.
        let players = clients.iter().any(|c| c.header.len() == HEADER) || pulses.iter().any(|p| p.conn.playing());
        if !players {
            if let Some((pcm, _)) = device.take() {
                let drained = pcm.drain();
                drop(pcm);
                eprintln!("helix-sound: drained ({drained}), the device let go; underruns: {underruns}");
            }
            if clients.is_empty() && pulses.is_empty() && fresh.is_empty() {
                if idle.elapsed() > Duration::from_millis(IDLE_MS) {
                    eprintln!("helix-sound: idle, ends");
                    return;
                }
                wait(&[listener.as_raw_fd()], 1000);
                continue;
            }
            idle = Instant::now();
            let mut waits = fds(&listener, &fresh, &clients, &pulses);
            waits.extend(capture.as_ref().map(Pcm::fd));
            wait(&waits, 20);
            continue;
        }
        idle = Instant::now();
        let ready = clients.iter().all(Client::ready);
        let queued = device.as_ref().map_or(0, |(pcm, _)| pcm.delay().unwrap_or(0));
        // Mixed when the device has room for it (and, before it opens, once every client has a
        // period): meanwhile the clients are read, and PulseAudio's are answered.
        if (!ready && device.is_none()) || queued > 2 * PERIOD as i64 {
            wait(&fds(&listener, &fresh, &clients, &pulses), 2);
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
        let period = mix(&mut clients, &mut pulses, level);
        pulses.retain_mut(Pulse::flush);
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

/// Every connection's descriptor, and the listener's: what a wait wakes for.
fn fds(listener: &UnixListener, fresh: &[Fresh], clients: &[Client], pulses: &[Pulse]) -> Vec<i32> {
    let mut out: Vec<i32> = clients.iter().map(|c| c.stream.as_raw_fd()).collect();
    out.extend(fresh.iter().map(|f| f.stream.as_raw_fd()));
    out.extend(pulses.iter().map(|p| p.stream.as_raw_fd()));
    out.push(listener.as_raw_fd());
    out
}
