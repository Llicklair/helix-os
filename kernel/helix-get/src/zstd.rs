//! Zstandard (RFC 8878), the decoder: what Ubuntu 24.04's packages are compressed with
//! (`control.tar.zst`, `data.tar.zst`). Written from the RFC: frames and their blocks (raw, RLE and
//! compressed), the literals (raw, RLE, Huffman with one or four streams, and with the previous
//! table), the sequences with their FSE tables (predefined, RLE, described, repeated), the repeated
//! offsets, and the frame's XXH64 checksum. No dictionaries: the archive does not use them.

use crate::Fail;

/// Bits read forwards, from the least significant of each byte up (the FSE tables' descriptions).
struct Forward<'a> {
    data: &'a [u8],
    bit: usize,
}

impl Forward<'_> {
    fn peek(&self, n: u32) -> u32 {
        let mut v: u64 = 0;
        let first = self.bit / 8;
        for i in 0..8 {
            v |= (*self.data.get(first + i).unwrap_or(&0) as u64) << (8 * i);
        }
        ((v >> (self.bit % 8)) & ((1u64 << n) - 1)) as u32
    }

    fn skip(&mut self, n: u32) {
        self.bit += n as usize;
    }

    fn read(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.skip(n);
        v
    }
}

/// Bits read backwards, from the end of a stream to its start, as FSE and Huffman write them: the
/// last byte's highest set bit marks where the stream ends. Past the start it gives zeros, and
/// says so (`overflowed`).
struct Backward<'a> {
    data: &'a [u8],
    /// Bits left; below zero once read past the start.
    left: i64,
}

impl<'a> Backward<'a> {
    fn new(data: &'a [u8]) -> Result<Backward<'a>, Fail> {
        let last = *data.last().ok_or("an empty bit stream")?;
        if last == 0 {
            return Err("a bit stream with no end mark".to_string());
        }
        let left = (data.len() as i64 - 1) * 8 + 7 - last.leading_zeros() as i64;
        Ok(Backward { data, left })
    }

    /// The next `n` bits (at most 56), the first of them the most significant, without taking them.
    #[inline]
    fn peek(&self, n: u32) -> u64 {
        if n == 0 {
            return 0;
        }
        let start = self.left - n as i64;
        if start >= 0 {
            let first = (start / 8) as usize;
            let mut v: u64 = 0;
            let bytes = &self.data[first..(first + 8).min(self.data.len())];
            for (i, &b) in bytes.iter().enumerate() {
                v |= (b as u64) << (8 * i);
            }
            (v >> (start % 8)) & ((1u64 << n) - 1)
        } else if self.left > 0 {
            // Fewer than n bits left: they are the high ones, zeros below.
            let have = self.left as u32;
            let mut v: u64 = 0;
            for (i, &b) in self.data.iter().take(8).enumerate() {
                v |= (b as u64) << (8 * i);
            }
            (v & ((1u64 << have) - 1)) << (n - have)
        } else {
            0
        }
    }

    #[inline]
    fn read(&mut self, n: u32) -> u64 {
        let v = self.peek(n);
        self.left -= n as i64;
        v
    }

    fn overflowed(&self) -> bool {
        self.left < 0
    }
}

/// An FSE decoding table: for each state, its symbol, how many bits to read and the base of the
/// next state.
#[derive(Clone, Default)]
struct Fse {
    log: u32,
    symbol: Vec<u8>,
    bits: Vec<u8>,
    base: Vec<u16>,
}

impl Fse {
    /// The table of a distribution (normalized counts; -1 a "less than one" probability).
    fn new(norm: &[i16], log: u32) -> Result<Fse, Fail> {
        let size = 1usize << log;
        let mut symbol = vec![0u8; size];
        let mut next = vec![0u32; norm.len()];
        let mut high = size - 1;
        for (s, &n) in norm.iter().enumerate() {
            if n == -1 {
                symbol[high] = s as u8;
                high = high.wrapping_sub(1);
                next[s] = 1;
            } else {
                next[s] = n.max(0) as u32;
            }
        }
        let step = (size >> 1) + (size >> 3) + 3;
        let mask = size - 1;
        let mut position = 0usize;
        for (s, &n) in norm.iter().enumerate() {
            for _ in 0..n.max(0) {
                symbol[position] = s as u8;
                loop {
                    position = (position + step) & mask;
                    if high == usize::MAX || position <= high {
                        break;
                    }
                }
            }
        }
        if position != 0 {
            return Err("an FSE distribution that does not fill its table".to_string());
        }
        let mut bits = vec![0u8; size];
        let mut base = vec![0u16; size];
        for u in 0..size {
            let s = symbol[u] as usize;
            let state = next[s];
            next[s] += 1;
            let n = log - (31 - state.leading_zeros());
            bits[u] = n as u8;
            base[u] = ((state << n) as usize - size) as u16;
        }
        Ok(Fse { log, symbol, bits, base })
    }

