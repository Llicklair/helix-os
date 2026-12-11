//! PulseAudio's pstream frames (pulsecore/pstream.c, 16.1): a descriptor of five u32s, big-endian
//! (the length of what follows, the channel, an offset's high and low halves, flags), then its
//! bytes. Channel u32::MAX is a packet (a tagstruct); any other is a memory block of audio for that
//! stream, its seek mode in the flags' low byte. Shared memory (SHM flags) is never offered here,
//! so a block always comes in the frame itself.

pub const DESCRIPTOR: usize = 20;
/// The largest frame taken (pstream.c's FRAME_SIZE_MAX_ALLOW).
pub const MAX_FRAME: usize = 16 << 20;
const PACKET: u32 = u32::MAX;
const SHM_MASK: u32 = 0xff00_0000;

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Packet(Vec<u8>),
    Block { channel: u32, offset: i64, seek: u8, data: Vec<u8> },
}

/// Frames out of a byte stream, as they come.
#[derive(Default)]
pub struct Framer {
    buffer: Vec<u8>,
}

impl Framer {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole frame; Err if what came is not a frame this server takes (the connection
    /// goes).
    pub fn next_frame(&mut self) -> Result<Option<Frame>, &'static str> {
        if self.buffer.len() < DESCRIPTOR {
            return Ok(None);
        }
        let word = |i: usize| u32::from_be_bytes(self.buffer[i * 4..i * 4 + 4].try_into().unwrap());
        let (length, channel, hi, lo, flags) = (word(0) as usize, word(1), word(2), word(3), word(4));
        if length > MAX_FRAME {
            return Err("a frame larger than 16 MiB");
        }
        if flags & SHM_MASK != 0 {
            return Err("a block in shared memory, which this server never offered");
        }
        if self.buffer.len() < DESCRIPTOR + length {
            return Ok(None);
        }
        let data = self.buffer[DESCRIPTOR..DESCRIPTOR + length].to_vec();
        self.buffer.drain(..DESCRIPTOR + length);
        Ok(Some(if channel == PACKET {
            Frame::Packet(data)
        } else {
            Frame::Block { channel, offset: ((hi as u64) << 32 | lo as u64) as i64, seek: flags as u8, data }
        }))
    }
}

/// A packet, framed.
pub fn packet(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DESCRIPTOR + payload.len());
    for w in [payload.len() as u32, PACKET, 0, 0, 0] {
        out.extend_from_slice(&w.to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_and_blocks_come_whole() {
        let mut f = Framer::default();
        let p = packet(b"hello");
        f.push(&p[..7]);
        assert_eq!(f.next_frame(), Ok(None));
        f.push(&p[7..]);
        let mut block = Vec::new();
        for w in [4u32, 3, 0, 0, 0] {
            block.extend_from_slice(&w.to_be_bytes());
        }
        block.extend_from_slice(&[1, 2, 3, 4]);
        f.push(&block);
        assert_eq!(f.next_frame(), Ok(Some(Frame::Packet(b"hello".to_vec()))));
        assert_eq!(f.next_frame(), Ok(Some(Frame::Block { channel: 3, offset: 0, seek: 0, data: vec![1, 2, 3, 4] })));
        assert_eq!(f.next_frame(), Ok(None));
        let mut shm = [0u8; 20];
        shm[16] = 0x80;
        f.push(&shm);
        assert!(f.next_frame().is_err());
    }
}
