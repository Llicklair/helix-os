// The cases of hito N5.3 (docs/nucleo.md, fixed before building): BusyBox reading the
// disk's files, the same on Hélix (from its disk, through the file server) and on Linux
// (the same tree in its initramfs). Both sides include this one file (helix-kernel's
// tests5.rs and linux-bench), write one line per case, and kernel/run.sh compares the
// lines byte for byte. The lines are written as linux-cases.rs writes N4's.

/// The environment of every case.
pub const ENV: &[&[u8]] = &[b"HOME=/", b"PATH=/bin"];

/// Each case: its arguments (the first is the program's name). No standard input.
pub const CASES: &[&[&[u8]]] = &[
    &[b"busybox", b"cat", b"/disk/etc/os-release"],
    &[b"busybox", b"wc", b"-c", b"/disk/data/random.bin"],
    &[b"busybox", b"sha256sum", b"/disk/data/random.bin"],
    &[b"busybox", b"head", b"-n", b"3", b"/disk/etc/os-release"],
    &[b"busybox", b"ls", b"-R", b"/disk/dir"],
    &[b"busybox", b"stat", b"-c", b"%n %s %a %u %g %h %F", b"/disk/dir/a.txt", "/disk/dir/sub/señal.txt".as_bytes()],
    &[b"busybox", b"cat", "/disk/dir/sub/señal.txt".as_bytes()],
    &[b"busybox", b"cat", b"/disk/no/such/file"],
    &[b"busybox", b"grep", b"-c", b"ID", b"/disk/etc/os-release"],
    &[b"busybox", b"wc", b"-l", b"/disk/etc/os-release", b"/disk/dir/a.txt"],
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
    write!(w, "HELIX-DISK {n}")?;
    for arg in CASES[n - 1] {
        w.write_char(' ')?;
        escape(arg, w)?;
    }
    write!(w, ": exit {code}; stdout \"")?;
    escape(stdout, w)?;
    write!(w, "\"; stderr \"")?;
    escape(stderr, w)?;
    w.write_char('"')
}