    /// A table of one symbol, always (RLE mode).
    fn rle(s: u8) -> Fse {
        Fse { log: 0, symbol: vec![s], bits: vec![0], base: vec![0] }
    }

    /// A table described at the start of `data` (RFC 8878, 4.1.1): the table and the bytes it took.
    fn described(data: &[u8], max_log: u32, max_symbol: usize) -> Result<(Fse, usize), Fail> {
        let mut r = Forward { data, bit: 0 };
        let log = r.read(4) + 5;
        if log > max_log {
            return Err(format!("an FSE table of accuracy {log}, more than {max_log}"));
        }
        let mut remaining: i32 = (1 << log) + 1;
        let mut threshold: i32 = 1 << log;
        let mut bits = log + 1;
        let mut norm: Vec<i16> = Vec::new();
        while remaining > 1 {
            if norm.len() > max_symbol {
                return Err("an FSE table with too many symbols".to_string());
            }
            let max = (2 * threshold - 1) - remaining;
            let low = r.peek(bits - 1) as i32;
            let value = if low < max {
                r.skip(bits - 1);
                low
            } else {
                let mut v = r.peek(bits) as i32;
                if v >= threshold {
                    v -= max;
                }
                r.skip(bits);
                v
            };
            let probability = value - 1;
            remaining -= probability.abs();
            norm.push(probability as i16);
            if probability == 0 {
                loop {
                    let zeros = r.read(2);
                    for _ in 0..zeros {
                        norm.push(0);
                    }
                    if zeros != 3 {
                        break;
                    }
                }
            }
            while remaining < threshold && threshold > 1 {
                bits -= 1;
                threshold >>= 1;
            }
        }
        if remaining != 1 || norm.len() > max_symbol + 1 {
            return Err("an FSE table whose probabilities do not add up".to_string());
        }
        let used = r.bit.div_ceil(8);
        if used > data.len() {
            return Err("an FSE table cut short".to_string());
        }
        Ok((Fse::new(&norm, log)?, used))
    }
}

/// A state of an FSE table, being decoded.
struct State {
    at: usize,
}

impl State {
    fn init(t: &Fse, b: &mut Backward) -> State {
        State { at: b.read(t.log) as usize }
    }

    #[inline]
    fn symbol(&self, t: &Fse) -> u8 {
        t.symbol[self.at]
    }

    #[inline]
    fn update(&mut self, t: &Fse, b: &mut Backward) {
        self.at = t.base[self.at] as usize + b.read(t.bits[self.at] as u32) as usize;
    }
}

/// A Huffman table for the literals: for each `bits`-bit pattern, its symbol and length.
#[derive(Clone, Default)]
struct Huffman {
    bits: u32,
    symbol: Vec<u8>,
    length: Vec<u8>,
}

impl Huffman {
    /// The table of these weights (the last one is worked out), RFC 8878, 4.2.1.
    fn of(mut weights: Vec<u8>) -> Result<Huffman, Fail> {
        if weights.is_empty() || weights.len() > 255 {
            return Err("a Huffman table with no weights, or too many".to_string());
        }
        let mut total: u32 = 0;
        for &w in &weights {
            if w > 11 {
                return Err("a Huffman weight over 11".to_string());
            }
            if w > 0 {
                total += 1 << (w - 1);
            }
        }
        if total == 0 {
            return Err("Huffman weights that are all zero".to_string());
        }
        let bits = 32 - total.leading_zeros(); // the next power of two above total
        let left = (1u32 << bits) - total;
        if !left.is_power_of_two() {
            return Err("Huffman weights that leave no last weight".to_string());
        }
        weights.push((left.trailing_zeros() + 1) as u8);
        if bits > 11 {
            return Err("a Huffman code longer than 11 bits".to_string());
        }
        let size = 1usize << bits;
        let mut symbol = vec![0u8; size];
        let mut length = vec![0u8; size];
        let mut at = 0usize;
        for w in 1..=bits as u8 {
            for (s, _) in weights.iter().enumerate().filter(|&(_, &x)| x == w) {
                let n = 1usize << (w - 1);
                symbol[at..at + n].fill(s as u8);
                length[at..at + n].fill((bits + 1 - w as u32) as u8);
                at += n;
            }
        }
        if at != size {
            return Err("Huffman weights that do not fill the table".to_string());
        }
        Ok(Huffman { bits, symbol, length })
    }

