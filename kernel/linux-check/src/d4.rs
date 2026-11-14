//! D4 (docs/ampliacion.md), on Hélix and on kernel/d4.sh's Linux: `sonido`, ALSA's device to play,
//! by its calls (the same code as helix-sound, without alsa-lib). The same program on both, and
//! kernel/d4.sh compares what they say, and the samples in the WAV file QEMU makes of what the
//! device played. And `onda <a|b> <file>`: a WAV of one of the server test's signals.
//!
//! The signals are fixed: pseudo-random samples (xorshift32), never 0, in -8000..=8000, so that
//! two of them add up without saturating. kernel/d4.py makes the same ones.

// helix-sound's own, which uses more of them.
#[allow(dead_code)]
#[path = "../../helix-sound/src/alsa.rs"]
mod alsa;
#[allow(dead_code)]
#[path = "../../helix-sound/src/wav.rs"]
mod wav;

use std::time::Duration;

use alsa::Pcm;

const DEVICE: &str = "/dev/snd/pcmC0D0p";
const RATE: u32 = 48_000;
/// The signal `sonido` plays (96 periods of 1024 frames), and the server test's two.
const SIGNAL: (u32, usize) = (0x5eed_0001, 98_304);
const A: (u32, usize) = (0x5eed_000a, 144_000);
const B: (u32, usize) = (0x5eed_000b, 144_000);
/// H1's silence after signal a, in frames (half a second).
const H1_SILENCE: usize = 24_000;
const ENOENT: i64 = -2;

/// A signal: `frames` stereo frames from `seed`.
fn signal((seed, frames): (u32, usize)) -> Vec<i16> {
    let mut x = seed;
    (0..frames * 2)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            match (x % 16_001) as i32 - 8000 {
                0 => 1,
                v => v as i16,
            }
        })
        .collect()
}

/// Writes all of `samples` (stereo): the frames written, or the error that stopped it.
fn write_all(pcm: &Pcm, samples: &[i16]) -> Result<u64, i64> {
    let mut done = 0;
    while done * 2 < samples.len() as u64 {
        match pcm.write(&samples[done as usize * 2..], 2) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) => return if done > 0 { Ok(done) } else { Err(e) },
        }
    }
    Ok(done)
}

fn said<T: std::fmt::Display>(r: Result<T, i64>) -> String {
    match r {
        Ok(v) => v.to_string(),
        Err(e) => e.to_string(),
    }
}

pub fn sonido() {
    // The device appears once its driver is there (on Linux, once devtmpfs makes its node).
    let mut opened = Pcm::open(DEVICE, false);
    for _ in 0..100 {
        if !matches!(opened, Err(ENOENT)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        opened = Pcm::open(DEVICE, false);
    }
    let pcm = match opened {
        Ok(p) => p,
        Err(e) => {
            println!("D4 open: {e}");
            println!("D4 end");
            return;
        }
    };
    println!("D4 open: ok");
    println!("D4 a second open: {}", Pcm::open(DEVICE, true).err().unwrap_or(0));
    match pcm.version() {
        Ok((a, b, c)) => println!("D4 version: {a}.{b}.{c}"),
        Err(e) => println!("D4 version: {e}"),
    }
    match pcm.info() {
        Ok((id, name)) => println!("D4 info: {id}, {name}"),
        Err(e) => println!("D4 info: {e}"),
    }
    match pcm.offer() {
        Ok(o) => println!(
            "D4 offers: formats {:#x}, {}..{} Hz, {}..{} channels",
            o.formats, o.rates.0, o.rates.1, o.channels.0, o.channels.1
        ),
        Err(e) => println!("D4 offers: {e}"),
    }
    match pcm.set(alsa::S16_LE, RATE, 2, 1024, 4) {
        Ok(p) => println!(
            "D4 params: format {}, {} Hz, {} channels, period {}, buffer {}",
            p.format, p.rate, p.channels, p.period, p.buffer
        ),
        Err(e) => println!("D4 params: {e}"),
    }
    println!("D4 prepare: {}", pcm.prepare());
    println!("D4 wrote {} frames", said(write_all(&pcm, &signal(SIGNAL))));
    println!("D4 drain: {}", pcm.drain());
    // Two periods, and the device runs dry: the next write gives EPIPE until PREPARE.
    println!("D4 prepare: {}", pcm.prepare());
    println!("D4 wrote {} frames", said(write_all(&pcm, &[0i16; 2048 * 2])));
    std::thread::sleep(Duration::from_millis(500));
    println!("D4 a write after the device ran dry: {}", said(pcm.write(&[0i16; 1024 * 2], 2)));
    println!("D4 prepare after that: {}", pcm.prepare());
    drop(pcm);
    println!("D4 end");
}

/// `onda <a|b|h1> <file>`: a WAV of the server test's signal a or b. And h1 (ampliacion.md, H1):
/// signal a, then half a second of silence, so that what QEMU still holds of a stream when it
/// stops is silence.
pub fn onda(which: &str, file: &str) -> i32 {
    let samples = match which {
        "a" => signal(A),
        "b" => signal(B),
        "h1" => {
            let mut s = signal(A);
            s.resize(s.len() + H1_SILENCE * 2, 0);
            s
        }
        _ => {
            eprintln!("onda: a, b or h1");
            return 2;
        }
    };
    match std::fs::write(file, wav::write(RATE, 2, &samples)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("onda: {file}: {e}");
            1
        }
    }
}
