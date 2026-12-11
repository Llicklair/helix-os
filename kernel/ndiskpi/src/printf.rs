//! `_vsnprintf` and `_vsnprintf_s` as ntoskrnl gives them to a driver (Microsoft's C runtime):
//! the format, and its arguments in a `va_list`, which in Windows's ABI for x86-64 is a pointer to
//! one 8-byte slot after another (an `int` in the low half of its own).
//!
//! What a driver writes with them: flags (`-+ #0`), a width and a precision (numbers or `*`),
//! sizes (`h`, `hh`, `l`, `ll`, `w`, `I`, `I32`, `I64`, `z`, `t`, `j`), and `d i u o x X c C s S Z
//! p %`, where `S` and `ws`/`ls` are UTF-16 strings and `Z`/`wZ` a `UNICODE_STRING` (the kernel's
//! own). A UTF-16 string comes out as ASCII: what is not ASCII as `?`. Floating point is not
//! written (a driver's kernel code has none to give): `%f` and the like give `?`.

/// Where the text goes: up to `room` bytes; past that, it is only counted.
struct Out<'a> {
    buf: &'a mut [u8],
    room: usize,
    len: usize,
}

impl Out<'_> {
    fn put(&mut self, c: u8) {
        if self.len < self.room {
            self.buf[self.len] = c;
        }
        self.len += 1;
    }
    fn pad(&mut self, c: u8, n: usize) {
        for _ in 0..n {
            self.put(c);
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
}

/// The `n`th unit of a string: a byte, or a 16-bit unit if `wide`.
///
/// # Safety
/// It must be readable.
unsafe fn unit(at: u64, wide: bool, n: usize) -> u16 {
    if wide { unsafe { *(at as *const u16).add(n) } } else { unsafe { *(at as *const u8).add(n) as u16 } }
}

/// # Safety
/// `at` must be readable up to its NUL (`wide`: its 16-bit NUL), or up to `max` units.
unsafe fn string(out: &mut Out, at: u64, wide: bool, max: Option<usize>, s: &Spec) {
    // NUL-ended, as every string it reads: a byte literal of Rust has no NUL after it, and without
    // one this read on past "(null)" into what came after it (the CI's x86_64 found it).
    let (null, at) = if at == 0 { (true, b"(null)\0".as_ptr() as u64) } else { (false, at) };
    let wide = wide && !null;
    let mut n = 0;
    while max.is_none_or(|m| n < m) {
        let c = unsafe { unit(at, wide, n) };
        if c == 0 {
            break;
        }
        n += 1;
    }
    let n = s.precision.map_or(n, |p| n.min(p));
    if !s.left {
        out.pad(b' ', s.width.saturating_sub(n));
    }
    for i in 0..n {
        let c = unsafe { unit(at, wide, i) };
        out.put(if c < 0x80 { c as u8 } else { b'?' });
    }
    if s.left {
        out.pad(b' ', s.width.saturating_sub(n));
    }
}

fn number(out: &mut Out, value: u64, negative: bool, base: u64, upper: bool, prefix: &[u8], s: &Spec) {
    let mut digits = [0u8; 24];
    let mut n = 0;
    let mut v = value;
    while v != 0 || n == 0 {
        let d = (v % base) as u8;
        digits[n] = if d < 10 {
            b'0' + d
        } else if upper {
            b'A' + d - 10
        } else {
            b'a' + d - 10
        };
        n += 1;
        v /= base;
    }
    if s.precision == Some(0) && value == 0 {
        n = 0;
    }
    let sign: &[u8] = if negative {
        b"-"
    } else if s.plus {
        b"+"
    } else if s.space {
        b" "
    } else {
        b""
    };
    let prefix = if value == 0 { &prefix[..0] } else { prefix }; // `%#x` of 0 is "0", as in C
    let zeros = s.precision.map_or(0, |p| p.saturating_sub(n));
    let body = sign.len() + prefix.len() + zeros + n;
    let fill = s.width.saturating_sub(body);
    let zero_fill = s.zero && !s.left && s.precision.is_none();
    if !s.left && !zero_fill {
        out.pad(b' ', fill);
    }
    for &c in sign.iter().chain(prefix) {
        out.put(c);
    }
    if zero_fill {
        out.pad(b'0', fill);
    }
    out.pad(b'0', zeros);
    for i in (0..n).rev() {
        out.put(digits[i]);
    }
    if s.left {
        out.pad(b' ', fill);
    }
}

/// Formats `format` with the arguments at `args` into `buf`, up to `buf.len()` bytes, with no NUL:
/// how long the whole text is (it may be longer than what was written).
///
/// # Safety
/// `format` must be a NUL-ended string, `args` must have a slot for each argument the format
/// takes, and each string argument must be readable as its conversion says.
pub unsafe fn format(buf: &mut [u8], format: *const u8, args: *const u64) -> usize {
    let room = buf.len();
    let mut out = Out { buf, room, len: 0 };
    let mut next = 0usize;
    let mut arg = || {
        let v = unsafe { *args.add(next) };
        next += 1;
        v
    };
    let mut i = 0usize;
    let at = |i: usize| unsafe { *format.add(i) };
    loop {
        let c = at(i);
        if c == 0 {
            break;
        }
        i += 1;
        if c != b'%' {
            out.put(c);
            continue;
        }
        let mut s = Spec::default();
        loop {
            match at(i) {
                b'-' => s.left = true,
                b'+' => s.plus = true,
                b' ' => s.space = true,
                b'#' => s.alt = true,
                b'0' => s.zero = true,
                _ => break,
            }
            i += 1;
        }
        if at(i) == b'*' {
            let w = arg() as i32;
            if w < 0 {
                s.left = true;
            }
            s.width = w.unsigned_abs() as usize;
            i += 1;
        } else {
            while at(i).is_ascii_digit() {
                s.width = s.width * 10 + (at(i) - b'0') as usize;
                i += 1;
            }
        }
        if at(i) == b'.' {
            i += 1;
            let mut p = 0usize;
            if at(i) == b'*' {
                let v = arg() as i32;
                p = v.max(0) as usize;
                i += 1;
            } else {
                while at(i).is_ascii_digit() {
                    p = p * 10 + (at(i) - b'0') as usize;
                    i += 1;
                }
            }
            s.precision = Some(p);
        }
        // The size: how many bits of the slot are the argument, and whether a string is wide.
        let mut bits = 32;
        let mut wide = None;
        loop {
            match at(i) {
                b'h' => {
                    bits = if at(i + 1) == b'h' {
                        i += 1;
                        8
                    } else {
                        16
                    };
                    wide = Some(false);
                }
                b'l' => {
                    if at(i + 1) == b'l' {
                        i += 1;
                        bits = 64;
                    } else {
                        bits = 32; // a long is 32 bits in Windows
                    }
                    wide = Some(true);
                }
                b'w' => wide = Some(true),
                b'z' | b't' | b'j' => bits = 64,
                b'I' => {
                    if at(i + 1) == b'6' && at(i + 2) == b'4' {
                        i += 2;
                        bits = 64;
                    } else if at(i + 1) == b'3' && at(i + 2) == b'2' {
                        i += 2;
                        bits = 32;
                    } else {
                        bits = 64; // a size_t
                    }
                }
                _ => break,
            }
            i += 1;
        }
        let conversion = at(i);
        if conversion == 0 {
            break;
        }
        i += 1;
        let signed = |v: u64| -> (u64, bool) {
            let v = match bits {
                8 => v as i8 as i64,
                16 => v as i16 as i64,
                32 => v as i32 as i64,
                _ => v as i64,
            };
            (v.unsigned_abs(), v < 0)
        };
        let unsigned = |v: u64| -> u64 {
            match bits {
                8 => v as u8 as u64,
                16 => v as u16 as u64,
                32 => v as u32 as u64,
                _ => v,
            }
        };
        match conversion {
            b'd' | b'i' => {
                let (v, negative) = signed(arg());
                number(&mut out, v, negative, 10, false, b"", &s);
            }
            b'u' => number(&mut out, unsigned(arg()), false, 10, false, b"", &s),
            b'o' => number(&mut out, unsigned(arg()), false, 8, false, if s.alt { b"0" } else { b"" }, &s),
            b'x' => number(&mut out, unsigned(arg()), false, 16, false, if s.alt { b"0x" } else { b"" }, &s),
            b'X' => number(&mut out, unsigned(arg()), false, 16, true, if s.alt { b"0X" } else { b"" }, &s),
            b'p' => {
                let p = Spec { zero: true, width: 16, precision: None, left: false, ..s };
                number(&mut out, arg(), false, 16, true, b"", &p);
            }
            b'c' | b'C' => {
                let v = arg() as u16;
                let ch = if v < 0x80 { v as u8 } else { b'?' };
                if !s.left {
                    out.pad(b' ', s.width.saturating_sub(1));
                }
                out.put(ch);
                if s.left {
                    out.pad(b' ', s.width.saturating_sub(1));
                }
            }
            b's' | b'S' => {
                let is_wide = wide.unwrap_or(conversion == b'S');
                unsafe { string(&mut out, arg(), is_wide, None, &s) };
            }
            b'Z' => {
                // A counted string: Length (bytes), MaximumLength, then its Buffer at 8.
                let at = arg();
                let is_wide = wide.unwrap_or(false);
                if at == 0 {
                    unsafe { string(&mut out, 0, false, None, &s) };
                } else {
                    let length = unsafe { *(at as *const u16) } as usize;
                    let buffer = unsafe { *((at + 8) as *const u64) };
                    let units = if is_wide { length / 2 } else { length };
                    unsafe { string(&mut out, buffer, is_wide, Some(units), &s) };
                }
            }
            b'n' => {
                let _ = arg(); // never written to: a driver has no business asking
            }
            b'%' => out.put(b'%'),
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' | b'a' | b'A' => {
                let _ = arg();
                out.put(b'?');
            }
            other => {
                out.put(b'%');
                out.put(other);
            }
        }
    }
    out.len
}

