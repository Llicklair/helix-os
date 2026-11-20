//! DEFLATE (RFC 1951) and gzip's frame around it (RFC 1952): the archive's `Packages.gz`, and the
//! packages made with `dpkg-deb -Zgzip`. Written from the RFCs.

use crate::Fail;

/// Reads bits from the least significant one of each byte up, as DEFLATE packs them.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    buffer: u64,
    count: u32,
    /// Bits given as zero past the end of the data.
    past: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits { data, at: 0, buffer: 0, count: 0, past: 0 }
    }

    #[inline]
    fn fill(&mut self, n: u32) {
        while self.count < n {
            let byte = match self.data.get(self.at) {
                Some(&b) => {
                    self.at += 1;
                    b
                }
                None => {
                    self.past += 8;
                    0
                }
            };
            self.buffer |= (byte as u64) << self.count;
            self.count += 8;
        }
    }

    #[inline]
    fn take(&mut self, n: u32) -> Result<u32, Fail> {
        if n == 0 {
            return Ok(0);
        }
        self.fill(n);
        let v = (self.buffer & ((1u64 << n) - 1)) as u32;
        self.buffer >>= n;
        self.count -= n;
        self.check()?;
        Ok(v)
    }

    fn check(&self) -> Result<(), Fail> {
        if self.past > self.count {
            return Err("the data ends in the middle of a block".to_string());
        }
        Ok(())
    }

    /// To the next byte, for a stored block.
    fn align(&mut self) {
        let drop = self.count % 8;
        self.buffer >>= drop;
        self.count -= drop;
    }

    /// The bytes used so far (whole bytes, after `align`): those read, less those still in the
    /// buffer that came from the data (the zeros past its end come last).
    fn used(&self) -> usize {
        self.at - ((self.count - self.past.min(self.count)) / 8) as usize
    }
}

/// A Huffman code, as one table of every `bits`-bit pattern: (symbol << 4) | its length, 0 if no
/// code starts so.
struct Code {
    table: Vec<u32>,
    bits: u32,
}

impl Code {
    /// The canonical code of these lengths (RFC 1951, 3.2.2).
    fn new(lengths: &[u8]) -> Result<Code, Fail> {
        let bits = lengths.iter().copied().max().unwrap_or(0) as u32;
        let mut count = [0u32; 16];
        for &l in lengths {
            count[l as usize] += 1;
        }
        count[0] = 0;
        // Over-subscribed codes are errors; incomplete ones are allowed (one distance code).
        let mut left: i64 = 1;
        for &c in &count[1..] {
            left = left * 2 - c as i64;
            if left < 0 {
                return Err("a Huffman code with too many codes".to_string());
            }
        }
        let mut next = [0u32; 16];
        let mut code = 0;
        for l in 1..16 {
            code = (code + count[l - 1]) << 1;
            next[l] = code;
        }
        let bits = bits.max(1);
        let mut table = vec![0u32; 1 << bits];
        for (symbol, &l) in lengths.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let l = l as u32;
            let c = next[l as usize];
            next[l as usize] += 1;
            // The table is looked up with the bits as they come: the code reversed.
            let reversed = c.reverse_bits() >> (32 - l);
            let mut fill = reversed;
            while fill < (1 << bits) {
                table[fill as usize] = ((symbol as u32) << 4) | l;
                fill += 1 << l;
            }
        }
        Ok(Code { table, bits })
    }

    #[inline]
    fn decode(&self, b: &mut Bits) -> Result<u32, Fail> {
        b.fill(self.bits);
        let e = self.table[(b.buffer & ((1u64 << self.bits) - 1)) as usize];
        let l = e & 15;
        if l == 0 {
            return Err("a Huffman code that is no symbol".to_string());
        }
        b.buffer >>= l;
        b.count -= l;
        b.check()?;
        Ok(e >> 4)
    }
}

