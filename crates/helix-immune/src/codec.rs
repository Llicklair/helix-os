//! What was learned, as bytes: a profile and its thresholds, to keep on a disk and read back
//! (docs/nucleo.md, N14.3). The kernel builds the engine without `serde`, so this format is the
//! engine's own, and the same on the host and in the kernel.
//!
//! Little-endian throughout:
//!
//! ```text
//! "HXIM" version:u8 abi:u8 order:u8 min_experience:u64
//! score:[f32; 4] evidence:[u32; 4]
//! general:Model
//! programs:u32 { name:Str Model }*
//! lineages:u32 { parent:Str child:Str }*
//! check:u64                                 FNV-1a 64 of every byte before it
//!
//! Model = order:u8 total:u64 vocabulary:u32 traces:u64
//!         grams:u32 { key:u64 count:u32 }*  contexts:u32 { key:u64 seen:u32 distinct:u32 }*
//! Str   = length:u16 UTF-8
//! ```
//!
//! Reading checks everything before it trusts it: the magic, the version, the check, and that
//! every count fits in the bytes that are left, so a broken file never asks for more memory than
//! its own size.

use alloc::string::String;
use alloc::vec::Vec;

use crate::profile::{MAX_ORDER, Model, Profile};
use crate::response::Thresholds;
use crate::syscalls::Abi;

const MAGIC: &[u8; 4] = b"HXIM";
const VERSION: u8 = 1;

/// Why the bytes are not a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not this format, or another version of it.
    NotAProfile,
    /// The check does not match: cut short or changed.
    Damaged,
    /// The check matches but something inside is impossible (an order, an ABI, a name).
    Invalid,
}

/// The profile and its thresholds, as bytes.
pub fn encode(profile: &Profile, thresholds: &Thresholds) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.bytes(MAGIC);
    w.u8(VERSION);
    w.u8(match profile.abi {
        Abi::X86_64 => 0,
        Abi::I386 => 1,
        Abi::Helix => 2,
    });
    w.u8(profile.order() as u8);
    w.u64(profile.min_experience);
    for s in thresholds.score {
        w.u32(s.to_bits());
    }
    for e in thresholds.evidence {
        w.u32(e);
    }
    profile.general().encode(&mut w);
    let programs: Vec<(&str, &Model)> = profile.programs().collect();
    w.u32(programs.len() as u32);
    for (name, model) in programs {
        w.str(name);
        model.encode(&mut w);
    }
    let lineages: Vec<(&str, &str)> = profile.lineages().collect();
    w.u32(lineages.len() as u32);
    for (parent, child) in lineages {
        w.str(parent);
        w.str(child);
    }
    let check = fnv1a(&w.0);
    w.u64(check);
    w.0
}

/// The profile and thresholds that [`encode`] wrote.
pub fn decode(bytes: &[u8]) -> Result<(Profile, Thresholds), Error> {
    if bytes.len() < MAGIC.len() + 1 || &bytes[..4] != MAGIC || bytes[4] != VERSION {
        return Err(Error::NotAProfile);
    }
    let Some(body_len) = bytes.len().checked_sub(8) else { return Err(Error::Damaged) };
    let (body, check) = bytes.split_at(body_len);
    if body_len < 5 || fnv1a(body) != u64::from_le_bytes(check.try_into().unwrap()) {
        return Err(Error::Damaged);
    }
    let mut r = Reader { bytes: body, at: 5 };
    let abi = match r.u8()? {
        0 => Abi::X86_64,
        1 => Abi::I386,
        2 => Abi::Helix,
        _ => return Err(Error::Invalid),
    };
    let order = r.u8()? as usize;
    if !(1..=MAX_ORDER).contains(&order) {
        return Err(Error::Invalid);
    }
    let mut profile = Profile::new(abi, order);
    profile.min_experience = r.u64()?;
    let mut score = [0f32; 4];
    for s in &mut score {
        *s = f32::from_bits(r.u32()?);
    }
    let mut evidence = [0u32; 4];
    for e in &mut evidence {
        *e = r.u32()?;
    }
    *profile.general_mut() = Model::decode(&mut r, order)?;
    let programs = r.count(2 + 1 + 8 + 4 + 8 + 4 + 4)?;
    for _ in 0..programs {
        let name = r.str()?;
        let model = Model::decode(&mut r, order)?;
        profile.insert_model(name, model);
    }
    let lineages = r.count(2 + 2)?;
    for _ in 0..lineages {
        let parent = r.str()?;
        let child = r.str()?;
        profile.learn_lineage(&parent, &child);
    }
    if r.at != body.len() {
        return Err(Error::Invalid);
    }
    Ok((profile, Thresholds { score, evidence }))
}

/// FNV-1a, 64 bits: enough to see a file cut short or changed by accident. The file is the
/// kernel's (user 0) on the data volume: what keeps others from changing it on purpose is
/// that nobody else may write it, not this.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub(crate) struct Writer(pub(crate) Vec<u8>);

