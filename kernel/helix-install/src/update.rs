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
//!
//! Hito N20: a last line, `signature <hex>`, signs the header's bytes before it with the person's
//! update key (PKCS #1 v1.5, SHA-256; `helix-install --make-update --sign`, with openssl). A system
//! with that key on its sealed disk (/etc/helix/keys/update.pem) takes no update without it, and
//! checks it before anything else; and with db's certificate (/etc/helix/keys/db.crt), no update
//! whose kernel that key did not sign: the loader would not start it (helix-sign's signed kernel).

use helix_sign::{PublicKey, der, pem};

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

/// N20: the header's signature, and the header's bytes it is over (all those before its line).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Signature {
    pub bytes: Vec<u8>,
    pub over: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Header {
    pub release: u64,
    pub kernel: Piece,
    pub image: Piece,
    pub signature: Option<Signature>,
}

impl Header {
    /// The header of an update of `release` with a kernel and an image of these lengths and
    /// SHA-256s: the kernel right after the header, the image after it, each at a multiple of 4096.
    pub fn new(release: u64, kernel: (u64, [u8; 32]), image: (u64, [u8; 32])) -> Header {
        let kernel = Piece { offset: HEADER as u64, bytes: kernel.0, sha256: kernel.1 };
        let at = (kernel.offset + kernel.bytes).div_ceil(4096) * 4096;
        Header { release, kernel, image: Piece { offset: at, bytes: image.0, sha256: image.1 }, signature: None }
    }

    /// The header's text without its signature: what the update key signs.
    pub fn text(&self) -> String {
        let piece = |name: &str, p: &Piece| format!("{name} {} {} {}\n", p.offset, p.bytes, crate::hex(&p.sha256));
        format!("{MAGIC}\nrelease {}\n{}{}", self.release, piece("kernel", &self.kernel), piece("image", &self.image))
    }

    /// N20: the header with `signature`, the update key's over `text()`.
    pub fn signed(mut self, signature: Vec<u8>) -> Header {
        self.signature = Some(Signature { bytes: signature, over: self.text().into_bytes() });
        self
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut text = self.text();
        if let Some(s) = &self.signature {
            text += &format!("signature {}\n", crate::hex(&s.bytes));
        }
        let mut out = text.into_bytes();
        assert!(out.len() < HEADER, "an update's header fits in {HEADER} bytes");
        out.resize(HEADER, 0);
        out
    }

    pub fn decode(b: &[u8]) -> Result<Header, Fail> {
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len()).min(HEADER);
        let text = core::str::from_utf8(&b[..end]).map_err(|_| "the update's header is not text")?;
        let mut lines = text.split_inclusive('\n');
        if lines.next() != Some(&format!("{MAGIC}\n")) {
            return Err("not an update of Hélix (its first line)".into());
        }
        let (mut release, mut kernel, mut image, mut signature) = (None, None, None, None);
        // Where the line read starts: a signature is over the bytes before its line.
        let mut at = MAGIC.len() + 1;
        for line in lines {
            if signature.is_some() {
                return Err("the update's header goes on after its signature".into());
            }
            let w: Vec<&str> = line.split_whitespace().collect();
            match w.as_slice() {
                ["release", r] => release = r.parse().ok(),
                [name @ ("kernel" | "image"), offset, bytes, sha] => {
                    let piece = Piece {
                        offset: offset.parse().map_err(|_| "a piece's offset")?,
                        bytes: bytes.parse().map_err(|_| "a piece's length")?,
                        sha256: unhex(sha).and_then(|b| b.try_into().ok()).ok_or("a piece's SHA-256")?,
                    };
                    if *name == "kernel" { kernel = Some(piece) } else { image = Some(piece) }
                }
                ["signature", hex] => {
                    let bytes = unhex(hex).ok_or("the update's signature is not hexadecimal")?;
                    signature = Some(Signature { bytes, over: text.as_bytes()[..at].to_vec() });
                }
                _ => return Err(format!("the update's header has a line it should not: {line:?}")),
            }
            at += line.len();
        }
        match (release, kernel, image) {
            (Some(release), Some(kernel), Some(image))
                if kernel.offset % 4096 == 0 && image.offset % 4096 == 0 && release > 0 =>
            {
                Ok(Header { release, kernel, image, signature })
            }
            _ => Err("the update's header lacks its release, its kernel or its image".into()),
        }
    }
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// N20: what a system trusts an update by, from its sealed disk (/etc/helix/keys): the person's
/// update key, which signs updates' headers, and the keys of db's certificates, which sign the
/// kernels the loader starts. A system built without them has none: its updates are checked by
/// their SHA-256s only, as in N19.
#[derive(Clone, Default, Debug)]
pub struct Keys {
    pub update: Option<PublicKey>,
    pub boot: Vec<PublicKey>,
}

