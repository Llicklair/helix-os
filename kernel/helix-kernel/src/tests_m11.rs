//! The boot test of mejora 11 (docs/nucleo.md): a cache of the disk's blocks in the file
//! server. In the normal boots, with the sealed disk: C1 and C2 (an open, a read of a byte and
//! a close of /disk/dir/a.txt, cheaper and without the driver), C4 (N11 in this boot), C5
//! (health) and C6 (measured). In the boot of a disk that can be written (kernel/m11.sh, with
//! the boot file m11.boot), only C3: what is written is read back as it was last written.

use crate::sched::{self, Personality};
use crate::storage::protocol::op;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ask, cold, disk_info, ok, sh, text, told};
use crate::{files, heap, immune, memory, storage};

const NAMES: [&str; 6] =
    ["cheaper", "without the disk", "what is written, up to date", "the seal still holds", "health", "measured"];

/// C1: what an open, a read of a byte and a close may cost at most, in cycles.
const MOST: u64 = 450_000;

/// C1 and C2: the measured command; and its warm-up, before (docs/nucleo.md).
const ABRE: &str = "/usr/bin/linux-check abre 1000 /disk/dir/a.txt";
const WARM: &str = "/usr/bin/linux-check abre 10 /disk/dir/a.txt && /usr/bin/true";
/// C5: /usr/bin/true from the disk, 100 times.
const TRUES: &str = "i=0; while [ $i -lt 100 ]; do /usr/bin/true || exit 1; i=$((i + 1)); done";

/// C3: what `linux-check reescribe` says when it reads back what it wrote, each time.
const REWRITTEN: &str = "reescribe /tmp/m11.txt: \"uno\" 2000 times, 8000 bytes, fsync: read back the same
reescribe /tmp/m11.txt: \"dos\" 3 times, 12 bytes, fsync: read back the same
reescribe /tmp/m11.txt: \"tres\" 3000 times, 15000 bytes, fsync: read back the same";

/// What the cache says of itself (fs-protocol.rs, CACHE).
#[derive(Clone, Copy, Default)]
struct Counts {
    hits: u64,
    misses: u64,
    stored: u64,
    emptied: u64,
    asks: u64,
    held: u64,
    most: u64,
}

fn counts() -> Counts {
    let (n, data) = ask(op::CACHE, 56);
    if n != 56 {
        return Counts::default();
    }
    let v = |i: usize| u64::from_le_bytes(data[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]));
    Counts { hits: v(0), misses: v(1), stored: v(2), emptied: v(3), asks: v(4), held: v(5), most: v(6) }
}

/// The cycles `abre` says each open and close took.
pub(crate) fn cycles_of(out: &str) -> u64 {
    out.rsplit_once(", ").and_then(|(_, c)| c.strip_suffix(" cycles each")).and_then(|c| c.parse().ok()).unwrap_or(0)
}

