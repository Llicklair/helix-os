//! A stream's samples, as its client sends them, into what the server mixes: 48000 Hz stereo, each
//! sample in 16 bits' range. Linear interpolation between frames for another rate; a mono stream
//! on both sides; of more channels, the first two (front left and right, in PulseAudio's and
//! ALSA's maps). The bytes it takes are counted exactly: they are the stream's read index, which
//! libpulse turns into the time.

use std::collections::VecDeque;

use super::tagstruct::SampleSpec;

pub const OUT_RATE: u32 = 48_000;

/// pa_sample_format_t (pulse/sample.h): the formats taken. A-law and µ-law are not.
pub mod format {
    pub const U8: u8 = 0;
    pub const S16LE: u8 = 3;
    pub const S16BE: u8 = 4;
    pub const FLOAT32LE: u8 = 5;
    pub const FLOAT32BE: u8 = 6;
    pub const S32LE: u8 = 7;
    pub const S32BE: u8 = 8;
    pub const S24LE: u8 = 9;
    pub const S24BE: u8 = 10;
    pub const S24_32LE: u8 = 11;
    pub const S24_32BE: u8 = 12;
}

/// The bytes of one sample of `format`, if it is taken.
pub fn sample_bytes(f: u8) -> Option<usize> {
    use format::*;
    match f {
        U8 => Some(1),
        S16LE | S16BE => Some(2),
        S24LE | S24BE => Some(3),
        FLOAT32LE | FLOAT32BE | S32LE | S32BE | S24_32LE | S24_32BE => Some(4),
        _ => None,
    }
}

/// Whether the server plays this spec (PulseAudio's own limits: 32 channels, 384000 Hz).
pub fn taken(s: SampleSpec) -> bool {
    sample_bytes(s.format).is_some() && (1..=32).contains(&s.channels) && (1..=384_000).contains(&s.rate)
}

/// The bytes of a frame of `s`.
pub fn frame_bytes(s: SampleSpec) -> usize {
    sample_bytes(s.format).unwrap_or(1) * s.channels as usize
}

/// One sample of `format` at the start of `b`, in 16 bits' range.
fn sample(f: u8, b: &[u8]) -> i32 {
    use format::*;
    let word = |le: bool| {
        let w = [b[0], b[1], b[2], b[3]];
        if le { u32::from_le_bytes(w) } else { u32::from_be_bytes(w) }
    };
    let float = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i32;
    match f {
        U8 => (b[0] as i32 - 128) << 8,
        S16LE => i16::from_le_bytes([b[0], b[1]]) as i32,
        S16BE => i16::from_be_bytes([b[0], b[1]]) as i32,
        FLOAT32LE => float(f32::from_bits(word(true))),
        FLOAT32BE => float(f32::from_bits(word(false))),
        S32LE => (word(true) as i32) >> 16,
        S32BE => (word(false) as i32) >> 16,
        S24LE => (i32::from_le_bytes([0, b[0], b[1], b[2]])) >> 16,
        S24BE => (i32::from_be_bytes([b[0], b[1], b[2], 0])) >> 16,
        S24_32LE => ((word(true) << 8) as i32) >> 16,
        S24_32BE => ((word(false) << 8) as i32) >> 16,
        _ => 0,
    }
}

/// One frame of `s` at the start of `b`, as stereo.
fn stereo(s: SampleSpec, b: &[u8]) -> [i32; 2] {
    let n = sample_bytes(s.format).unwrap_or(1);
    let left = sample(s.format, b);
    if s.channels == 1 { [left, left] } else { [left, sample(s.format, &b[n..])] }
}

const ONE: u64 = 1 << 32;

/// A stream's way to 48000 Hz: where it is between two frames of its own.
pub struct Resampler {
    spec: SampleSpec,
    /// How far one output frame moves in the input, and where it is between `a` and `b` (32.32).
    step: u64,
    frac: u64,
    a: [i32; 2],
    b: [i32; 2],
    primed: bool,
}

impl Resampler {
    pub fn new(spec: SampleSpec) -> Resampler {
        Resampler {
            spec,
            step: (spec.rate as u64 * ONE) / OUT_RATE as u64,
            frac: 0,
            a: [0; 2],
            b: [0; 2],
            primed: false,
        }
    }

    /// From the next frame on (a flush): nothing of before is kept.
    pub fn reset(&mut self) {
        *self = Resampler::new(self.spec);
    }

