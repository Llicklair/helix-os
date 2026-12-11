//! Hélix's sound (docs/ampliacion.md, D4): what the sound server (helix-sound) and its clients
//! (helix-play) share. The server listens at SOCKET. A client sends a header, then its samples,
//! then shuts its writing down:
//!
//! ```text
//! client → server   "HSND", rate (u32), channels (u16), bits (u16), 0 (u32): 16 bytes
//! server → client   0, or a Linux error number, negative (i32): EINVAL for what it does not play
//! client → server   the samples: 16 bits, little-endian, interleaved
//! server → client   the frames it took (u32), once all of them are written to the device
//! ```
//!
//! S2: a client that starts with "HVOL" instead asks for the volume or changes it (`volume`).

pub mod alsa;
/// W1: PulseAudio's native protocol, on the same socket.
pub mod pulse;
pub mod volume;
pub mod wav;

pub const SOCKET: &str = "/tmp/helix/sound.sock";
pub const MAGIC: &[u8; 4] = b"HSND";
pub const HEADER: usize = 16;
/// What the server plays: 48000 Hz, 16 bits, stereo.
pub const RATE: u32 = 48_000;
pub const BITS: u16 = 16;
pub const CHANNELS: u16 = 2;

pub fn header(rate: u32, channels: u16, bits: u16) -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    h[..4].copy_from_slice(MAGIC);
    h[4..8].copy_from_slice(&rate.to_le_bytes());
    h[8..10].copy_from_slice(&channels.to_le_bytes());
    h[10..12].copy_from_slice(&bits.to_le_bytes());
    h
}

/// (rate, channels, bits) of a header.
pub fn read_header(h: &[u8]) -> Option<(u32, u16, u16)> {
    if h.len() < HEADER || &h[..4] != MAGIC {
        return None;
    }
    Some((
        u32::from_le_bytes(h[4..8].try_into().unwrap()),
        u16::from_le_bytes([h[8], h[9]]),
        u16::from_le_bytes([h[10], h[11]]),
    ))
}