/// The normal boots; `n11`, whether N11's checks of this boot all passed (C4).
pub fn run(r: &mut Report, n11: bool) {
    if !storage::started() {
        for n in [1, 2, 4, 5, 6] {
            r.check("M11", n, NAMES[n as usize - 1], false, format_args!("the disk did not start (N5)"));
        }
        return;
    }
    immune::stop(Personality::Linux);
    let warm = sh(WARM).code() == 0;
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    // Only numbers are kept of each command, on the stack: what it said is let go before the
    // heap is measured again.
    let c0 = counts();
    let (fine, cycles) = {
        let abre = sh(ABRE);
        let said = text(&abre.stdout);
        (said.starts_with("abre: 1000 of 1000 times /disk/dir/a.txt, "), cycles_of(said))
    };
    let c1 = counts();
    let trues = sh(TRUES).code() == 0;
    let c2 = counts();
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let (tasks, unreaped) = sched::linux_tasks();

    r.check("M11", 1, NAMES[0], fine && cycles > 0 && cycles <= MOST, format_args!(
        "`{ABRE}`, after a warm-up (`{WARM}`, {}): {cycles} cycles each, at most {MOST} ({}); 1000 of 1000 opened and read ({})",
        ok(warm), ok(cycles > 0 && cycles <= MOST), ok(fine)));
    let asked = c1.asks.saturating_sub(c0.asks);
    r.check("M11", 2, NAMES[1], c1.most > 0 && asked == 0, format_args!(
        "over the whole command (sh, loading linux-check and its 1000 rounds), the file server asked the driver {asked} time(s); the cache found {} block(s) and did not find {}",
        c1.hits.saturating_sub(c0.hits), c1.misses.saturating_sub(c0.misses)));
    r.check("M11", 4, NAMES[3], n11, format_args!(
        "N11.1, N11.4, N11.5 and N11.6 in this boot, with the cache, all passed ({}); N11.2 and N11.3 (a disk the host changed) in kernel/n11.sh's boots",
        ok(n11)));
    let healthy = warm
        && trues
        && frames_after == frames_before
        && heap_after == heap_before
        && c2.most == 2048
        && c2.held <= c2.most
        && tasks == 0
        && unreaped == 0;
    r.check("M11", 5, NAMES[4], healthy, format_args!(
        "after C1's command and `/usr/bin/true` 100 times from the disk ({}): free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes; the cache holds {} of {} blocks; Linux tasks left {tasks} running and {unreaped} not reaped",
        ok(trues), c2.held, c2.most));
    r.check("M11", 6, NAMES[5], cycles > 0 && c2.most > 0, format_args!(
        "in cycles, an open, a read of a byte and a close of /disk/dir/a.txt by `abre`: {cycles} on Hélix (mejora 10's, without the cache: 4.45 to 4.62 million); Linux's by kernel/run.sh, this emulated machine; in this boot so far, the cache found {} blocks and did not find {}, took {} in, was emptied {} time(s), and the file server asked the driver {} time(s)",
        c2.hits, c2.misses, c2.stored, c2.emptied, c2.asks));
}

/// Whether this is the boot of a disk that can be written (kernel/m11.sh): C3 alone.
pub fn written_boot() -> bool {
    files::get("m11.boot").is_some()
}

/// C3: `linux-check reescribe` writes /tmp/m11.txt, keeps it with fsync and reads it back,
/// three times; then a cold read of the disk, without the cache. kernel/m11.sh reads the image
/// on the host after.
pub fn written(r: &mut Report) {
    kprintln!("HELIX-KERNEL: M11: the boot of a disk that can be written (mejora 11, kernel/m11.sh)");
    immune::stop(Personality::Linux);
    if let Err(why) = storage::start() {
        r.check("M11", 3, NAMES[2], false, format_args!("the disk did not start: {why}"));
        return;
    }
    // The driver's self-test reads the whole disk first, as in mejora 7's boots.
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let c0 = counts();
    let ran = sh("/usr/bin/linux-check reescribe /tmp/m11.txt");
    let c1 = counts();
    let c = cold();
    let live = disk_info();
    let disk_ok =
        live.writable == 1 && c.good == 1 && c.generation == live.generation && c.table_sha256 == live.table_sha256;
    let said_ok = text(&ran.stdout) == REWRITTEN && ran.code() == 0;
    r.check("M11", 3, NAMES[2], said_ok && disk_ok && c1.most > 0, format_args!(
        "linux-check reescribe: {:?}, exit {} ({}); meanwhile the cache found {} block(s), did not find {}, took {} in, and the file server asked the driver {} time(s); the cold read of the disk (CHECK, without the cache): {} ({}); the host reads the image after (kernel/m11.sh)",
        text(&ran.stdout).replace('\n', "; "),
        ran.code(),
        ok(said_ok),
        c1.hits.saturating_sub(c0.hits),
        c1.misses.saturating_sub(c0.misses),
        c1.stored.saturating_sub(c0.stored),
        c1.asks.saturating_sub(c0.asks),
        told(&c),
        ok(disk_ok)));
}
