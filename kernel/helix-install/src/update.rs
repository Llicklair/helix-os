//! Hito N19 (docs/nucleo.md): an update, as it comes on its disk, and what helix-update does with
//! it: checked whole before a byte is written, then written into the slot not in use, read back,
//! and only then the slots' state says so (slots.rs, in the kernel). No network (R9): it comes on a
//! disk, made by `helix-install --make-update`.
//!
//! The disk: its first HEADER bytes, text, ended by zeros:
//!
//! ```text
//! helix-update 1
//! release 2
//! kernel 4096 3998904 <sha256>
//! image 4005888 738713600 <sha256>
//! ```
//!
//! and each piece at its offset (a multiple of 4096): the kernel (its seal is the image's), and the
//! sealed system's image.

use crate::Fail;
use crate::install::{CHUNK, Disk};
use crate::sha256::Sha256;

pub const MAGIC: &str = "helix-update 1";
pub const HEADER: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Piece {
    pub offset: u64,
    pub bytes: u64,
    pub sha256: [u8; 32],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Header {
    pub release: u64,
    pub kernel: Piece,
    pub image: Piece,
}

impl Header {
    /// The header of an update of `release` with a kernel and an image of these lengths and
    /// SHA-256s: the kernel right after the header, the image after it, each at a multiple of 4096.
    pub fn new(release: u64, kernel: (u64, [u8; 32]), image: (u64, [u8; 32])) -> Header {
        let kernel = Piece { offset: HEADER as u64, bytes: kernel.0, sha256: kernel.1 };
        let at = (kernel.offset + kernel.bytes).div_ceil(4096) * 4096;
        Header { release, kernel, image: Piece { offset: at, bytes: image.0, sha256: image.1 } }
    }

    pub fn encode(&self) -> Vec<u8> {
        let piece = |name: &str, p: &Piece| format!("{name} {} {} {}\n", p.offset, p.bytes, crate::hex(&p.sha256));
        let text = format!(
            "{MAGIC}\nrelease {}\n{}{}",
            self.release,
            piece("kernel", &self.kernel),
            piece("image", &self.image)
        );
        let mut out = text.into_bytes();
        out.resize(HEADER, 0);
        out
    }

    pub fn decode(b: &[u8]) -> Result<Header, Fail> {
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len()).min(HEADER);
        let text = core::str::from_utf8(&b[..end]).map_err(|_| "the update's header is not text")?;
        let mut lines = text.lines();
        if lines.next() != Some(MAGIC) {
            return Err("not an update of Hélix (its first line)".into());
        }
        let (mut release, mut kernel, mut image) = (None, None, None);
        for line in lines {
            let w: Vec<&str> = line.split_whitespace().collect();
            match w.as_slice() {
                ["release", r] => release = r.parse().ok(),
                [name @ ("kernel" | "image"), offset, bytes, sha] => {
                    let piece = Piece {
                        offset: offset.parse().map_err(|_| "a piece's offset")?,
                        bytes: bytes.parse().map_err(|_| "a piece's length")?,
                        sha256: unhex(sha).ok_or("a piece's SHA-256")?,
                    };
                    if *name == "kernel" { kernel = Some(piece) } else { image = Some(piece) }
                }
                _ => return Err(format!("the update's header has a line it should not: {line:?}")),
            }
        }
        match (release, kernel, image) {
            (Some(release), Some(kernel), Some(image))
                if kernel.offset % 4096 == 0 && image.offset % 4096 == 0 && release > 0 =>
            {
                Ok(Header { release, kernel, image })
            }
            _ => Err("the update's header lacks its release, its kernel or its image".into()),
        }
    }
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// The running system, as /dev/helix/slots says it: its release, the slot not in use, and the room
/// that slot and its kernel have.
#[derive(Clone, Copy, Debug)]
pub struct Running {
    pub release: u64,
    pub into: char,
    pub slot_bytes: u64,
    pub kernel_room: u64,
}

/// Where the update goes (on Hélix: /dev/helix/slot, /dev/helix/slot-kernel, /dev/helix/slots).
pub trait Slot {
    fn write_image(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail>;
    fn read_image(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail>;
    fn write_kernel(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail>;
    fn flush(&mut self) -> Result<(), Fail>;
    /// The slots' state: this release, with a kernel this long, written into the slot not in use.
    fn written(&mut self, release: u64, kernel_bytes: u64) -> Result<(), Fail>;
}

/// Reads `len` bytes of `disk` at `offset`, a CHUNK at a time, each into `each`.
fn stream(
    disk: &mut dyn Disk,
    offset: u64,
    len: u64,
    each: &mut dyn FnMut(u64, &[u8]) -> Result<(), Fail>,
) -> Result<(), Fail> {
    let mut buffer = vec![0u8; CHUNK];
    let mut done = 0u64;
    while done < len {
        let n = (len - done).min(CHUNK as u64) as usize;
        let whole = n.div_ceil(512) * 512;
        disk.read_at(offset + done, &mut buffer[..whole])?;
        each(done, &buffer[..n])?;
        done += n as u64;
    }
    Ok(())
}

/// The update on `disk`, onto `slot`, for a system that runs `running`: checked whole first (the
/// release newer, each piece's room and SHA-256), and nothing written if anything is not so; then
/// the image and the kernel written, the image read back, and the state told. Each step said.
pub fn apply(
    disk: &mut dyn Disk,
    running: &Running,
    slot: &mut dyn Slot,
    say: &mut dyn FnMut(&str),
) -> Result<u64, Fail> {
    let mut head = vec![0u8; HEADER];
    disk.read_at(0, &mut head)?;
    let h = Header::decode(&head)?;
    if h.release <= running.release {
        return Err(format!(
            "refused: version {} is not newer than {}, which runs: nothing written",
            h.release, running.release
        ));
    }
    if h.kernel.bytes == 0 || h.kernel.bytes > running.kernel_room {
        return Err(format!("refused: its kernel ({} bytes) does not fit its room: nothing written", h.kernel.bytes));
    }
    if h.image.bytes == 0 || h.image.bytes % 4096 != 0 || h.image.bytes > running.slot_bytes {
        return Err(format!(
            "refused: its image ({} bytes) does not fit slot {}: nothing written",
            h.image.bytes, running.into
        ));
    }
    // The kernel, whole, and the image, whole: their SHA-256s, before anything is written.
    let mut kernel = Vec::with_capacity(h.kernel.bytes as usize);
    stream(disk, h.kernel.offset, h.kernel.bytes, &mut |_, b| {
        kernel.extend_from_slice(b);
        Ok(())
    })?;
    if crate::sha256::hash(&kernel) != h.kernel.sha256 {
        return Err("refused: the kernel does not match its SHA-256: nothing written".into());
    }
    let mut sha = Sha256::new();
    stream(disk, h.image.offset, h.image.bytes, &mut |_, b| {
        sha.update(b);
        Ok(())
    })?;
    if sha.finish() != h.image.sha256 {
        return Err("refused: the image does not match its SHA-256: nothing written".into());
    }
    say(&format!("helix-update: version {} checked; writing it into slot {}", h.release, running.into));
    // Written: the image, then the kernel (to a whole sector), flushed.
    stream(disk, h.image.offset, h.image.bytes, &mut |at, b| slot.write_image(at, b))?;
    kernel.resize(kernel.len().div_ceil(512) * 512, 0);
    for (i, chunk) in kernel.chunks(CHUNK).enumerate() {
        slot.write_kernel((i * CHUNK) as u64, chunk)?;
    }
    slot.flush()?;
    // Read back: what the slot has is the image.
    let mut again = Sha256::new();
    let mut buffer = vec![0u8; CHUNK];
    let mut done = 0u64;
    while done < h.image.bytes {
        let n = (h.image.bytes - done).min(CHUNK as u64) as usize;
        slot.read_image(done, &mut buffer[..n])?;
        again.update(&buffer[..n]);
        done += n as u64;
    }
    if again.finish() != h.image.sha256 {
        return Err(format!("slot {}, read back, is not the image written: the state is not changed", running.into));
    }
    slot.written(h.release, h.kernel.bytes)?;
    say(&format!(
        "helix-update: version {} written into slot {}, with 3 tries; the slot that runs is untouched",
        h.release, running.into
    ));
    Ok(h.release)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::tests_support::Memory;
    use crate::sha256::hash;

    struct Into {
        image: Vec<u8>,
        kernel: Vec<u8>,
        written: Option<(u64, u64)>,
        writes: usize,
    }

    impl Slot for Into {
        fn write_image(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
            self.writes += 1;
            self.image[offset as usize..offset as usize + data.len()].copy_from_slice(data);
            Ok(())
        }
        fn read_image(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail> {
            out.copy_from_slice(&self.image[offset as usize..offset as usize + out.len()]);
            Ok(())
        }
        fn write_kernel(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
            self.writes += 1;
            self.kernel[offset as usize..offset as usize + data.len()].copy_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), Fail> {
            Ok(())
        }
        fn written(&mut self, release: u64, kernel_bytes: u64) -> Result<(), Fail> {
            self.written = Some((release, kernel_bytes));
            Ok(())
        }
    }

    /// An update disk of `release`, its kernel and image as given (the header says theirs).
    fn update(release: u64, kernel: &[u8], image: &[u8]) -> Memory {
        let h = Header::new(release, (kernel.len() as u64, hash(kernel)), (image.len() as u64, hash(image)));
        let mut disk = h.encode();
        disk.resize(h.kernel.offset as usize, 0);
        disk.extend_from_slice(kernel);
        disk.resize(h.image.offset as usize, 0);
        disk.extend_from_slice(image);
        disk.resize(disk.len().div_ceil(512) * 512, 0);
        Memory(disk)
    }

    fn running() -> Running {
        Running { release: 1, into: 'B', slot_bytes: 1 << 20, kernel_room: 1 << 16 }
    }

    fn slot() -> Into {
        Into { image: vec![0; 1 << 20], kernel: vec![0; 1 << 16], written: None, writes: 0 }
    }

    #[test]
    fn a_newer_version_goes_into_the_other_slot() {
        let (kernel, image) = (b"\x7fELF kernel 2".to_vec(), vec![0x42u8; 3 * 4096]);
        let mut s = slot();
        let got = apply(&mut update(2, &kernel, &image), &running(), &mut s, &mut |_| {}).unwrap();
        assert_eq!(got, 2);
        assert_eq!(&s.image[..image.len()], &image[..]);
        assert_eq!(&s.kernel[..kernel.len()], &kernel[..]);
        assert_eq!(s.written, Some((2, kernel.len() as u64)));
    }

    #[test]
    fn what_does_not_check_writes_nothing() {
        let (kernel, image) = (b"\x7fELF kernel 3".to_vec(), vec![0x43u8; 2 * 4096]);
        // A byte of the kernel changed after its SHA-256 was taken.
        let mut changed = update(3, &kernel, &image);
        changed.0[HEADER] ^= 1;
        let mut s = slot();
        let e = apply(&mut changed, &running(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("kernel does not match"), "{e}");
        assert_eq!((s.writes, s.written), (0, None));
        // A byte of the image.
        let mut changed = update(3, &kernel, &image);
        let at = Header::decode(&changed.0[..HEADER]).unwrap().image.offset as usize;
        changed.0[at + 100] ^= 1;
        let e = apply(&mut changed, &running(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("image does not match"), "{e}");
        assert_eq!((s.writes, s.written), (0, None));
        // Not newer than what runs.
        let mut old = update(1, &kernel, &image);
        let e = apply(&mut old, &running(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("not newer"), "{e}");
        assert_eq!((s.writes, s.written), (0, None));
        // Not an update at all.
        let e = apply(&mut Memory(vec![0; 8192]), &running(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("not an update"), "{e}");
    }

    #[test]
    fn the_header_reads_back() {
        let h = Header::new(7, (100, [1; 32]), (8192, [2; 32]));
        assert_eq!(h.image.offset, 8192);
        assert_eq!(Header::decode(&h.encode()), Ok(h));
    }
}