const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// A raw DEFLATE stream at the start of `data`: what it says, and how many bytes it took.
pub fn inflate(data: &[u8], out: &mut Vec<u8>) -> Result<usize, Fail> {
    let mut b = Bits::new(data);
    loop {
        let last = b.take(1)?;
        match b.take(2)? {
            0 => {
                b.align();
                let len = b.take(16)?;
                let nlen = b.take(16)?;
                if len != !nlen & 0xffff {
                    return Err("a stored block whose length does not match".to_string());
                }
                // What is left in the bit buffer is whole bytes now.
                for _ in 0..len {
                    out.push(b.take(8)? as u8);
                }
            }
            1 => {
                let mut lengths = [0u8; 288];
                lengths[..144].fill(8);
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                lengths[280..].fill(8);
                let lit = Code::new(&lengths)?;
                let dist = Code::new(&[5u8; 30])?;
                block(&mut b, &lit, &dist, out)?;
            }
            2 => {
                let hlit = b.take(5)? as usize + 257;
                let hdist = b.take(5)? as usize + 1;
                let hclen = b.take(4)? as usize + 4;
                let mut cl = [0u8; 19];
                for &i in &ORDER[..hclen] {
                    cl[i] = b.take(3)? as u8;
                }
                let clc = Code::new(&cl)?;
                let mut lengths = vec![0u8; hlit + hdist];
                let mut i = 0;
                while i < lengths.len() {
                    let sym = clc.decode(&mut b)?;
                    let (value, times) = match sym {
                        0..=15 => (sym as u8, 1),
                        16 if i > 0 => (lengths[i - 1], 3 + b.take(2)? as usize),
                        16 => return Err("a repeat with nothing before it".to_string()),
                        17 => (0, 3 + b.take(3)? as usize),
                        _ => (0, 11 + b.take(7)? as usize),
                    };
                    if i + times > lengths.len() {
                        return Err("code lengths that go past the end".to_string());
                    }
                    lengths[i..i + times].fill(value);
                    i += times;
                }
                if lengths[256] == 0 {
                    return Err("a block with no end code".to_string());
                }
                let lit = Code::new(&lengths[..hlit])?;
                let dist = Code::new(&lengths[hlit..])?;
                block(&mut b, &lit, &dist, out)?;
            }
            _ => return Err("a block of a reserved type".to_string()),
        }
        if last == 1 {
            b.align();
            return Ok(b.used());
        }
    }
}

fn block(b: &mut Bits, lit: &Code, dist: &Code, out: &mut Vec<u8>) -> Result<(), Fail> {
    loop {
        let sym = lit.decode(b)?;
        if sym < 256 {
            out.push(sym as u8);
            continue;
        }
        if sym == 256 {
            return Ok(());
        }
        let s = sym as usize - 257;
        if s >= 29 {
            return Err("a length code past the last".to_string());
        }
        let length = LENGTH_BASE[s] as usize + b.take(LENGTH_EXTRA[s] as u32)? as usize;
        let d = dist.decode(b)? as usize;
        if d >= 30 {
            return Err("a distance code past the last".to_string());
        }
        let distance = DISTANCE_BASE[d] as usize + b.take(DISTANCE_EXTRA[d] as u32)? as usize;
        if distance > out.len() {
            return Err("a distance back before the start".to_string());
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
}

/// CRC-32 (ISO 3309, as gzip uses it).
pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut c = !0u32;
    for &b in data {
        c = table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// A gzip file, every member of it, checked by its CRC-32 and size.
pub fn gunzip(data: &[u8]) -> Result<Vec<u8>, Fail> {
    let mut out = Vec::with_capacity(data.len() * 4);
    let mut at = 0;
    while at < data.len() {
        let m = &data[at..];
        if m.len() < 18 || m[0] != 0x1f || m[1] != 0x8b || m[2] != 8 {
            if at > 0 && m.iter().all(|&b| b == 0) {
                break; // padding after the last member
            }
            return Err("not a gzip member".to_string());
        }
        let flags = m[3];
        let mut p = 10;
        if flags & 4 != 0 {
            let extra = u16::from_le_bytes([m[p], m[p + 1]]) as usize;
            p += 2 + extra;
        }
        for bit in [8, 16] {
            if flags & bit != 0 {
                p += m.get(p..).and_then(|r| r.iter().position(|&c| c == 0)).ok_or("a gzip name cut short")? + 1;
            }
        }
        if flags & 2 != 0 {
            p += 2;
        }
        if p > m.len() {
            return Err("a gzip header cut short".to_string());
        }
        let start = out.len();
        let used = inflate(&m[p..], &mut out)?;
        let tail = p + used;
        if m.len() < tail + 8 {
            return Err("a gzip member with no CRC-32".to_string());
        }
        let crc = u32::from_le_bytes(m[tail..tail + 4].try_into().unwrap());
        let size = u32::from_le_bytes(m[tail + 4..tail + 8].try_into().unwrap());
        if crc32(&out[start..]) != crc || (out.len() - start) as u32 != size {
            return Err("its CRC-32 or its size is not the one it says".to_string());
        }
        at += tail + 8;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small() {
        // Python's gzip.compress(b"hello hello hello hello\n", 9, mtime=0): a fixed block.
        let g = [
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x0a, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40,
            0x27, 0xb9, 0x00, 0x00, 0x88, 0x59, 0x0b, 0x18, 0x00, 0x00, 0x00,
        ];
        assert_eq!(gunzip(&g).unwrap(), b"hello hello hello hello\n");
        let mut bad = g;
        bad[12] ^= 0x10;
        assert!(gunzip(&bad).is_err());
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn stored() {
        // A stored block by hand: BFINAL 1, BTYPE 00, LEN 3, NLEN !3, "abc".
        let raw = [0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];
        let mut out = Vec::new();
        assert_eq!(inflate(&raw, &mut out).unwrap(), 8);
        assert_eq!(out, b"abc");
    }
}
