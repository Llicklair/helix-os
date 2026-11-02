// The cases of mejora 7 (docs/helixfs.md, fixed before writing the code): what is written is
// kept on the disk. A chain of three boots of one disk, m7.img (kernel/m7.sh), P1 to P3, never
// made again between them. Each script runs as `sh -c SCRIPT` with BusyBox's sh from that disk
// (/bin/sh, a link to /usr/bin/busybox), argv[0] "sh", N4's environment and no standard input,
// in /. helix-kernel's tests_m7.rs includes this one file.

/// The environment of every script, N4's.
pub const ENV: &[&[u8]] = &[b"HOME=/", b"PATH=/bin"];

/// What each boot writes and keeps: P1 the first four, P2 the fifth, P3 the sixth.
pub const WRITES: &[&str] = &[
    "mkdir -p /keep/d/e && echo hola > /keep/a.txt && echo adiós >> /keep/a.txt && seq 1 30000 > /keep/d/e/n.txt && : > /keep/vacío && ln -s ../a.txt /keep/d/l && sync",
    "cp /usr/bin/busybox /keep/bb && chmod 700 /keep/bb && dd if=/disk/data/random.bin of=/keep/r.bin bs=4096 count=300 2>/dev/null && sync",
    "echo cambiado >> /disk/dir/a.txt && rm /disk/dir/sub/señal.txt && mv /disk/etc/os-release /keep/os-release && sync",
    "/usr/bin/linux-check fsync /keep/f.bin",
    "echo otra >> /keep/a.txt && rm -r /keep/d && dd if=/keep/n.txt of=/keep/r.bin bs=4096 seek=10 count=5 conv=notrunc 2>/dev/null && mv /keep/x.txt /keep/y/x.txt && sync",
    "echo tres >> /keep/a.txt && mkdir /keep/z && cp /keep/y/z /keep/z/z && sync",
];

/// Which of WRITES boot `boot` (1 to 3) runs.
pub fn writes_of(boot: u64) -> core::ops::Range<usize> {
    match boot {
        1 => 0..4,
        2 => 4..5,
        _ => 5..6,
    }
}

/// P1: the change X, not kept by itself. Its commit is cut after its request j, for every j
/// from 1 to its last (criterion C3 a).
pub const CUT_IN_BOOT: &str =
    "seq 1 100000 > /keep/x.txt && mkdir /keep/y && echo y > /keep/y/z && rm /keep/vacío && mv /keep/d/e/n.txt /keep/n.txt";

/// P2: the change C, whose commit the power goes off in the middle of (C3 b), after its
/// request CUT_AT: never kept.
pub const CUT_FOR_REAL: &str = "seq 1 150000 > /keep/c.txt && rm /keep/bb";
pub const CUT_AT: u64 = 5;

/// What a boot sees of the disk: the name, type and permissions of everything under /keep,
/// /disk/dir and /disk/etc, the size and SHA-256 of each file, and where each link points.
pub const LOOK: &str = "cd /; find /keep /disk/dir /disk/etc | sort | xargs stat -c '%n %F %a'; find /keep /disk/dir /disk/etc -type f | sort | xargs stat -c '%n %s'; find /keep /disk/dir /disk/etc -type f | sort | xargs sha256sum; for l in $(find /keep /disk/dir /disk/etc -type l | sort); do echo \"$l -> $(readlink $l)\"; done";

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

/// A script that wrote, as one line: what ran, how it ended and all it said.
pub fn line(n: usize, code: u64, stdout: &[u8], stderr: &[u8], w: &mut impl core::fmt::Write) -> core::fmt::Result {
    write!(w, "HELIX-KEEP-WRITE {n} sh -c \"")?;
    escape(WRITES[n - 1].as_bytes(), w)?;
    write!(w, "\": exit {code}; stdout \"")?;
    escape(stdout, w)?;
    write!(w, "\"; stderr \"")?;
    escape(stderr, w)?;
    w.write_char('"')
}

/// One line of what LOOK said, as `HELIX-KEEP <when> <line>`: kernel/m7.sh compares, without
/// `<when>`, a boot's "start" lines with the "end" lines of the boot before.
pub fn look_line(when: &str, text: &[u8], w: &mut impl core::fmt::Write) -> core::fmt::Result {
    write!(w, "HELIX-KEEP {when} ")?;
    escape(text, w)
}