    /// The stream's rate changed (UPDATE_PLAYBACK_STREAM_SAMPLE_RATE).
    pub fn set_rate(&mut self, rate: u32) {
        self.spec.rate = rate;
        self.step = (rate as u64 * ONE) / OUT_RATE as u64;
    }

    /// The next whole frame of `queue`, taken.
    fn take(&self, queue: &mut VecDeque<u8>) -> Option<[i32; 2]> {
        let n = frame_bytes(self.spec);
        if queue.len() < n {
            return None;
        }
        let bytes: Vec<u8> = queue.drain(..n).collect();
        Some(stereo(self.spec, &bytes))
    }

    /// Up to `frames` output frames out of `queue`, added into `mix` (stereo, interleaved): how
    /// many it made, and how many bytes of the queue it took.
    pub fn pull(&mut self, queue: &mut VecDeque<u8>, mix: &mut [i64], frames: usize) -> (usize, usize) {
        let n = frame_bytes(self.spec);
        let before = queue.len();
        if !self.primed {
            // Two frames to start between; until then nothing is taken.
            if queue.len() < 2 * n {
                return (0, 0);
            }
            let (Some(a), Some(b)) = (self.take(queue), self.take(queue)) else { return (0, 0) };
            (self.a, self.b, self.primed) = (a, b, true);
        }
        let mut made = 0;
        while made < frames {
            let f = self.frac as i64;
            for c in 0..2 {
                let (a, b) = (self.a[c] as i64, self.b[c] as i64);
                mix[2 * made + c] += a + (((b - a) * f) >> 32);
            }
            made += 1;
            self.frac += self.step;
            let mut starved = false;
            while self.frac >= ONE {
                match self.take(queue) {
                    Some(next) => {
                        self.frac -= ONE;
                        self.a = self.b;
                        self.b = next;
                    }
                    None => {
                        starved = true;
                        break;
                    }
                }
            }
            if starved {
                break;
            }
        }
        (made, before - queue.len())
    }
}

/// G2: sample `v` (16 bits' range) in `format`, appended to `out`.
fn put_sample(f: u8, v: i32, out: &mut Vec<u8>) {
    use format::*;
    let v = v.clamp(-32768, 32767);
    match f {
        U8 => out.push(((v >> 8) + 128) as u8),
        S16LE => out.extend_from_slice(&(v as i16).to_le_bytes()),
        S16BE => out.extend_from_slice(&(v as i16).to_be_bytes()),
        FLOAT32LE => out.extend_from_slice(&(v as f32 / 32768.0).to_le_bytes()),
        FLOAT32BE => out.extend_from_slice(&(v as f32 / 32768.0).to_be_bytes()),
        S32LE => out.extend_from_slice(&(v << 16).to_le_bytes()),
        S32BE => out.extend_from_slice(&(v << 16).to_be_bytes()),
        S24LE => out.extend_from_slice(&(v << 8).to_le_bytes()[..3]),
        S24BE => out.extend_from_slice(&(v << 8).to_be_bytes()[1..]),
        S24_32LE => out.extend_from_slice(&(v << 8).to_le_bytes()),
        S24_32BE => out.extend_from_slice(&(v << 8).to_be_bytes()),
        _ => {}
    }
}

/// G2: what the server records (48000 Hz stereo, 16 bits' range), into a record stream's spec:
/// the other way of `Resampler`, linear interpolation between frames for another rate; mono the
/// two sides' mean; more channels, the first two and silence.
pub struct Encoder {
    spec: SampleSpec,
    /// How far one output frame moves in the input (32.32), and where it is between the first two
    /// frames waiting.
    step: u64,
    frac: u64,
    waiting: VecDeque<[i32; 2]>,
}

impl Encoder {
    pub fn new(spec: SampleSpec) -> Encoder {
        Encoder { spec, step: (OUT_RATE as u64 * ONE) / spec.rate.max(1) as u64, frac: 0, waiting: VecDeque::new() }
    }

    /// From the next frame on (a flush): nothing of before is kept.
    pub fn reset(&mut self) {
        *self = Encoder::new(self.spec);
    }

