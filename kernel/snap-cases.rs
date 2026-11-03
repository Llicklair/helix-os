// The cases of mejora 8 (docs/helixfs.md, fixed before writing the code): snapshots. A chain
// of three boots of one disk, m8.img, in helixfs version 3 (kernel/m8.sh), S1 to S3, never made
// again between them. Each script runs as `sh -c SCRIPT` with BusyBox's sh from that disk, as
// mejora 7's (keep-cases.rs, whose LOOK says what a boot sees). helix-kernel's tests_m8.rs
// includes this one file.

/// S1: the state A, kept with sync: folders in /keep, files, 1 MiB of random.bin, a link, and
/// a change in /disk/dir.
pub const SCRIPT_A: &str = "mkdir -p /keep/a/b/c /keep/vacía && echo uno > /keep/a/uno.txt && seq 1 3 > /keep/a/b/tres.txt && dd if=/disk/data/random.bin of=/keep/a/b/c/mega.bin bs=65536 count=16 2>/dev/null && ln -s ../uno.txt /keep/a/b/enlace && echo añadido >> /disk/dir/a.txt && sync";

/// S1, after the snapshot `uno`: the state B, which changes nearly all of A, kept with sync:
/// files changed, removed and renamed, a whole folder removed, and a copy of BusyBox (2 MB).
pub const SCRIPT_B: &str = "echo cambiado > /keep/a/uno.txt && rm -r /keep/a/b/c && mv /keep/a/b/tres.txt /keep/a/tres.txt && rmdir /keep/vacía && rm /disk/dir/sub/señal.txt && cp /usr/bin/busybox /keep/bb && echo nuevo > /keep/nuevo.txt && sync";

/// S1, what a commit of 1 MiB costs, against what the snapshots cost: written, then kept
/// (measured), then removed and kept again, so that S1 ends in the state B.
pub const MEASURE_WRITE: &str = "dd if=/disk/data/random.bin of=/keep/medida.bin bs=65536 count=16 2>/dev/null";
pub const MEASURE_REMOVE: &str = "rm /keep/medida.bin && sync";

/// S2 ends with the power cut in the middle of SNAPSHOT `tres`, after its request CUT_AT.
pub const CUT_AT: u64 = 2;
