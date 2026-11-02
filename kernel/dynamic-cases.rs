// The cases of hito N6.2 (docs/nucleo.md, fixed before building): Ubuntu's coreutils,
// dynamic, run from /usr/bin of the disk with Ubuntu's loader and glibc, the same on Hélix
// and on Linux (the same tree as its root). Both sides include this one file (helix-kernel's
// tests6.rs and linux-bench), write one line per case, and kernel/run.sh compares the lines
// byte for byte. The lines are written as linux-cases.rs writes N4's.

/// What a case gets as its standard input.
pub enum Input {
    Nothing,
    Bytes(&'static [u8]),
    /// 200 lines, from "línea 1" to "línea 200", as N4's case 16.
    Lines,
}

/// The environment of every case, N4's.
pub const ENV: &[&[u8]] = &[b"HOME=/", b"PATH=/bin"];

/// Where the programs are.
pub const BIN: &[u8] = b"/usr/bin/";

/// Each case: its arguments (the first is the program's name, in /usr/bin) and its input.
pub const CASES: &[(&[&[u8]], Input)] = &[
    (&[b"echo", b"hola,", "Hélix".as_bytes()], Input::Nothing),
    (&[b"cat", b"/disk/etc/os-release"], Input::Nothing),
    (&[b"cat", b"/disk/dir/a.txt", "/disk/dir/sub/señal.txt".as_bytes()], Input::Nothing),
    (&[b"cat"], Input::Lines),
    (&[b"wc", b"/disk/etc/os-release", b"/disk/dir/a.txt"], Input::Nothing),
    (&[b"wc", b"-c", b"/disk/data/random.bin"], Input::Nothing),
    (&[b"head", b"-n", b"3", b"/disk/etc/os-release"], Input::Nothing),
    (&[b"seq", b"-s", b",", b"1", b"3", b"30"], Input::Nothing),
    (&[b"tr", b"a-z", b"A-Z"], Input::Bytes(b"helix\n")),
    (&[b"basename", b"/usr/lib/helix/start.sh", b".sh"], Input::Nothing),
    (&[b"cat", b"/disk/no/such/file"], Input::Nothing),
    (&[b"true"], Input::Nothing),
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
fn escape(bytes: &[u8], w: &mut impl core::fmt::Write) -> core::fmt::Result {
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
    write!(w, "HELIX-DYN {n}")?;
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