impl Writer {
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    pub(crate) fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub(crate) fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    pub(crate) fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        // Program names are the kernel's task names, far below 64 KiB.
        let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
        self.bytes(&(b.len() as u16).to_le_bytes());
        self.bytes(b);
    }
}

pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len()).ok_or(Error::Invalid)?;
        let b = &self.bytes[self.at..end];
        self.at = end;
        Ok(b)
    }
    pub(crate) fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub(crate) fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn str(&mut self) -> Result<String, Error> {
        let len = u16::from_le_bytes(self.take(2)?.try_into().unwrap()) as usize;
        let b = self.take(len)?;
        core::str::from_utf8(b).map(String::from).map_err(|_| Error::Invalid)
    }
    /// A count of entries of at least `each` bytes: never more than the bytes left can hold.
    pub(crate) fn count(&mut self, each: usize) -> Result<usize, Error> {
        let n = self.u32()? as usize;
        if n.checked_mul(each).is_none_or(|need| need > self.bytes.len() - self.at) {
            return Err(Error::Invalid);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Profile, Thresholds) {
        let mut p = Profile::new(Abi::X86_64, 4);
        p.learn("nginx", &[0, 1, 2, 3, 0, 1, 2, 3, 45, 46]);
        p.learn("nginx", &[0, 1, 2, 3, 9]);
        p.learn("python3", &[59, 12, 9, 9, 9, 3, 60]);
        p.learn_lineage("bash", "python3");
        p.min_experience = 7;
        let t = Thresholds { score: [1.5, 2.25, 3.0, 4.75], evidence: [1, 20, 60, 120] };
        (p, t)
    }

    fn same(a: &Profile, b: &Profile) {
        assert_eq!(a.abi, b.abi);
        assert_eq!(a.order(), b.order());
        assert_eq!(a.min_experience, b.min_experience);
        let la: Vec<_> = a.lineages().collect();
        let lb: Vec<_> = b.lineages().collect();
        assert_eq!(la, lb);
        // The same model scores every sequence the same, to the bit.
        let probe: [u16; 9] = [0, 1, 2, 3, 45, 59, 12, 9, 77];
        for prog in ["nginx", "python3", "stranger"] {
            let (ma, _) = a.model_for(prog);
            let (mb, _) = b.model_for(prog);
            assert_eq!(ma.syscalls(), mb.syscalls());
            assert_eq!(ma.traces(), mb.traces());
            assert_eq!(ma.own_sequences(), mb.own_sequences());
            let mut h = crate::profile::History::new(a.order());
            for (i, &nr) in probe.iter().enumerate() {
                let ctx = h.context();
                assert_eq!(ma.surprise(ctx, nr).to_bits(), mb.surprise(ctx, nr).to_bits(), "{prog} at {i}");
                assert_eq!(ma.surprise_fixed(ctx, nr), mb.surprise_fixed(ctx, nr), "{prog} at {i}");
                h.push(nr);
            }
        }
    }

    #[test]
    fn a_profile_comes_back_the_same() {
        let (p, t) = sample();
        let bytes = encode(&p, &t);
        let (q, u) = decode(&bytes).unwrap();
        same(&p, &q);
        assert_eq!(t, u);
        // And writing it again gives the same bytes.
        assert_eq!(encode(&q, &u), bytes);
    }

    #[test]
    fn an_empty_profile_too() {
        let p = Profile::new(Abi::Helix, 3);
        let t = Thresholds { score: [0.0; 4], evidence: [0; 4] };
        let (q, u) = decode(&encode(&p, &t)).unwrap();
        same(&p, &q);
        assert_eq!(t, u);
    }

    #[test]
    fn damage_is_seen() {
        let (p, t) = sample();
        let bytes = encode(&p, &t);
        // Cut anywhere: damaged or not a profile, never a profile.
        for len in 0..bytes.len() {
            assert!(decode(&bytes[..len]).is_err(), "cut at {len}");
        }
        // Any byte changed after the header: the check sees it.
        for i in 5..bytes.len() {
            let mut b = bytes.clone();
            b[i] ^= 0x40;
            assert_eq!(decode(&b).unwrap_err(), Error::Damaged, "byte {i}");
        }
        let mut b = bytes.clone();
        b[4] = VERSION + 1;
        assert_eq!(decode(&b).unwrap_err(), Error::NotAProfile);
    }

    #[test]
    fn a_count_larger_than_the_file_is_refused_before_allocating() {
        // A valid header and check around a body that claims 2^32 - 1 programs.
        let p = Profile::new(Abi::X86_64, 2);
        let t = Thresholds { score: [0.0; 4], evidence: [0; 4] };
        let mut bytes = encode(&p, &t);
        bytes.truncate(bytes.len() - 8);
        // The programs' count sits right after the general model; find it from the end:
        // [programs:u32 = 0][lineages:u32 = 0].
        let at = bytes.len() - 8;
        bytes[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let check = fnv1a(&bytes);
        bytes.extend_from_slice(&check.to_le_bytes());
        assert_eq!(decode(&bytes).unwrap_err(), Error::Invalid);
    }
}
