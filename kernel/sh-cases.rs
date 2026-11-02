// The cases of hito N7.2 (docs/nucleo.md, fixed before building): BusyBox's sh, N4's (at
// /busybox on Linux), runs each script as `sh -c SCRIPT`, with argv[0] "sh", N4's environment
// and no standard input, and has to give the same on Hélix as on Linux (the same tree as its
// root). Both sides include this one file (helix-kernel's tests7.rs and linux-bench), write
// one line per case, and kernel/run.sh compares the lines byte for byte. The lines are
// written as dynamic-cases.rs writes N6's.

/// The environment of every case, N4's.
pub const ENV: &[&[u8]] = &[b"HOME=/", b"PATH=/bin"];

pub const SCRIPTS: &[&str] = &[
    "echo hola | /usr/bin/tr a-z A-Z",
    "/usr/bin/cat /disk/etc/os-release | /usr/bin/head -n 2 | /usr/bin/tr a-z A-Z",
    "x=$(/usr/bin/echo dentro); echo \"fuera: $x\"",
    "/usr/bin/yes | /usr/bin/head -n 3",
    "/usr/bin/sleep 5 & kill $!; wait $!; echo $?",
    "trap \"echo atrapada\" USR1; kill -USR1 $$; echo después",
    "exec /usr/bin/echo reemplazado",
    "/usr/bin/cat /disk/no/such/file 2>&1 | /usr/bin/tr a-z A-Z",
    "/disk/etc/os-release; echo $?",
    "/usr/bin/false || echo no; /usr/bin/true && echo sí",
    "for i in 1 2 3; do /usr/bin/seq -s , 1 $i; done",
    "/usr/bin/cat /disk/data/random.bin | /usr/bin/wc -c",
];

/// N7.6: fork, execve and wait4 of /usr/bin/true from sh, LOOPS times.
pub const LOOP: &str = "i=0; while [ $i -lt 100 ]; do /usr/bin/true; i=$((i+1)); done";
pub const LOOPS: u64 = 100;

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
    write!(w, "HELIX-SH {n} sh -c \"")?;
    escape(SCRIPTS[n - 1].as_bytes(), w)?;
    write!(w, "\": exit {code}; stdout \"")?;
    escape(stdout, w)?;
    write!(w, "\"; stderr \"")?;
    escape(stderr, w)?;
    w.write_char('"')
}