    /// The tree's description at the start of `data`: the table and the bytes it took.
    fn described(data: &[u8]) -> Result<(Huffman, usize), Fail> {
        let header = *data.first().ok_or("a Huffman description cut short")? as usize;
        if header >= 128 {
            let n = header - 127;
            let bytes = n.div_ceil(2);
            let packed = data.get(1..1 + bytes).ok_or("Huffman weights cut short")?;
            let weights = (0..n).map(|i| if i % 2 == 0 { packed[i / 2] >> 4 } else { packed[i / 2] & 15 }).collect();
            return Ok((Huffman::of(weights)?, 1 + bytes));
        }
        let body = data.get(1..1 + header).ok_or("Huffman weights cut short")?;
        let (fse, used) = Fse::described(body, 6, 255)?;
        let mut b = Backward::new(&body[used..])?;
        let mut weights = Vec::new();
        let mut s1 = State::init(&fse, &mut b);
        let mut s2 = State::init(&fse, &mut b);
        loop {
            weights.push(s1.symbol(&fse));
            s1.update(&fse, &mut b);
            if b.overflowed() {
                weights.push(s2.symbol(&fse));
                break;
            }
            weights.push(s2.symbol(&fse));
            s2.update(&fse, &mut b);
            if b.overflowed() {
                weights.push(s1.symbol(&fse));
                break;
            }
            if weights.len() > 255 {
                return Err("too many Huffman weights".to_string());
            }
        }
        Ok((Huffman::of(weights)?, 1 + header))
    }

    /// One stream of `n` literals.
    fn stream(&self, data: &[u8], n: usize, out: &mut Vec<u8>) -> Result<(), Fail> {
        let mut b = Backward::new(data)?;
        for _ in 0..n {
            let at = b.peek(self.bits) as usize;
            out.push(self.symbol[at]);
            b.read(self.length[at] as u32);
        }
        if b.left != 0 {
            return Err("a Huffman stream that does not end where it should".to_string());
        }
        Ok(())
    }
}

// The codes of the sequences (RFC 8878, 3.1.1.3.2.1.1): each code's base value and extra bits.
const LL_BASE: [u32; 36] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48, 64, 128, 256, 512, 1024,
    2048, 4096, 8192, 16384, 32768, 65536,
];
const LL_BITS: [u8; 36] =
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
const ML_BASE: [u32; 53] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32,
    33, 34, 35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99, 131, 259, 515, 1027, 2051, 4099, 8195, 16387, 32771, 65539,
];
const ML_BITS: [u8; 53] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2,
    3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
];
// The predefined distributions (RFC 8878, 3.1.1.3.2.2).
const LL_DEFAULT: [i16; 36] =
    [4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1, -1, -1, -1, -1];
const ML_DEFAULT: [i16; 53] = [
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
];
const OF_DEFAULT: [i16; 29] =
    [1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1];

/// What a frame keeps from one block to the next.
struct Frame {
    start: usize,
    huffman: Option<Huffman>,
    ll: Option<Fse>,
    of: Option<Fse>,
    ml: Option<Fse>,
    repeat: [usize; 3],
}

/// The table of one of the three kinds of code, as its mode says, at `data`: the table and the
/// bytes it took.
fn table(
    mode: u8,
    data: &[u8],
    last: &Option<Fse>,
    default: &[i16],
    default_log: u32,
    max_log: u32,
    max_symbol: usize,
) -> Result<(Fse, usize), Fail> {
    match mode {
        0 => Ok((Fse::new(default, default_log)?, 0)),
        1 => {
            let s = *data.first().ok_or("an RLE table cut short")?;
            if s as usize > max_symbol {
                return Err("an RLE symbol past the last code".to_string());
            }
            Ok((Fse::rle(s), 1))
        }
        2 => Fse::described(data, max_log, max_symbol),
        _ => Ok((last.clone().ok_or("a repeated table, with none before")?, 0)),
    }
}

