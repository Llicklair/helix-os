//! xz (the .xz file format, 1.0.4, of the Tukaani project) with LZMA2 inside: some packages of
//! Ubuntu 24.04 that were not built again since 21.10 still are `control.tar.xz` or
//! `data.tar.xz`. Written from the format's specification and the LZMA2 and LZMA algorithms as the
//! public-domain LZMA SDK describes them: streams, blocks with the LZMA2 filter alone, their checks
//! (CRC32, CRC64, SHA-256), and the index (read past, its CRC32 checked).

use crate::Fail;
use crate::inflate::crc32;

/// CRC-64 (ECMA-182, reflected), xz's default check.
pub fn crc64(data: &[u8]) -> u64 {
    static TABLE: std::sync::OnceLock<[u64; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u64; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u64;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xc96c_5795_d787_0f42 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut c = !0u64;
    for &b in data {
        c = table[((c ^ b as u64) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// A variable-length integer of the format (7 bits a byte, low first), and its bytes.
fn varint(data: &[u8]) -> Result<(u64, usize), Fail> {
    let mut v: u64 = 0;
    for (i, &b) in data.iter().enumerate().take(9) {
        v |= ((b & 0x7f) as u64) << (7 * i);
        if b & 0x80 == 0 {
            return Ok((v, i + 1));
        }
    }
    Err("a number of the xz format cut short".to_string())
}

/// The range decoder of LZMA.
struct Range<'a> {
    data: &'a [u8],
    at: usize,
    range: u32,
    code: u32,
}

const PROB_INIT: u16 = 1024;

impl<'a> Range<'a> {
    fn new(data: &'a [u8]) -> Result<Range<'a>, Fail> {
        if data.len() < 5 || data[0] != 0 {
            return Err("an LZMA chunk whose range coder does not start well".to_string());
        }
        let code = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
        Ok(Range { data, at: 5, range: 0xffff_ffff, code })
    }

    #[inline]
    fn normalize(&mut self) {
        if self.range < 1 << 24 {
            self.range <<= 8;
            self.code = (self.code << 8) | *self.data.get(self.at).unwrap_or(&0) as u32;
            self.at += 1;
        }
    }

    #[inline]
    fn bit(&mut self, p: &mut u16) -> u32 {
        let bound = (self.range >> 11) * *p as u32;
        let b = if self.code < bound {
            self.range = bound;
            *p += (2048 - *p) >> 5;
            0
        } else {
            self.range -= bound;
            self.code -= bound;
            *p -= *p >> 5;
            1
        };
        self.normalize();
        b
    }

    /// A bit-tree of `bits` bits, the most significant first.
    fn tree(&mut self, probs: &mut [u16], bits: u32) -> u32 {
        let mut m = 1usize;
        for _ in 0..bits {
            m = (m << 1) | self.bit(&mut probs[m]) as usize;
        }
        m as u32 - (1 << bits)
    }

    /// A bit-tree of `bits` bits, the least significant first, whose node 1 is `probs[first]`.
    fn reverse(&mut self, probs: &mut [u16], first: usize, bits: u32) -> u32 {
        let mut m = 1usize;
        let mut v = 0;
        for i in 0..bits {
            let b = self.bit(&mut probs[first + m - 1]);
            m = (m << 1) | b as usize;
            v |= b << i;
        }
        v
    }

    /// `bits` bits of even probability.
    fn direct(&mut self, bits: u32) -> u32 {
        let mut v = 0u32;
        for _ in 0..bits {
            self.range >>= 1;
            let b = if self.code >= self.range {
                self.code -= self.range;
                1
            } else {
                0
            };
            v = (v << 1) | b;
            self.normalize();
        }
        v
    }

    fn past_end(&self) -> bool {
        self.at > self.data.len()
    }
}

#[derive(Clone)]
struct Lengths {
    choice: u16,
    choice2: u16,
    low: [[u16; 8]; 16],
    mid: [[u16; 8]; 16],
    high: [u16; 256],
}

impl Lengths {
    fn new() -> Lengths {
        Lengths {
            choice: PROB_INIT,
            choice2: PROB_INIT,
            low: [[PROB_INIT; 8]; 16],
            mid: [[PROB_INIT; 8]; 16],
            high: [PROB_INIT; 256],
        }
    }

    fn decode(&mut self, rc: &mut Range, pos_state: usize) -> usize {
        if rc.bit(&mut self.choice) == 0 {
            2 + rc.tree(&mut self.low[pos_state], 3) as usize
        } else if rc.bit(&mut self.choice2) == 0 {
            10 + rc.tree(&mut self.mid[pos_state], 3) as usize
        } else {
            18 + rc.tree(&mut self.high, 8) as usize
        }
    }
}

/// LZMA's state, kept from one chunk of LZMA2 to the next unless it is reset.
struct Lzma {
    lc: u32,
    lp: u32,
    pb: u32,
    state: usize,
    rep: [usize; 4],
    is_match: [[u16; 16]; 12],
    is_rep: [u16; 12],
    is_rep0: [u16; 12],
    is_rep1: [u16; 12],
    is_rep2: [u16; 12],
    is_rep0_long: [[u16; 16]; 12],
    literal: Vec<u16>,
    dist_slot: [[u16; 64]; 4],
    dist_special: [u16; 115],
    dist_align: [u16; 16],
    match_len: Lengths,
    rep_len: Lengths,
}

impl Lzma {
    fn new(props: u8) -> Result<Lzma, Fail> {
        let props = props as u32;
        if props >= 9 * 5 * 5 {
            return Err("LZMA properties out of range".to_string());
        }
        let (lc, lp, pb) = (props % 9, (props / 9) % 5, props / 45);
        if lc + lp > 4 {
            return Err("LZMA2 properties with lc + lp over 4".to_string());
        }
        Ok(Lzma {
            lc,
            lp,
            pb,
            state: 0,
            rep: [0; 4],
            is_match: [[PROB_INIT; 16]; 12],
            is_rep: [PROB_INIT; 12],
            is_rep0: [PROB_INIT; 12],
            is_rep1: [PROB_INIT; 12],
            is_rep2: [PROB_INIT; 12],
            is_rep0_long: [[PROB_INIT; 16]; 12],
            literal: vec![PROB_INIT; 0x300 << (lc + lp)],
            dist_slot: [[PROB_INIT; 64]; 4],
            dist_special: [PROB_INIT; 115],
            dist_align: [PROB_INIT; 16],
            match_len: Lengths::new(),
            rep_len: Lengths::new(),
        })
    }

    /// One LZMA chunk: `size` bytes out, from `data` (exactly), onto `out`; matches reach back to
    /// `start` (the last dictionary reset).
    fn chunk(&mut self, data: &[u8], size: usize, out: &mut Vec<u8>, start: usize) -> Result<(), Fail> {
        let mut rc = Range::new(data)?;
        let end = out.len() + size;
        let pb_mask = (1usize << self.pb) - 1;
        let lp_mask = (1usize << self.lp) - 1;
        while out.len() < end {
            let pos = out.len() - start;
            let pos_state = pos & pb_mask;
            let s = self.state;
            if rc.bit(&mut self.is_match[s][pos_state]) == 0 {
                let prev = if pos > 0 { out[out.len() - 1] as usize } else { 0 };
                let base = 0x300 * (((pos & lp_mask) << self.lc) + (prev >> (8 - self.lc)));
                let probs = &mut self.literal[base..base + 0x300];
                let mut symbol = 1usize;
                if s >= 7 {
                    let rep0 = self.rep[0];
                    if rep0 >= pos {
                        return Err("an LZMA match back before the start".to_string());
                    }
                    let mut match_byte = out[out.len() - rep0 - 1] as usize;
                    while symbol < 0x100 {
                        let match_bit = (match_byte >> 7) & 1;
                        match_byte <<= 1;
                        let b = rc.bit(&mut probs[0x100 + (match_bit << 8) + symbol]) as usize;
                        symbol = (symbol << 1) | b;
                        if match_bit != b {
                            break;
                        }
                    }
                }
                while symbol < 0x100 {
                    symbol = (symbol << 1) | rc.bit(&mut probs[symbol]) as usize;
                }
                out.push(symbol as u8);
                self.state = if s < 4 {
                    0
                } else if s < 10 {
                    s - 3
                } else {
                    s - 6
                };
                continue;
            }
            let length;
            if rc.bit(&mut self.is_rep[s]) == 0 {
                self.rep[3] = self.rep[2];
                self.rep[2] = self.rep[1];
                self.rep[1] = self.rep[0];
                length = self.match_len.decode(&mut rc, pos_state);
                self.state = if s < 7 { 7 } else { 10 };
                let len_state = (length - 2).min(3);
                let slot = rc.tree(&mut self.dist_slot[len_state], 6) as usize;
                self.rep[0] = if slot < 4 {
                    slot
                } else {
                    let direct = (slot >> 1) as u32 - 1;
                    let mut dist = (2 | (slot & 1)) << direct;
                    if slot < 14 {
                        dist += rc.reverse(&mut self.dist_special, dist - slot, direct) as usize;
                    } else {
                        dist += (rc.direct(direct - 4) as usize) << 4;
                        dist += rc.reverse(&mut self.dist_align, 1, 4) as usize;
                    }
                    dist
                };
                if self.rep[0] == 0xffff_ffff {
                    return Err("an end marker inside an LZMA2 chunk".to_string());
                }
            } else {
                if rc.bit(&mut self.is_rep0[s]) == 0 {
                    if rc.bit(&mut self.is_rep0_long[s][pos_state]) == 0 {
                        // A short rep: one byte, from rep0.
                        self.state = if s < 7 { 9 } else { 11 };
                        let rep0 = self.rep[0];
                        if rep0 >= pos {
                            return Err("an LZMA match back before the start".to_string());
                        }
                        let b = out[out.len() - rep0 - 1];
                        out.push(b);
                        continue;
                    }
                } else {
                    let dist;
                    if rc.bit(&mut self.is_rep1[s]) == 0 {
                        dist = self.rep[1];
                    } else {
                        if rc.bit(&mut self.is_rep2[s]) == 0 {
                            dist = self.rep[2];
                        } else {
                            dist = self.rep[3];
                            self.rep[3] = self.rep[2];
                        }
                        self.rep[2] = self.rep[1];
                    }
                    self.rep[1] = self.rep[0];
                    self.rep[0] = dist;
                }
                length = self.rep_len.decode(&mut rc, pos_state);
                self.state = if s < 7 { 8 } else { 11 };
            }
            let distance = self.rep[0] + 1;
            if distance > pos {
                return Err("an LZMA match back before the start".to_string());
            }
            if out.len() + length > end {
                return Err("an LZMA match past the chunk's end".to_string());
            }
            let from = out.len() - distance;
            if distance >= length {
                out.extend_from_within(from..from + length);
            } else {
                for k in 0..length {
                    let c = out[from + k];
                    out.push(c);
                }
            }
        }
        if rc.past_end() || rc.at != data.len() {
            return Err("an LZMA chunk that does not end where it says".to_string());
        }
        Ok(())
    }
}

/// An LZMA2 stream (a block's data): what it holds, and the bytes it took.
fn lzma2(data: &[u8], out: &mut Vec<u8>) -> Result<usize, Fail> {
    let mut at = 0;
    let mut lzma: Option<Lzma> = None;
    let mut start = out.len();
    let mut first = true;
    loop {
        let control = *data.get(at).ok_or("an LZMA2 stream cut short")?;
        at += 1;
        if control == 0 {
            return Ok(at);
        }
        if control == 1 || control == 2 {
            if control == 1 {
                start = out.len();
            } else if first {
                return Err("an LZMA2 stream that starts with no dictionary reset".to_string());
            }
            let n = data.get(at..at + 2).ok_or("an LZMA2 chunk cut short")?;
            let size = u16::from_be_bytes([n[0], n[1]]) as usize + 1;
            at += 2;
            out.extend_from_slice(data.get(at..at + size).ok_or("an LZMA2 chunk cut short")?);
            at += size;
            first = false;
            continue;
        }
        if control < 0x80 {
            return Err(format!("an LZMA2 control byte {control:#x}"));
        }
        let h = data.get(at..at + 4).ok_or("an LZMA2 chunk cut short")?;
        let size = (((control & 0x1f) as usize) << 16) + ((h[0] as usize) << 8) + h[1] as usize + 1;
        let packed = ((h[2] as usize) << 8) + h[3] as usize + 1;
        at += 4;
        let reset = (control >> 5) & 3;
        if reset == 3 {
            start = out.len();
        } else if first {
            return Err("an LZMA2 stream that starts with no dictionary reset".to_string());
        }
        if reset >= 2 {
            let props = *data.get(at).ok_or("an LZMA2 chunk cut short")?;
            at += 1;
            lzma = Some(Lzma::new(props)?);
        } else if reset == 1 {
            let props =
                lzma.as_ref().map(|l| (l.pb * 5 + l.lp) * 9 + l.lc).ok_or("an LZMA2 state reset with no properties")?;
            lzma = Some(Lzma::new(props as u8)?);
        }
        let l = lzma.as_mut().ok_or("an LZMA2 chunk with no properties before it")?;
        l.chunk(data.get(at..at + packed).ok_or("an LZMA2 chunk cut short")?, size, out, start)?;
        at += packed;
        first = false;
    }
}

/// Every stream of an .xz file, decompressed and checked.
pub fn decompress(data: &[u8]) -> Result<Vec<u8>, Fail> {
    let mut out = Vec::with_capacity(data.len() * 4);
    let mut at = 0;
    while at < data.len() {
        let header = data.get(at..at + 12).ok_or("an xz stream header cut short")?;
        if header[..6] != [0xfd, b'7', b'z', b'X', b'Z', 0] {
            if at > 0 && data[at..].iter().all(|&b| b == 0) {
                break; // stream padding
            }
            return Err("not an xz stream".to_string());
        }
        if crc32(&header[6..8]) != u32::from_le_bytes(header[8..12].try_into().unwrap()) || header[6] != 0 {
            return Err("an xz stream header whose flags are not good".to_string());
        }
        let check = header[7] & 0x0f;
        let check_size = match check {
            0 => 0,
            1 => 4,
            4 => 8,
            10 => 32,
            _ => return Err(format!("an xz check of type {check}, which helix-get does not know")),
        };
        at += 12;
        let mut records = 0u64;
        loop {
            let size_byte = *data.get(at).ok_or("an xz block cut short")?;
            if size_byte == 0 {
                break; // the index
            }
            let hsize = (size_byte as usize + 1) * 4;
            let h = data.get(at..at + hsize).ok_or("an xz block header cut short")?;
            if crc32(&h[..hsize - 4]) != u32::from_le_bytes(h[hsize - 4..].try_into().unwrap()) {
                return Err("an xz block header whose CRC-32 is not good".to_string());
            }
            let flags = h[1];
            let filters = (flags & 3) as usize + 1;
            let mut p = 2;
            if flags & 0x40 != 0 {
                p += varint(&h[p..])?.1;
            }
            if flags & 0x80 != 0 {
                p += varint(&h[p..])?.1;
            }
            let (id, n) = varint(&h[p..])?;
            p += n;
            let (props_size, n) = varint(&h[p..])?;
            p += n;
            if filters != 1 || id != 0x21 || props_size != 1 {
                return Err("an xz block with filters other than LZMA2 alone (BCJ, delta...)".to_string());
            }
            let _ = p;
            at += hsize;
            let begin = out.len();
            let used = lzma2(&data[at..], &mut out)?;
            at += used;
            at += (4 - used % 4) % 4; // block padding
            let want = data.get(at..at + check_size).ok_or("an xz check cut short")?;
            let got = &out[begin..];
            let good = match check {
                0 => true,
                1 => crc32(got).to_le_bytes() == want,
                4 => crc64(got).to_le_bytes() == want,
                _ => crate::sha256::hash(got) == want,
            };
            if !good {
                return Err("an xz block whose check is not its content's".to_string());
            }
            at += check_size;
            records += 1;
        }
        // The index: its records, padding and CRC-32; then the footer.
        let index_start = at;
        let mut p = at + 1;
        let (count, n) = varint(data.get(p..).unwrap_or(&[]))?;
        p += n;
        if count != records {
            return Err("an xz index that does not count the blocks".to_string());
        }
        for _ in 0..count * 2 {
            p += varint(data.get(p..).unwrap_or(&[]))?.1;
        }
        p += (4 - (p - index_start) % 4) % 4;
        let crc = data.get(p..p + 4).ok_or("an xz index cut short")?;
        if crc32(&data[index_start..p]) != u32::from_le_bytes(crc.try_into().unwrap()) {
            return Err("an xz index whose CRC-32 is not good".to_string());
        }
        p += 4;
        let footer = data.get(p..p + 12).ok_or("an xz stream footer cut short")?;
        if &footer[10..12] != b"YZ" || footer[8..10] != header[6..8] {
            return Err("an xz stream footer that is not good".to_string());
        }
        at = p + 12;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks() {
        assert_eq!(crc64(b"123456789"), 0x995d_c9bb_df19_39fa);
    }
}