/// `_vsnprintf(buffer, count, format, args)`: up to `count` bytes, a NUL after them only if there
/// is room; the length written, or -1 if the text did not fit.
///
/// # Safety
/// As [`format`], and `buffer` must have room for `count` bytes.
pub unsafe fn vsnprintf(buffer: *mut u8, count: usize, fmt: *const u8, args: *const u64) -> i32 {
    let buf = unsafe { core::slice::from_raw_parts_mut(buffer, count) };
    let len = unsafe { format(buf, fmt, args) };
    if len < count {
        buf[len] = 0;
        len as i32
    } else if len == count {
        len as i32 // all of it, and no room for the NUL: as the CRT does
    } else {
        -1
    }
}

/// `_TRUNCATE`: `_vsnprintf_s`'s count that means "as much as fits".
pub const TRUNCATE: usize = usize::MAX;

/// `_vsnprintf_s(buffer, size, count, format, args)`: at most `count` bytes (or as many as fit,
/// with `TRUNCATE`), always with a NUL after them; the length, or -1 if cut short. A text that does
/// not fit and was not asked to be cut gives an empty string and -1 (the CRT would also call its
/// handler of invalid parameters, which in the kernel has nothing to do).
///
/// # Safety
/// As [`format`], and `buffer` must have room for `size` bytes.
pub unsafe fn vsnprintf_s(buffer: *mut u8, size: usize, count: usize, fmt: *const u8, args: *const u64) -> i32 {
    if buffer.is_null() || size == 0 {
        return -1;
    }
    let buf = unsafe { core::slice::from_raw_parts_mut(buffer, size) };
    let limit = count.min(size - 1);
    let len = unsafe { format(&mut buf[..limit], fmt, args) };
    if len <= limit {
        buf[len] = 0;
        return len as i32;
    }
    if count == TRUNCATE || count < size {
        buf[limit] = 0;
        if count == TRUNCATE {
            return -1;
        }
        return limit as i32;
    }
    buf[0] = 0;
    -1
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use alloc::vec::Vec;

    fn run(fmt: &str, args: &[u64]) -> String {
        let mut f: Vec<u8> = fmt.bytes().collect();
        f.push(0);
        let mut buf = [0u8; 256];
        let n = unsafe { format(&mut buf, f.as_ptr(), args.as_ptr()) };
        String::from_utf8(buf[..n].to_vec()).unwrap()
    }

    #[test]
    fn numbers() {
        assert_eq!(run("%d %i %u", &[-5i64 as u64, 7, 0xffff_ffff]), "-5 7 4294967295");
        // An int is the low half of its slot.
        assert_eq!(run("%d", &[0xdead_0000_ffff_fffe]), "-2");
        assert_eq!(run("%x %X %#x %08X", &[255, 255, 255, 0xabc]), "ff FF 0xff 00000ABC");
        assert_eq!(
            run("%I64x %llu %Ix", &[0x1_0000_0000, u64::MAX, 0x0012_3456_789a]),
            "100000000 18446744073709551615 123456789a"
        );
        assert_eq!(run("%5d|%-5d|%+d|%05d", &[42, 42, 42, (-42i64) as u64]), "   42|42   |+42|-0042");
        assert_eq!(run("%.3d %hu %hhx", &[7, 0x1_0005, 0x1ff]), "007 5 ff");
        assert_eq!(run("%p", &[0xffff_8000_1234_5678]), "FFFF800012345678");
        assert_eq!(run("%*d|%-*d", &[4, 1, 3, 2]), "   1|2  ");
        assert_eq!(run("100%%", &[]), "100%");
    }

    #[test]
    fn strings() {
        let narrow = b"netkvm\0";
        let wide: Vec<u16> = "NetKVM-é\0".encode_utf16().collect();
        assert_eq!(run("[%s]", &[narrow.as_ptr() as u64]), "[netkvm]");
        assert_eq!(run("[%ws] [%S] [%ls]", &[wide.as_ptr() as u64; 3]), "[NetKVM-?] [NetKVM-?] [NetKVM-?]");
        assert_eq!(run("[%.3s] [%-8s] [%8s]", &[narrow.as_ptr() as u64; 3]), "[net] [netkvm  ] [  netkvm]");
        assert_eq!(run("%s", &[0]), "(null)");
        assert_eq!(run("%c%c%C", &[b'o' as u64, b'k' as u64, 0x21]), "ok!");
        // A UNICODE_STRING: Length 6 bytes (three units), MaximumLength, and its Buffer at 8.
        let mut us = [0u8; 16];
        us[..2].copy_from_slice(&6u16.to_le_bytes());
        us[2..4].copy_from_slice(&18u16.to_le_bytes());
        us[8..].copy_from_slice(&(wide.as_ptr() as u64).to_le_bytes());
        assert_eq!(run("<%wZ>", &[us.as_ptr() as u64]), "<Net>");
    }

    #[test]
    fn the_two_functions() {
        let f = b"%s=%d\0";
        let name = b"mtu\0";
        let args = [name.as_ptr() as u64, 1500];
        let mut buf = [0xaau8; 16];
        assert_eq!(unsafe { vsnprintf(buf.as_mut_ptr(), 16, f.as_ptr(), args.as_ptr()) }, 8);
        assert_eq!(&buf[..9], b"mtu=1500\0");
        // Too long for _vsnprintf: -1, and no NUL.
        let mut small = [0xaau8; 4];
        assert_eq!(unsafe { vsnprintf(small.as_mut_ptr(), 4, f.as_ptr(), args.as_ptr()) }, -1);
        assert_eq!(&small, b"mtu=");
        // _vsnprintf_s with _TRUNCATE: as much as fits, with its NUL, and -1.
        let mut small = [0xaau8; 4];
        assert_eq!(unsafe { vsnprintf_s(small.as_mut_ptr(), 4, TRUNCATE, f.as_ptr(), args.as_ptr()) }, -1);
        assert_eq!(&small, b"mtu\0");
        // Asked for no more than fits: all of it.
        let mut buf = [0xaau8; 16];
        assert_eq!(unsafe { vsnprintf_s(buf.as_mut_ptr(), 16, 15, f.as_ptr(), args.as_ptr()) }, 8);
        assert_eq!(&buf[..9], b"mtu=1500\0");
        // Asked for more than fits, without _TRUNCATE: an empty string and -1.
        let mut small = [0xaau8; 4];
        assert_eq!(unsafe { vsnprintf_s(small.as_mut_ptr(), 4, 10, f.as_ptr(), args.as_ptr()) }, -1);
        assert_eq!(small[0], 0);
    }
}