    /// `frames` recorded, encoded and appended to `out` as far as they go (the last one waits for
    /// the next to interpolate towards).
    pub fn push(&mut self, frames: &[[i16; 2]], out: &mut Vec<u8>) {
        self.waiting.extend(frames.iter().map(|f| [f[0] as i32, f[1] as i32]));
        while self.waiting.len() >= 2 {
            let (a, b) = (self.waiting[0], self.waiting[1]);
            let f = self.frac as i64;
            let at = |c: usize| (a[c] as i64 + (((b[c] - a[c]) as i64 * f) >> 32)) as i32;
            let (left, right) = (at(0), at(1));
            match self.spec.channels {
                1 => put_sample(self.spec.format, (left + right) / 2, out),
                n => {
                    put_sample(self.spec.format, left, out);
                    put_sample(self.spec.format, right, out);
                    for _ in 2..n {
                        put_sample(self.spec.format, 0, out);
                    }
                }
            }
            self.frac += self.step;
            while self.frac >= ONE && self.waiting.len() >= 2 {
                self.frac -= ONE;
                self.waiting.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(format: u8, channels: u8, rate: u32) -> SampleSpec {
        SampleSpec { format, channels, rate }
    }

    #[test]
    fn each_format_reads_as_sixteen_bits() {
        assert_eq!(sample(format::U8, &[0xff]), 127 << 8);
        assert_eq!(sample(format::S16LE, &(-1234i16).to_le_bytes()), -1234);
        assert_eq!(sample(format::S16BE, &(-1234i16).to_be_bytes()), -1234);
        assert_eq!(sample(format::FLOAT32LE, &0.5f32.to_le_bytes()), 16383);
        assert_eq!(sample(format::FLOAT32LE, &2.0f32.to_le_bytes()), 32767, "clipped");
        assert_eq!(sample(format::S32LE, &(-0x1234_0000i32).to_le_bytes()), -0x1234);
        assert_eq!(sample(format::S24LE, &[0x00, 0x34, 0xf2]), (0xf234u16 as i16) as i32);
        assert_eq!(sample(format::S24_32LE, &[0x00, 0x34, 0x12, 0x00]), 0x1234);
        assert!(!taken(spec(1, 2, 48000)), "A-law");
        assert!(!taken(spec(3, 0, 48000)));
    }

    #[test]
    fn at_48000_each_frame_is_one_frame() {
        let s = spec(format::S16LE, 2, 48000);
        let mut r = Resampler::new(s);
        let mut q: VecDeque<u8> = (0..10i16).flat_map(|i| [i * 100, -i * 100]).flat_map(i16::to_le_bytes).collect();
        let mut mix = vec![0i64; 2 * 16];
        let (made, took) = r.pull(&mut q, &mut mix, 16);
        // Two frames prime it; then each output takes one: 9 made from 10 frames (the last stays as `b`).
        assert_eq!((made, took), (9, 40));
        assert_eq!(&mix[..6], &[0, 0, 100, -100, 200, -200]);
    }

    #[test]
    fn what_is_recorded_reads_back_in_each_format() {
        for f in [
            format::U8,
            format::S16LE,
            format::S16BE,
            format::FLOAT32LE,
            format::S32LE,
            format::S24LE,
            format::S24_32BE,
        ] {
            for v in [0i32, 1234, -1234, 32767, -32768] {
                let mut out = Vec::new();
                put_sample(f, v, &mut out);
                assert_eq!(out.len(), sample_bytes(f).unwrap());
                let back = sample(f, &out);
                let tolerance = match f {
                    format::U8 => 256,
                    format::FLOAT32LE => 2, // 32768 one way, 32767 the other
                    _ => 1,
                };
                assert!((back - v).abs() < tolerance, "format {f}: {v} came back as {back}");
            }
        }
    }

    #[test]
    fn recording_at_24000_mono_takes_every_other_frame_averaged() {
        let mut e = Encoder::new(spec(format::S16LE, 1, 24000));
        let frames: Vec<[i16; 2]> = (0..9).map(|i| [i * 100, i * 300]).collect();
        let mut out = Vec::new();
        e.push(&frames, &mut out);
        let got: Vec<i16> = out.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        assert_eq!(got, [0, 400, 800, 1200]);
    }

    #[test]
    fn mono_at_24000_is_twice_as_many_frames_on_both_sides() {
        let s = spec(format::S16LE, 1, 24000);
        let mut r = Resampler::new(s);
        let mut q: VecDeque<u8> = [0i16, 1000, 2000, 3000].iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut mix = vec![0i64; 2 * 8];
        let (made, _) = r.pull(&mut q, &mut mix, 8);
        assert_eq!(made, 6);
        assert_eq!(&mix[..12], &[0, 0, 500, 500, 1000, 1000, 1500, 1500, 2000, 2000, 2500, 2500]);
    }
}
