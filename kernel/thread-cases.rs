// The cases of hito N8.2 (docs/nucleo.md, fixed before building): BusyBox's sh, as in N7, runs
// each script as `sh -c SCRIPT` with argv[0] "sh", N4's environment and no standard input:
// Ubuntu's sort with threads (glibc's pthreads), and linux-check's threads (musl's) and local
// sockets. Both sides include this one file (helix-kernel's tests8.rs and linux-bench), write
// one line per case, and kernel/run.sh compares the lines byte for byte.

/// The environment of every case, N4's.
pub const ENV: &[&[u8]] = &[b"HOME=/", b"PATH=/bin"];

pub const SCRIPTS: &[&str] = &[
    "/usr/bin/sort --parallel=4 -S 64M /usr/share/helix/lines.txt | /usr/bin/sha256sum",
    "/usr/bin/sort -n --parallel=4 -S 64M /usr/share/helix/lines.txt | /usr/bin/head -n 4",
    "/usr/bin/sort -r --parallel=3 -S 64M /usr/share/helix/lines.txt | /usr/bin/head -n 3",
    "/usr/bin/linux-check threads",
    "/usr/bin/linux-check sockets",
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
    write!(w, "HELIX-MT {n} sh -c \"")?;
    escape(SCRIPTS[n - 1].as_bytes(), w)?;
    write!(w, "\": exit {code}; stdout \"")?;
    escape(stdout, w)?;
    write!(w, "\"; stderr \"")?;
    escape(stderr, w)?;
    w.write_char('"')
}
