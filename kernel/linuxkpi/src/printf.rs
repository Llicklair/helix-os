//! Linux's printk formats (Documentation/core-api/printk-formats.rst), as far as a driver uses
//! them: the level at the start (KERN_SOH and a digit), the C conversions (`d i u x X o c s p %`
//! with flags, width, precision and the lengths `hh h l ll z t`), and of Linux's own `%p`
//! extensions the MAC address (`%pM`, `%pm`) and IPv4's (`%pI4`). Any other `%p…` is the pointer
//! in 16 hex digits with no `0x`, as Linux writes it (`"at 0x%p"` brings its own), with its
//! extension's letters skipped. Linux hashes the pointers it prints so as not to tell where its own
//! memory is; these are the driver task's own addresses, and are written as they are.
//!
//! The arguments come as 64-bit words, in the order the C calling convention puts them; text is
//! read through `bytes`, which gives the bytes at an address (a C string up to its NUL).

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write;

/// The level a message says (0 to 7, as KERN_EMERG to KERN_DEBUG), if it says one, and its text.
pub fn format(
    fmt: &[u8],
    args: &mut dyn Iterator<Item = u64>,
    bytes: &dyn Fn(u64, usize) -> Vec<u8>,
) -> (Option<u8>, String) {
    let mut fmt = fmt;
    let mut level = None;
    while fmt.len() >= 2 && fmt[0] == 1 {
        if fmt[1].is_ascii_digit() {
            level = Some(fmt[1] - b'0');
        }
        fmt = &fmt[2..];
    }
    let mut out = String::new();
    let mut i = 0;
    let mut next = || args.next().unwrap_or(0);
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c != b'%' {
            out.push(c as char);
            continue;
        }
        let (mut left, mut zero, mut plus, mut space, mut alt) = (false, false, false, false, false);
        while i < fmt.len() {
            match fmt[i] {
                b'-' => left = true,
                b'0' => zero = true,
                b'+' => plus = true,
                b' ' => space = true,
                b'#' => alt = true,
                _ => break,
            }
            i += 1;
        }
        let number = |i: &mut usize, next: &mut dyn FnMut() -> u64| -> Option<usize> {
            if *i < fmt.len() && fmt[*i] == b'*' {
                *i += 1;
                return Some(next() as i32 as i64 as usize);
            }
            let start = *i;
            while *i < fmt.len() && fmt[*i].is_ascii_digit() {
                *i += 1;
            }
            core::str::from_utf8(&fmt[start..*i]).ok().and_then(|s| s.parse().ok())
        };
        let width = number(&mut i, &mut next).unwrap_or(0);
        let precision = if i < fmt.len() && fmt[i] == b'.' {
            i += 1;
            Some(number(&mut i, &mut next).unwrap_or(0))
        } else {
            None
        };
        let mut bits = 32;
        while i < fmt.len() && matches!(fmt[i], b'h' | b'l' | b'z' | b't' | b'j' | b'L' | b'q') {
            bits = match fmt[i] {
                b'h' if bits == 16 => 8,
                b'h' => 16,
                _ => 64,
            };
            i += 1;
        }
        let Some(&conversion) = fmt.get(i) else { break };
        i += 1;
        let pad = |out: &mut String, text: &str, numeric: bool| {
            let fill = width.saturating_sub(text.chars().count());
            if left {
                out.push_str(text);
                out.extend(core::iter::repeat_n(' ', fill));
            } else if zero && numeric {
                let (sign, digits) = match text.strip_prefix('-') {
                    Some(d) => ("-", d),
                    None => ("", text),
                };
                out.push_str(sign);
                out.extend(core::iter::repeat_n('0', fill));
                out.push_str(digits);
            } else {
                out.extend(core::iter::repeat_n(' ', fill));
                out.push_str(text);
            }
        };
        let unsigned = |v: u64| if bits == 64 { v } else { v & ((1u64 << bits) - 1) };
        let signed = |v: u64| match bits {
            8 => v as i8 as i64,
            16 => v as i16 as i64,
            32 => v as i32 as i64,
            _ => v as i64,
        };
        match conversion {
            b'%' => out.push('%'),
            b'd' | b'i' => {
                let v = signed(next());
                let mut t = String::new();
                if v >= 0 && plus {
                    t.push('+');
                } else if v >= 0 && space {
                    t.push(' ');
                }
                let _ = write!(t, "{v}");
                pad(&mut out, &t, true);
            }
            b'u' => pad(&mut out, &alloc::format!("{}", unsigned(next())), true),
            b'x' | b'X' | b'o' => {
                let v = unsigned(next());
                let mut t = String::new();
                match conversion {
                    b'x' => {
                        let _ = write!(t, "{}{v:x}", if alt && v != 0 { "0x" } else { "" });
                    }
                    b'X' => {
                        let _ = write!(t, "{}{v:X}", if alt && v != 0 { "0X" } else { "" });
                    }
                    _ => {
                        let _ = write!(t, "{}{v:o}", if alt && v != 0 { "0" } else { "" });
                    }
                }
                pad(&mut out, &t, true);
            }
            b'c' => pad(&mut out, &((next() as u8) as char).to_string(), false),
            b's' => {
                let at = next();
                let text = if at == 0 {
                    String::from("(null)")
                } else {
                    let raw = bytes(at, precision.unwrap_or(4096));
                    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                    String::from_utf8_lossy(&raw[..end.min(precision.unwrap_or(usize::MAX))]).into_owned()
                };
                pad(&mut out, &text, false);
            }
            b'p' => {
                let at = next();
                let ext = fmt.get(i).copied().unwrap_or(0);
                match ext {
                    b'M' | b'm' => {
                        i += 1;
                        if fmt.get(i) == Some(&b'R') || fmt.get(i) == Some(&b'F') {
                            i += 1;
                        }
                        let mac = bytes(at, 6);
                        let sep = if ext == b'M' { ":" } else { "" };
                        let t: Vec<String> = mac.iter().take(6).map(|b| alloc::format!("{b:02x}")).collect();
                        pad(&mut out, &t.join(sep), false);
                    }
                    b'I' if fmt.get(i + 1) == Some(&b'4') => {
                        i += 2;
                        let ip = bytes(at, 4);
                        let t: Vec<String> = ip.iter().take(4).map(|b| alloc::format!("{b}")).collect();
                        pad(&mut out, &t.join("."), false);
                    }
                    _ => {
                        while i < fmt.len() && fmt[i].is_ascii_alphanumeric() {
                            i += 1;
                        }
                        pad(&mut out, &alloc::format!("{at:016x}"), false);
                    }
                }
            }
            other => {
                out.push('%');
                out.push(other as char);
            }
        }
    }
    (level, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn run(fmt: &[u8], args: &[u64]) -> (Option<u8>, String) {
        let strings: Vec<(u64, &[u8])> =
            vec![(0x1000, b"eth0\0"), (0x2000, b"RealTek RTL8139\0"), (0x3000, &[0x52, 0x54, 0, 0x12, 0x34, 0x56])];
        let bytes = |at: u64, n: usize| -> Vec<u8> {
            strings.iter().find(|(a, _)| *a == at).map(|(_, b)| b[..n.min(b.len())].to_vec()).unwrap_or_default()
        };
        format(fmt, &mut args.iter().copied(), &bytes)
    }

    #[test]
    fn what_8139too_says_when_it_finds_its_card() {
        // rtl8139_init_one: netdev_info(dev, "%s at 0x%p, %pM, IRQ %d\n", ...), its text after the
        // device's prefix.
        let (level, text) = run(b"\x016%s at 0x%p, %pM, IRQ %d\n", &[0x2000, 0x5000_0000, 0x3000, 11]);
        assert_eq!(level, Some(6));
        assert_eq!(text, "RealTek RTL8139 at 0x0000000050000000, 52:54:00:12:34:56, IRQ 11\n");
    }

    #[test]
    fn the_c_conversions() {
        assert_eq!(run(b"%d %i %u", &[(-5i64) as u64, 7, 3_000_000_000]).1, "-5 7 3000000000");
        assert_eq!(run(b"%08x|%-4d|%4d|%#x", &[0xbeef, 3, 42, 255]).1, "0000beef|3   |  42|0xff");
        assert_eq!(run(b"%lu %lld %zx", &[u64::MAX, (-1i64) as u64, 0x1000]).1, "18446744073709551615 -1 1000");
        assert_eq!(run(b"%hhx %hx", &[0x1ff, 0x1ffff]).1, "ff ffff");
        assert_eq!(run(b"%s:%.3s:%s", &[0x1000, 0x2000, 0]).1, "eth0:Rea:(null)");
        assert_eq!(run(b"%c%c 100%%", &[b'o' as u64, b'k' as u64]).1, "ok 100%");
        assert_eq!(run(b"%*d|%-*d|", &[5, 42, 3, 7]).1, "   42|7  |");
    }

    #[test]
    fn linux_own_pointers() {
        assert_eq!(run(b"%pm", &[0x3000]).1, "525400123456");
        assert_eq!(run(b"%pS!", &[0xffff_8000]).1, "00000000ffff8000!");
    }
}