/// The literals section at the start of a compressed block: the literals and the bytes it took.
fn literals(data: &[u8], frame: &mut Frame) -> Result<(Vec<u8>, usize), Fail> {
    let b0 = *data.first().ok_or("a block with no literals section")?;
    let kind = b0 & 3;
    let format = (b0 >> 2) & 3;
    let byte =
        |i: usize| -> Result<u32, Fail> { data.get(i).map(|&b| b as u32).ok_or("a literals header cut short".into()) };
    if kind < 2 {
        let (size, header) = match format {
            0 | 2 => ((b0 >> 3) as usize, 1),
            1 => (((b0 >> 4) as u32 + (byte(1)? << 4)) as usize, 2),
            _ => (((b0 >> 4) as u32 + (byte(1)? << 4) + (byte(2)? << 12)) as usize, 3),
        };
        if kind == 0 {
            let lits = data.get(header..header + size).ok_or("raw literals cut short")?;
            return Ok((lits.to_vec(), header + size));
        }
        let b = *data.get(header).ok_or("RLE literals cut short")?;
        return Ok((vec![b; size], header + 1));
    }
    let (header, bits, streams) = match format {
        0 => (3, 10, 1),
        1 => (3, 10, 4),
        2 => (4, 14, 4),
        _ => (5, 18, 4),
    };
    let mut h: u64 = 0;
    for i in 0..header {
        h |= (byte(i)? as u64) << (8 * i);
    }
    let regenerated = ((h >> 4) & ((1 << bits) - 1)) as usize;
    let compressed = ((h >> (4 + bits)) & ((1 << bits) - 1)) as usize;
    let mut body = data.get(header..header + compressed).ok_or("Huffman literals cut short")?;
    if kind == 2 {
        let (t, used) = Huffman::described(body)?;
        frame.huffman = Some(t);
        body = &body[used..];
    }
    let huffman = frame.huffman.as_ref().ok_or("literals with the previous table, and none before")?;
    let mut out = Vec::with_capacity(regenerated);
    if streams == 1 {
        huffman.stream(body, regenerated, &mut out)?;
    } else {
        if body.len() < 6 {
            return Err("a jump table cut short".to_string());
        }
        let sizes: Vec<usize> = (0..3).map(|i| u16::from_le_bytes([body[2 * i], body[2 * i + 1]]) as usize).collect();
        let each = regenerated.div_ceil(4);
        let mut at = 6;
        for &size in &sizes {
            let s = body.get(at..at + size).ok_or("a literals stream cut short")?;
            huffman.stream(s, each, &mut out)?;
            at += size;
        }
        let last = regenerated.checked_sub(3 * each).ok_or("too few literals for four streams")?;
        huffman.stream(&body[at..], last, &mut out)?;
    }
    Ok((out, header + compressed))
}

