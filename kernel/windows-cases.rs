// The cases of hito N10.1 (docs/nucleo.md, fixed before building): Windows programs that are
// not ours, unmodified, on Wine. Each runs as `wine64 PROGRAM ARGS` (Ubuntu's Wine 9.0), user
// 1000, in DIR, with ENV and (but case 1) no standard input, in a session of Wine started before
// them (`wineserver -p`, then the warm-up). Both sides include this one file (helix-kernel's
// tests10.rs and linux-bench), write one line per case, and kernel/run.sh compares the lines
// byte for byte with each other and with Windows 10's (kernel/windows10.txt, fixed with these
// cases: the same programs on the Windows 10 of the machine they were fixed on).

/// The environment of every Windows program, and of Wine.
pub const ENV: &[&[u8]] = &[
    b"HOME=/wine",
    b"PATH=/bin",
    b"WINEPREFIX=/wine/pfx",
    b"WINEDEBUG=-all",
    b"HELIX_CASO=nueve",
];

/// Where they run (on the disk: f.txt, 12 bytes, "hola H\xc3\xa9lix\n").
pub const DIR: &str = "/w/run";

/// Wine, its server, and what starts a session: the server kept up, then a first program.
pub const WINE: &str = "/usr/lib/wine/wine64";
pub const SERVER: &str = "/usr/lib/wine/wineserver";
pub const WARM_UP: &[&str] = &["../windows-check.exe", "child"];

/// Case 1's standard input.
pub const INPUT: &[u8] = b"uno dos tres\ncuatro\n";

/// Each case: the Windows program (from DIR) and its arguments.
pub const CASES: &[&[&str]] = &[
    &["../windows-check.exe", "uno", "dos tres"],
    &["../busybox.exe", "sha256sum", "f.txt"],
    &["../busybox.exe", "sh", "-c", "echo hola | tr a-z A-Z"],
    &["../busybox.exe", "sh", "-c", "seq 1 5 | wc -l"],
    &["../busybox.exe", "ls"],
    &["../busybox.exe", "printf", "%s %d %x\\n", "texto", "42", "255"],
    &["../busybox.exe", "sh", "-c", "mkdir d; echo uno > d/a; cat d/a; rm -r d; echo $?"],
    &["../busybox.exe", "expr", "6", "+", "36"],
    &["../busybox.exe", "sh", "-c", "x=$(echo dentro); echo fuera: $x"],
    &["../busybox.exe", "wc", "-c", "f.txt"],
    &["../busybox.exe", "sh", "-c", "for i in 1 2 3; do echo $i; done | sort -r"],
    &["../busybox.exe", "cat", "nada"],
];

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
    write!(w, "HELIX-WIN {n}")?;
    for arg in CASES[n - 1] {
        w.write_str(" \"")?;
        escape(arg.as_bytes(), w)?;
        w.write_char('"')?;
    }
    write!(w, ": exit {code}; stdout \"")?;
    escape(stdout, w)?;
    write!(w, "\"; stderr \"")?;
    escape(stderr, w)?;
    w.write_char('"')
}
