//! W1 (docs/ampliacion.md): PulseAudio's native protocol, in helix-sound, for the programs that
//! play through libpulse: Wine's winepulse.drv (the only sound driver Ubuntu's Wine 9.0 has besides
//! ALSA's), and any other. The same socket as helix_sound's own protocol: a connection that does not
//! start with "HSND" or "HVOL" speaks this one (`is_pulse`). Written from PulseAudio 16.1's sources,
//! the server's side of what libpulse 16.1 asks; libpulse itself is Ubuntu's, untouched.
//! - `tagstruct`: the values a packet carries;
//! - `frame`: the frames on the socket (packets, and blocks of audio);
//! - `convert`: a stream's samples into what the server mixes;
//! - `connection`: a client, its requests and its streams.

pub mod connection;
pub mod convert;
pub mod frame;
pub mod tagstruct;

/// Whether a connection's first four bytes are PulseAudio's (a frame's length, big-endian; no frame
/// is as long as "HSND" or "HVOL" would make it).
pub fn is_pulse(first: &[u8; 4]) -> bool {
    first != crate::MAGIC && first != crate::volume::VOLUME_MAGIC
}