/// A compressed block's content, its output added to `out`.
fn compressed(data: &[u8], frame: &mut Frame, out: &mut Vec<u8>) -> Result<(), Fail> {
    let (lits, mut at) = literals(data, frame)?;
    let b0 = *data.get(at).ok_or("a block with no sequences section")? as usize;
    let count = if b0 < 128 {
        at += 1;
        b0
    } else if b0 < 255 {
        let b1 = *data.get(at + 1).ok_or("a sequence count cut short")? as usize;
        at += 2;
        ((b0 - 128) << 8) + b1
    } else {
        let more = data.get(at + 1..at + 3).ok_or("a sequence count cut short")?;
        at += 3;
        more[0] as usize + ((more[1] as usize) << 8) + 0x7f00
    };
    if count == 0 {
        out.extend_from_slice(&lits);
        return Ok(());
    }
    let modes = *data.get(at).ok_or("no compression modes")?;
    at += 1;
    if modes & 3 != 0 {
        return Err("reserved bits set in the compression modes".to_string());
    }
    let (ll, used) = table(modes >> 6, &data[at..], &frame.ll, &LL_DEFAULT, 6, 9, 35)?;
    at += used;
    let (of, used) = table((modes >> 4) & 3, &data[at..], &frame.of, &OF_DEFAULT, 5, 8, 31)?;
    at += used;
    let (ml, used) = table((modes >> 2) & 3, &data[at..], &frame.ml, &ML_DEFAULT, 6, 9, 52)?;
    at += used;
    let mut b = Backward::new(data.get(at..).ok_or("no sequences")?)?;
    let mut sll = State::init(&ll, &mut b);
    let mut sof = State::init(&of, &mut b);
    let mut sml = State::init(&ml, &mut b);
    let mut lit = 0usize;
    for n in 0..count {
        let of_code = sof.symbol(&of) as u32;
        let ml_code = sml.symbol(&ml) as usize;
        let ll_code = sll.symbol(&ll) as usize;
        if of_code > 31 || ml_code > 52 || ll_code > 35 {
            return Err("a sequence code past the last".to_string());
        }
        let offset_value = (1u64 << of_code) + b.read(of_code);
        let match_length = ML_BASE[ml_code] as usize + b.read(ML_BITS[ml_code] as u32) as usize;
        let literal_length = LL_BASE[ll_code] as usize + b.read(LL_BITS[ll_code] as u32) as usize;
        let r = &mut frame.repeat;
        let offset = if offset_value > 3 {
            let o = offset_value as usize - 3;
            *r = [o, r[0], r[1]];
            o
        } else {
            let i = offset_value as usize - 1 + (literal_length == 0) as usize;
            if i == 0 {
                r[0]
            } else {
                let o = if i == 3 { r[0].wrapping_sub(1) } else { r[i] };
                if i > 1 {
                    r[2] = r[1];
                }
                r[1] = r[0];
                r[0] = o;
                o
            }
        };
        let some = lits.get(lit..lit + literal_length).ok_or("a sequence with more literals than there are")?;
        out.extend_from_slice(some);
        lit += literal_length;
        if offset == 0 || offset > out.len() - frame.start {
            return Err("a match back before the frame's start".to_string());
        }
        let from = out.len() - offset;
        if offset >= match_length {
            out.extend_from_within(from..from + match_length);
        } else {
            for k in 0..match_length {
                let c = out[from + k];
                out.push(c);
            }
        }
        if n + 1 < count {
            sll.update(&ll, &mut b);
            sml.update(&ml, &mut b);
            sof.update(&of, &mut b);
        }
    }
    if b.left != 0 {
        return Err("a sequences stream that does not end where it should".to_string());
    }
    out.extend_from_slice(&lits[lit..]);
    frame.ll = Some(ll);
    frame.of = Some(of);
    frame.ml = Some(ml);
    Ok(())
}

/// Every frame of `data`, decompressed (skippable frames are skipped).
pub fn decompress(data: &[u8]) -> Result<Vec<u8>, Fail> {
    let mut out = Vec::with_capacity(data.len() * 4);
    let mut at = 0;
    while at < data.len() {
        let magic = u32::from_le_bytes(data.get(at..at + 4).ok_or("a frame cut short")?.try_into().unwrap());
        if magic & 0xffff_fff0 == 0x184d_2a50 {
            let size =
                u32::from_le_bytes(data.get(at + 4..at + 8).ok_or("a skippable frame cut short")?.try_into().unwrap());
            at += 8 + size as usize;
            continue;
        }
        if magic != 0xfd2f_b528 {
            return Err("not a Zstandard frame".to_string());
        }
        at += 4;
        let fhd = *data.get(at).ok_or("a frame header cut short")?;
        at += 1;
        let fcs_flag = fhd >> 6;
        let single = fhd & 0x20 != 0;
        let checksum = fhd & 4 != 0;
        if fhd & 8 != 0 {
            return Err("a frame header with its reserved bit set".to_string());
        }
        if !single {
            at += 1; // the window descriptor: the whole output is kept anyway
        }
        let dict_bytes = [0, 1, 2, 4][(fhd & 3) as usize];
        let dict = data.get(at..at + dict_bytes).ok_or("a frame header cut short")?;
        if dict.iter().any(|&b| b != 0) {
            return Err("a frame that needs a dictionary".to_string());
        }
        at += dict_bytes;
        let fcs_bytes = match fcs_flag {
            0 => single as usize,
            1 => 2,
            2 => 4,
            _ => 8,
        };
        let fcs = data.get(at..at + fcs_bytes).ok_or("a frame header cut short")?;
        let mut content: u64 = fcs.iter().rev().fold(0, |v, &b| (v << 8) | b as u64);
        if fcs_bytes == 2 {
            content += 256;
        }
        at += fcs_bytes;
        let mut frame = Frame { start: out.len(), huffman: None, ll: None, of: None, ml: None, repeat: [1, 4, 8] };
        if fcs_bytes > 0 {
            out.reserve(content.min(1 << 30) as usize);
        }
        loop {
            let h = data.get(at..at + 3).ok_or("a block header cut short")?;
            let h = h[0] as u32 | (h[1] as u32) << 8 | (h[2] as u32) << 16;
            at += 3;
            let last = h & 1 != 0;
            let size = (h >> 3) as usize;
            match (h >> 1) & 3 {
                0 => {
                    out.extend_from_slice(data.get(at..at + size).ok_or("a raw block cut short")?);
                    at += size;
                }
                1 => {
                    let b = *data.get(at).ok_or("an RLE block cut short")?;
                    out.resize(out.len() + size, b);
                    at += 1;
                }
                2 => {
                    if size > 128 * 1024 {
                        return Err("a block over 128 KiB".to_string());
                    }
                    compressed(data.get(at..at + size).ok_or("a compressed block cut short")?, &mut frame, &mut out)?;
                    at += size;
                }
                _ => return Err("a block of the reserved type".to_string()),
            }
            if last {
                break;
            }
        }
        if fcs_bytes > 0 && (out.len() - frame.start) as u64 != content {
            return Err("a frame whose size is not the one its header says".to_string());
        }
        if checksum {
            let want = u32::from_le_bytes(data.get(at..at + 4).ok_or("a checksum cut short")?.try_into().unwrap());
            if xxh64(&out[frame.start..]) as u32 != want {
                return Err("a frame whose checksum is not its content's".to_string());
            }
            at += 4;
        }
    }
    Ok(out)
}

