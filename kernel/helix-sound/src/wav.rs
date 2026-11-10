//! WAV files of PCM samples (RIFF, WAVE, a "fmt " chunk of format 1 and a "data" chunk).

/// A WAV's samples and what they are.
pub struct Wav {
    pub rate: u32,
    pub channels: u16,
    pub bits: u16,
    pub data: Vec<u8>,
}

/// Reads a WAV of PCM samples; why not, if it is not one.
pub fn read(bytes: &[u8]) -> Result<Wav, &'static str> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file (RIFF, WAVE)");
    }
    let mut at = 12;
    let mut format = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &bytes[at + 8..(at + 8 + len).min(bytes.len())];
        if id == b"fmt " && body.len() >= 16 {
            let u16_at = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
            if u16_at(0) != 1 {
                return Err("not PCM samples (format 1)");
            }
            format = Some((u32::from_le_bytes(body[4..8].try_into().unwrap()), u16_at(2), u16_at(14)));
        } else if id == b"data" {
            let (rate, channels, bits) = format.ok_or("its data before its format")?;
            return Ok(Wav { rate, channels, bits, data: body.to_vec() });
        }
        at += 8 + len + len % 2;
    }
    Err("no data chunk")
}

/// A WAV of 16-bit samples, `channels` interleaved.
pub fn write(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&channels.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
    w.extend_from_slice(&(channels * 2).to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}
