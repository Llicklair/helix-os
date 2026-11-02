// The cases of hito N9.1 (docs/nucleo.md, fixed before building): what Wine asks of Linux.
// BusyBox's sh, N4's (at /bin/sh, a link to it on the disk), runs each script as
// `sh -c SCRIPT`, with argv[0] "sh", N4's environment and no standard input, in /tmp, emptied
// before each case (on Linux, a tmpfs). Both sides include this one file (helix-kernel's
// tests9.rs and linux-bench), write one line per case, and kernel/run.sh compares the lines
// byte for byte.

/// The environment of every case, N4's.
pub const ENV: &[&[u8]] = &[b"HOME=/", b"PATH=/bin"];

/// Where the scripts run, emptied before each.
pub const DIR: &str = "/tmp";

pub const SCRIPTS: &[&str] = &[
    "echo hola > a; echo adiós >> a; cat a; wc -c a",
    "mkdir -p d/e/f; touch d/e/f/x d/y; ls -R d",
    "seq 1 20000 > n; sha256sum n; mv n m; ls; rm m; ls; echo fin",
    "ln -s ../a d/l 2>&1; echo uno > a; mkdir d; ln -s ../a d/l; readlink d/l; cat d/l; ls d; test -L d/l && echo enlace",
    "mkdir w; cd w; pwd; echo dentro > f; cd ..; cat w/f; cd /tmp/w && pwd",
    "cp /disk/etc/os-release o; sha256sum o /disk/etc/os-release; cmp o /disk/etc/os-release && echo iguales",
    "echo 1 > p; chmod 600 p; stat -c '%a %s' p; truncate -s 3 p 2>&1; stat -c '%s' p; rm p; cat p 2>&1; echo $?",
    "/usr/bin/linux-check shared",
    "/usr/bin/linux-check altstack",
    "/usr/bin/linux-check gs",
    "/usr/bin/linux-check unixpath",
    "/usr/bin/linux-check spawn",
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
    write!(w, "HELIX-FILES {n} sh -c \"")?;
    escape(SCRIPTS[n - 1].as_bytes(), w)?;
    write!(w, "\": exit {code}; stdout \"")?;
    escape(stdout, w)?;
    write!(w, "\"; stderr \"")?;
    escape(stderr, w)?;
    w.write_char('"')
}