const P1: u64 = 0x9e37_79b1_85eb_ca87;
const P2: u64 = 0xc2b2_ae3d_27d4_eb4f;
const P3: u64 = 0x1656_67b1_9e37_79f9;
const P4: u64 = 0x85eb_ca77_c2b2_ae63;
const P5: u64 = 0x27d4_eb2f_1656_67c5;

fn round(acc: u64, lane: u64) -> u64 {
    acc.wrapping_add(lane.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1)
}

fn merge(acc: u64, v: u64) -> u64 {
    (acc ^ round(0, v)).wrapping_mul(P1).wrapping_add(P4)
}

/// XXH64 with seed 0, the frame checksum's hash.
pub fn xxh64(data: &[u8]) -> u64 {
    let u64_at = |i: usize| u64::from_le_bytes(data[i..i + 8].try_into().unwrap());
    let mut at = 0;
    let mut h = if data.len() >= 32 {
        let mut v = [P1.wrapping_add(P2), P2, 0, 0u64.wrapping_sub(P1)];
        while at + 32 <= data.len() {
            for (k, lane) in v.iter_mut().enumerate() {
                *lane = round(*lane, u64_at(at + 8 * k));
            }
            at += 32;
        }
        let mut h = v[0]
            .rotate_left(1)
            .wrapping_add(v[1].rotate_left(7))
            .wrapping_add(v[2].rotate_left(12))
            .wrapping_add(v[3].rotate_left(18));
        for lane in v {
            h = merge(h, lane);
        }
        h
    } else {
        P5
    };
    h = h.wrapping_add(data.len() as u64);
    while at + 8 <= data.len() {
        h = (h ^ round(0, u64_at(at))).rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        at += 8;
    }
    if at + 4 <= data.len() {
        let w = u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as u64;
        h = (h ^ w.wrapping_mul(P1)).rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        at += 4;
    }
    for &b in &data[at..] {
        h = (h ^ (b as u64).wrapping_mul(P5)).rotate_left(11).wrapping_mul(P1);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^ (h >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes() {
        assert_eq!(xxh64(b""), 0xef46_db37_51d8_e999);
        assert_eq!(xxh64(b"a"), 0xd24e_c4f1_a98c_6e5b);
        assert_eq!(xxh64(b"abc"), 0x44bc_2cf5_ad77_0999);
    }

    #[test]
    fn default_tables() {
        // The predefined tables have to fill themselves exactly.
        Fse::new(&LL_DEFAULT, 6).unwrap();
        Fse::new(&ML_DEFAULT, 6).unwrap();
        Fse::new(&OF_DEFAULT, 5).unwrap();
    }

    #[test]
    fn raw_and_rle_blocks() {
        // A frame by hand: single segment, 5 bytes of content; a raw block "ab", then a last RLE
        // block of three "c".
        let mut f = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, 5];
        f.extend_from_slice(&[(2 << 3) as u8, 0, 0]);
        f.extend_from_slice(b"ab");
        f.extend_from_slice(&[((3 << 3) | (1 << 1) | 1) as u8, 0, 0]);
        f.push(b'c');
        assert_eq!(decompress(&f).unwrap(), b"abccc");
        f[5] = 6;
        assert!(decompress(&f).is_err());
    }
}
