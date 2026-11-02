// The cases of hito N4.1 and N4.2 (docs/nucleo.md, fixed before building): the same on
// Hélix and on Linux, because both sides include this one file (helix-kernel's tests4.rs
// and linux-bench). Each side runs them and writes one line per case; kernel/run.sh
// compares the lines, byte for byte.

/// What a case gets as its standard input.
pub enum Input {
    Nothing,
    Bytes(&'static [u8]),
    /// 200 lines, from "línea 1" to "línea 200".
    Lines,
}

/// The environment of every case.
pub const ENV: &[&[u8]] = &[b"HOME=/", b"PATH=/bin"];

/// Each case: its arguments (the first is the program's name) and its standard input.
pub const CASES: &[(&[&[u8]], Input)] = &[
    (&[b"busybox", b"echo", b"hola,", "Hélix".as_bytes()], Input::Nothing),
    (&[b"busybox", b"printf", b"%s %d %x %5.2f\\n", b"texto", b"42", b"255", b"3.14159"], Input::Nothing),
    (&[b"busybox", b"seq", b"1", b"3", b"30"], Input::Nothing),
    (&[b"busybox", b"expr", b"6", b"*", b"7"], Input::Nothing),
    (&[b"busybox", b"expr", b"2", b"+", b"2", b"=", b"5"], Input::Nothing),
    (&[b"busybox", b"false"], Input::Nothing),
    (&[b"busybox", b"sha256sum"], Input::Bytes(b"abc")),
    (&[b"busybox", b"sort"], Input::Bytes(b"pera\nmanzana\nuva\nhigo\n")),
    (&[b"busybox", b"wc"], Input::Bytes(b"uno dos tres\ncuatro\n")),
    (&[b"busybox", b"tr", b"a-z", b"A-Z"], Input::Bytes(b"helix\n")),
    (&[b"busybox", b"sed", b"s/o/0/g"], Input::Bytes(b"foo boo\n")),
    (&[b"busybox", b"awk", b"BEGIN { print 2^10, sqrt(2), 1/3 }"], Input::Nothing),
    (&[b"busybox", b"factor", b"1234567890"], Input::Nothing),
    (&[b"busybox", b"basename", b"/usr/lib/helix/start.sh", b".sh"], Input::Nothing),
    (&[b"busybox", b"nada"], Input::Nothing),
    (&[b"busybox", b"cat"], Input::Lines),
    (&[b"linux-check", b"uno", b"dos"], Input::Bytes(b"a b a c b a\n")),
];

/// The bytes of `input`, added to `out`.
pub fn input(input: &Input, out: &mut impl Extend<u8>) {
    match input {
        Input::Nothing => {}
        Input::Bytes(b) => out.extend(b.iter().copied()),
        Input::Lines => {
            for i in 1..=200u32 {
                out.extend("línea ".bytes());
                let mut digits = [0u8; 3];
                let mut n = i;
                let mut k = 3;
                while n > 0 {
                    k -= 1;
                    digits[k] = b'0' + (n % 10) as u8;
                    n /= 10;
                }
                out.extend(digits[k..].iter().copied());
                out.extend([b'\n']);
            }
        }
    }
}

/// Bytes as text: printable ASCII as it is (but `"` and `\`), anything else as \xNN.
pub fn escape(bytes: &[u8], w: &mut impl core::fmt::Write) -> core::fmt::Result {
    for &b in bytes {
        if (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\' {
            w.write_char(b as char)?;
        } else {
            write!(w, "\\x{b:02x}")?;
        }
    }
    Ok(())
}

/// Case `n` as one line: what ran, how it ended and all it wrote.
pub fn line(n: usize, code: u64, stdout: &[u8], stderr: &[u8], w: &mut impl core::fmt::Write) -> core::fmt::Result {
    write!(w, "HELIX-CASE {n}")?;
    for arg in CASES[n - 1].0 {
        w.write_char(' ')?;
        escape(arg, w)?;
    }
    write!(w, ": exit {code}; stdout \"")?;
    escape(stdout, w)?;
    write!(w, "\"; stderr \"")?;
    escape(stderr, w)?;
    w.write_char('"')
}
