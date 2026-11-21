//! Names on FAT and exFAT (docs/ampliacion.md, D8): long names in UTF-16, FAT's short names (8.3)
//! and their checksum, and comparing names without telling case apart, as Windows and Linux's
//! vfat and exfat do. Pure logic.

use alloc::string::String;
use alloc::vec::Vec;

use crate::disk::err;

/// The longest name, in UTF-16 units.
pub const LONGEST: usize = 255;

pub fn utf16_of(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
}

/// UTF-16 as a string; what is not valid UTF-16 becomes U+FFFD.
pub fn string_of(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or('\u{fffd}')).collect()
}

/// The checksum of a short name that its long name's entries carry (FAT spec, 7.2).
pub fn checksum(short: &[u8; 11]) -> u8 {
    short.iter().fold(0u8, |sum, &c| (if sum & 1 != 0 { 0x80u8 } else { 0 }).wrapping_add(sum >> 1).wrapping_add(c))
}

/// A character as Windows compares it: in upper case, when that is one character.
pub fn fold(c: char) -> char {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// Whether two names are the same name on FAT (case does not count).
pub fn same(a: &str, b: &str) -> bool {
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// Code page 437's upper half (what Linux's vfat reads short names with: codepage=437).
const CP437: [u16; 128] = [
    0x00c7, 0x00fc, 0x00e9, 0x00e2, 0x00e4, 0x00e0, 0x00e5, 0x00e7, 0x00ea, 0x00eb, 0x00e8, 0x00ef, 0x00ee, 0x00ec,
    0x00c4, 0x00c5, 0x00c9, 0x00e6, 0x00c6, 0x00f4, 0x00f6, 0x00f2, 0x00fb, 0x00f9, 0x00ff, 0x00d6, 0x00dc, 0x00a2,
    0x00a3, 0x00a5, 0x20a7, 0x0192, 0x00e1, 0x00ed, 0x00f3, 0x00fa, 0x00f1, 0x00d1, 0x00aa, 0x00ba, 0x00bf, 0x2310,
    0x00ac, 0x00bd, 0x00bc, 0x00a1, 0x00ab, 0x00bb, 0x2591, 0x2592, 0x2593, 0x2502, 0x2524, 0x2561, 0x2562, 0x2556,
    0x2555, 0x2563, 0x2551, 0x2557, 0x255d, 0x255c, 0x255b, 0x2510, 0x2514, 0x2534, 0x252c, 0x251c, 0x2500, 0x253c,
    0x255e, 0x255f, 0x255a, 0x2554, 0x2569, 0x2566, 0x2560, 0x2550, 0x256c, 0x2567, 0x2568, 0x2564, 0x2565, 0x2559,
    0x2558, 0x2552, 0x2553, 0x256b, 0x256a, 0x2518, 0x250c, 0x2588, 0x2584, 0x258c, 0x2590, 0x2580, 0x03b1, 0x00df,
    0x0393, 0x03c0, 0x03a3, 0x03c3, 0x00b5, 0x03c4, 0x03a6, 0x0398, 0x03a9, 0x03b4, 0x221e, 0x03c6, 0x03b5, 0x2229,
    0x2261, 0x00b1, 0x2265, 0x2264, 0x2320, 0x2321, 0x00f7, 0x2248, 0x00b0, 0x2219, 0x00b7, 0x221a, 0x207f, 0x00b2,
    0x25a0, 0x00a0,
];

fn cp437(b: u8) -> char {
    if b < 0x80 { b as char } else { char::from_u32(CP437[(b - 0x80) as usize] as u32).unwrap_or('\u{fffd}') }
}

/// A character in lower case, when that is one character (nls_cp437's charset2lower, for the
/// letters code page 437 has in both cases).
fn lower_of(c: char) -> char {
    let mut low = c.to_lowercase();
    match (low.next(), low.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// The NT bits of a short entry (byte 12): its base, and its extension, in lower case.
pub const LOWER_BASE: u8 = 0x08;
pub const LOWER_EXT: u8 = 0x10;

/// A short name as it is shown (Linux's shortname=mixed): base and extension without their spaces,
/// in lower case where the NT bits say.
pub fn short_shown(short: &[u8; 11], nt: u8) -> String {
    let part = |bytes: &[u8], lower: bool| -> String {
        let end = bytes.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
        bytes[..end]
            .iter()
            .enumerate()
            .map(|(i, &b)| if i == 0 && b == 0x05 { 0xe5 } else { b })
            .map(|b| if lower { lower_of(cp437(b)) } else { cp437(b) })
            .collect()
    };
    let base = part(&short[..8], nt & LOWER_BASE != 0);
    let ext = part(&short[8..], nt & LOWER_EXT != 0);
    if ext.is_empty() { base } else { base + "." + &ext }
}

/// A long name as it can be on FAT, as Linux's vfat takes it: its last dots go
/// (vfat_striptail_len), and a name with `"*/:<>?\|` or a control character is not one (EINVAL).
pub fn long_name(name: &str) -> Result<String, i64> {
    let kept = name.trim_end_matches('.');
    if kept.is_empty() || kept == "." || kept == ".." {
        return Err(err::INVALID);
    }
    if kept.chars().any(|c| (c as u32) < 0x20 || "\"*/:<>?\\|".contains(c)) {
        return Err(err::INVALID);
    }
    if kept.encode_utf16().count() > LONGEST {
        return Err(err::NAME_TOO_LONG);
    }
    Ok(String::from(kept))
}

/// What may be in a short name besides letters and digits (FAT spec, 6.1).
fn short_char(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || "$%'-_@~`!(){}^#&".contains(c)
}

/// The short name `name` is if it is one already: upper case, 8.3, nothing to change. Then it
/// needs no long name.
pub fn exact_short(name: &str) -> Option<[u8; 11]> {
    let (base, ext) = match name.rfind('.') {
        Some(at) => (&name[..at], &name[at + 1..]),
        None => (name, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 || name.matches('.').count() > 1 {
        return None;
    }
    if !base.chars().chain(ext.chars()).all(short_char) {
        return None;
    }
    let mut out = [b' '; 11];
    out[..base.len()].copy_from_slice(base.as_bytes());
    out[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
    Some(out)
}

/// The short name's basis for a long name (as vfat_create_shortname does): upper case, without
/// spaces and leading dots, what cannot be in a short name as `_`; the base's first 8, the
/// extension's first 3. And whether something was lost (then it needs a number, `~N`).
pub fn basis(name: &str) -> (Vec<u8>, Vec<u8>, bool) {
    let trimmed = name.trim_start_matches('.');
    let (base, ext) = match trimmed.rfind('.') {
        Some(at) => (&trimmed[..at], &trimmed[at + 1..]),
        None => (trimmed, ""),
    };
    let mut lost = trimmed.len() != name.len();
    let mut convert = |part: &str, most: usize| -> Vec<u8> {
        let mut out = Vec::new();
        for c in part.chars() {
            if c == ' ' || c == '.' {
                lost = true;
                continue;
            }
            let up = c.to_ascii_uppercase();
            let b = if up.is_ascii() && short_char(up) {
                up as u8
            } else {
                lost = true;
                b'_'
            };
            if out.len() < most {
                out.push(b);
            } else {
                lost = true;
            }
        }
        out
    };
    let mut b = convert(base, 8);
    let e = convert(ext, 3);
    if b.is_empty() {
        b.push(b'_');
        lost = true;
    }
    (b, e, lost)
}

/// The short name of a basis with the number `n` (`~n`, n from 1), the base cut to fit it.
pub fn with_number(base: &[u8], ext: &[u8], n: u32) -> [u8; 11] {
    let mut tail = Vec::from(&b"~"[..]);
    let mut digits = Vec::new();
    let mut m = n;
    loop {
        digits.push(b'0' + (m % 10) as u8);
        m /= 10;
        if m == 0 {
            break;
        }
    }
    digits.reverse();
    tail.extend(digits);
    let keep = base.len().min(8 - tail.len());
    let mut out = [b' '; 11];
    out[..keep].copy_from_slice(&base[..keep]);
    out[keep..keep + tail.len()].copy_from_slice(&tail);
    out[8..8 + ext.len()].copy_from_slice(ext);
    out
}

/// A basis without a number.
pub fn plain(base: &[u8], ext: &[u8]) -> [u8; 11] {
    let mut out = [b' '; 11];
    out[..base.len()].copy_from_slice(base);
    out[8..8 + ext.len()].copy_from_slice(ext);
    out
}