impl Keys {
    /// From the files as openssl wrote them: the update key (PEM, PUBLIC KEY) and db's certificates
    /// (PEM, CERTIFICATE, one or more). A file there that does not read is a failure, not "no key".
    pub fn from_pem(update: Option<&[u8]>, db: Option<&[u8]>) -> Result<Keys, Fail> {
        let mut buffer = vec![0u8; 16 << 10];
        let update = match update {
            None => None,
            Some(text) => Some(
                pem::decode(text, b"PUBLIC KEY", &mut buffer)
                    .and_then(der::key_from_spki)
                    .ok_or("the system's update key is not an RSA public key helix-update reads")?,
            ),
        };
        let mut boot = Vec::new();
        let mut rest = db.unwrap_or_default();
        while let Some(at) = find(rest, b"-----BEGIN CERTIFICATE-----") {
            rest = &rest[at..];
            let key = pem::decode(rest, b"CERTIFICATE", &mut buffer)
                .and_then(der::key_from_certificate)
                .ok_or("a certificate of db's on the system is not one helix-update reads")?;
            boot.push(key);
            rest = &rest[1..];
        }
        if db.is_some() && boot.is_empty() {
            return Err("the system's db certificate has no certificate in it".into());
        }
        Ok(Keys { update, boot })
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// N20: whether the header is signed as `keys` ask (nothing, without an update key): what to say
/// if so, why it is refused if not.
pub fn check_signature(h: &Header, keys: &Keys) -> Result<&'static str, Fail> {
    match (&keys.update, &h.signature) {
        (None, _) => Ok("helix-update: this system has no update key: the update is checked by its SHA-256s only"),
        (Some(_), None) => Err("refused: the update is not signed: nothing written".into()),
        (Some(key), Some(s)) if key.verify(&crate::sha256::hash(&s.over), &s.bytes) => {
            Ok("helix-update: the update is signed with this system's update key")
        }
        (Some(_), Some(_)) => {
            Err("refused: the update's signature is not of this system's update key: nothing written".into())
        }
    }
}

/// N20: whether `kernel` is a signed kernel (helix-sign) whose signature is of one of `keys`.
pub fn kernel_signed(kernel: &[u8], keys: &[PublicKey]) -> bool {
    helix_sign::kernel::split(kernel).is_some_and(|(elf, signature)| {
        let digest = crate::sha256::hash(elf);
        keys.iter().any(|key| key.verify(&digest, signature))
    })
}

/// The running system, as /dev/helix/slots says it: its release, the slot not in use, and the room
/// that slot and its kernel have.
#[derive(Clone, Copy, Debug)]
pub struct Running {
    pub release: u64,
    pub into: char,
    pub slot_bytes: u64,
    pub kernel_room: u64,
    /// N21: the rescue's: the update may be `release` itself (the newest on the disk), not only newer.
    pub at_least: bool,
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
    keys: &Keys,
    slot: &mut dyn Slot,
    say: &mut dyn FnMut(&str),
) -> Result<u64, Fail> {
    let mut head = vec![0u8; HEADER];
    disk.read_at(0, &mut head)?;
    let h = Header::decode(&head)?;
    // N20: whose it is, before anything else it says is believed.
    say(check_signature(&h, keys)?);
    if h.release < running.release || (h.release == running.release && !running.at_least) {
        return Err(if running.at_least {
            format!(
                "refused: version {} is older than {}, the newest on this disk: nothing written",
                h.release, running.release
            )
        } else {
            format!("refused: version {} is not newer than {}, which runs: nothing written", h.release, running.release)
        });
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
    if !keys.boot.is_empty() && !kernel_signed(&kernel, &keys.boot) {
        return Err(
            "refused: its kernel is not signed with the key of db's certificate, and the loader would not start it: nothing written"
                .into(),
        );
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
        Running { release: 1, into: 'B', slot_bytes: 1 << 20, kernel_room: 1 << 16, at_least: false }
    }

    fn slot() -> Into {
        Into { image: vec![0; 1 << 20], kernel: vec![0; 1 << 16], written: None, writes: 0 }
    }

    #[test]
    fn a_newer_version_goes_into_the_other_slot() {
        let (kernel, image) = (b"\x7fELF kernel 2".to_vec(), vec![0x42u8; 3 * 4096]);
        let mut s = slot();
        let got = apply(&mut update(2, &kernel, &image), &running(), &Keys::default(), &mut s, &mut |_| {}).unwrap();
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
        let e = apply(&mut changed, &running(), &Keys::default(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("kernel does not match"), "{e}");
        assert_eq!((s.writes, s.written), (0, None));
        // A byte of the image.
        let mut changed = update(3, &kernel, &image);
        let at = Header::decode(&changed.0[..HEADER]).unwrap().image.offset as usize;
        changed.0[at + 100] ^= 1;
        let e = apply(&mut changed, &running(), &Keys::default(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("image does not match"), "{e}");
        assert_eq!((s.writes, s.written), (0, None));
        // Not newer than what runs.
        let mut old = update(1, &kernel, &image);
        let e = apply(&mut old, &running(), &Keys::default(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("not newer"), "{e}");
        assert_eq!((s.writes, s.written), (0, None));
        // Not an update at all.
        let e = apply(&mut Memory(vec![0; 8192]), &running(), &Keys::default(), &mut s, &mut |_| {}).unwrap_err();
        assert!(e.contains("not an update"), "{e}");
    }

    #[test]
    fn the_header_reads_back() {
        let h = Header::new(7, (100, [1; 32]), (8192, [2; 32]));
        assert_eq!(h.image.offset, 8192);
        assert_eq!(Header::decode(&h.encode()), Ok(h.clone()));
        // N20: signed, the signature is its last line, over the text before it.
        let signed = h.signed(vec![0xab; 384]);
        let back = Header::decode(&signed.encode()).unwrap();
        assert_eq!(back, signed);
        assert_eq!(back.signature.unwrap().over, signed.text().into_bytes());
        let mut after = signed.encode();
        let end = after.iter().position(|&c| c == 0).unwrap();
        after[end..end + 10].copy_from_slice(b"release 8\n");
        assert!(Header::decode(&after).unwrap_err().contains("after its signature"));
    }

    // N20: signed updates. The key of the tests (helix-sign's rsa::testing) plays the person's update
    // key and db's; testdata/update.pem of helix-sign, someone else's.

    use helix_sign::rsa::testing;

    const SOMEONE_ELSES: &[u8] = include_bytes!("../../helix-sign/testdata/update.pem");

    fn signed_kernel(elf: &[u8]) -> Vec<u8> {
        let signature = testing::sign(&hash(elf));
        let mut out = elf.to_vec();
        out.extend_from_slice(&signature);
        out.extend_from_slice(&helix_sign::kernel::footer(elf.len(), signature.len()));
        out
    }

    /// An update as `update` makes it, its header signed with the key of the tests.
    fn signed_update(release: u64, kernel: &[u8], image: &[u8]) -> Memory {
        let mut disk = update(release, kernel, image);
        let h = Header::decode(&disk.0[..HEADER]).unwrap();
        let signature = testing::sign(&hash(h.text().as_bytes())).to_vec();
        disk.0[..HEADER].copy_from_slice(&h.signed(signature).encode());
        disk
    }

    fn keys() -> Keys {
        Keys { update: Some(testing::key()), boot: vec![testing::key()] }
    }

    #[test]
    fn a_signed_update_with_a_signed_kernel_goes_in() {
        let (kernel, image) = (signed_kernel(b"\x7fELF kernel 2"), vec![0x42u8; 3 * 4096]);
        let mut s = slot();
        let mut said = Vec::new();
        let got = apply(&mut signed_update(2, &kernel, &image), &running(), &keys(), &mut s, &mut |l| {
            said.push(l.to_string())
        });
        assert_eq!(got, Ok(2));
        assert_eq!(s.written, Some((2, kernel.len() as u64)));
        assert!(said[0].contains("signed with this system's update key"), "{said:?}");
    }

    #[test]
    fn what_the_person_did_not_sign_writes_nothing() {
        let (kernel, image) = (signed_kernel(b"\x7fELF kernel 3"), vec![0x43u8; 2 * 4096]);
        let refused = |disk: &mut Memory, keys: &Keys| {
            let mut s = slot();
            let e = apply(disk, &running(), keys, &mut s, &mut |_| {}).unwrap_err();
            assert_eq!((s.writes, s.written), (0, None), "{e}");
            e
        };
        // Not signed.
        assert!(refused(&mut update(3, &kernel, &image), &keys()).contains("not signed"));
        // Signed with someone else's key.
        let theirs = Keys::from_pem(Some(SOMEONE_ELSES), None).unwrap();
        let other = Keys { update: theirs.update, boot: vec![testing::key()] };
        assert!(refused(&mut signed_update(3, &kernel, &image), &other).contains("not of this system's update key"));
        // The header changed after signing it: another version, as if it were newer.
        let mut changed = signed_update(3, &kernel, &image);
        let at = changed.0.windows(9).position(|w| w == b"release 3").unwrap();
        changed.0[at + 8] = b'9';
        assert!(refused(&mut changed, &keys()).contains("not of this system's update key"));
        // Well signed, but its kernel is not signed with db's key: the loader would not start it.
        let bare = b"\x7fELF kernel 3, not signed".to_vec();
        assert!(refused(&mut signed_update(3, &bare, &image), &keys()).contains("not signed with the key of db"));
        let mut theirs_kernel = signed_kernel(b"\x7fELF kernel 3");
        let n = theirs_kernel.len();
        theirs_kernel[n - helix_sign::kernel::FOOTER - 1] ^= 1; // its signature, a bit changed
        assert!(
            refused(&mut signed_update(3, &theirs_kernel, &image), &keys()).contains("not signed with the key of db")
        );
    }

    #[test]
    fn the_keys_read_as_openssl_writes_them() {
        let keys = Keys::from_pem(Some(SOMEONE_ELSES), None).unwrap();
        assert_eq!(keys.update.map(|k| k.bits()), Some(3072));
        assert!(keys.boot.is_empty());
        assert!(Keys::from_pem(Some(b"not a key"), None).is_err());
        assert!(Keys::from_pem(None, Some(b"no certificate")).is_err());
        let db = include_bytes!("../../helix-sign/testdata/db.crt");
        let mut two = db.to_vec();
        two.extend_from_slice(db);
        assert_eq!(Keys::from_pem(None, Some(&two)).unwrap().boot.len(), 2);
    }
}
