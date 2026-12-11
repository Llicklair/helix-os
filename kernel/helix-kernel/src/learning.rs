//! The first boot learns this machine's self (docs/nucleo.md, N14.3), as Hélix Live's hito C did
//! on Linux: "cada máquina tiene que aprender lo suyo".
//!
//! In the boot a person uses (startup.rs, before the system's services start, so that their start
//! is part of the self), `start` looks on the data volume for what an earlier boot learned:
//! - there, in `/home/.helix/immune/{linux,helix}` (user 0, 0600): both engines watch with it from
//!   the first call;
//! - not there: both engines learn, within a budget (helix-immune's `Recorder`). A kernel thread
//!   waits for the first person to enter (login.rs), counts `LEARN_SECS` of their use, then trains
//!   and calibrates each engine, keeps what it learned on the data volume, and watches.
//!
//! The law needs no learning: it holds from the first moment either way. Without a data volume
//! (a test's machine), what is learned holds for this boot only.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use helix_immune::Settings;

use crate::immune;
use crate::memory;
use crate::sched::{self, Personality};
use crate::storage;
use crate::trap::TICKS;

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// Seconds of a person's use learned after they first enter.
pub const LEARN_SECS: u64 = 120;
/// A long-lived task's trace closes every this many calls (recorder.rs).
const SEGMENT: usize = 8_192;
/// Calls kept by each engine while learning, at most: 1 MiB each, of a 64 MiB heap. The kernel
/// also stops keeping them if its heap runs low (immune.rs, `HEAP_RESERVE`).
const BUDGET: usize = 1 << 19;
/// What a task that is still alive at the end must have done to be learned from.
const MIN_OPEN: usize = 200;
const DIR: &[u8] = b"/home/.helix/immune";
const PERSONALITIES: [(Personality, &[u8]); 2] =
    [(Personality::Linux, b"/home/.helix/immune/linux"), (Personality::Helix, b"/home/.helix/immune/helix")];

/// Where the first boot's learning is (procfs.rs): off (not the person's boot), loaded (watching
/// with what an earlier boot learned), waiting (for a person to enter), counting, training, done.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum State {
    Off,
    Loaded,
    Waiting,
    Counting,
    Training,
    Done,
}

static STATE: AtomicU8 = AtomicU8::new(State::Off as u8);
/// The tick the learning ends at, once a person entered (0 before).
static UNTIL: AtomicU64 = AtomicU64::new(0);
static THREAD: AtomicU64 = AtomicU64::new(0);
/// Nothing was kept on the data volume: this is the machine's first boot (N21: the boot watch).
static FIRST: AtomicBool = AtomicBool::new(false);

pub fn state() -> State {
    match STATE.load(Ordering::SeqCst) {
        1 => State::Loaded,
        2 => State::Waiting,
        3 => State::Counting,
        4 => State::Training,
        5 => State::Done,
        _ => State::Off,
    }
}

fn set(s: State) {
    STATE.store(s as u8, Ordering::SeqCst);
}

pub fn name(s: State) -> &'static str {
    match s {
        State::Off => "off",
        State::Loaded => "loaded",
        State::Waiting => "waiting",
        State::Counting => "counting",
        State::Training => "training",
        State::Done => "done",
    }
}

/// Whether this is the machine's first boot: nothing kept from an earlier one, so the engines learn
/// by design (slots.rs: such a boot comes up well while learning). False when something was kept but
/// cannot be read: a version that loses what was learned does not come up well.
pub fn first_boot() -> bool {
    FIRST.load(Ordering::SeqCst)
}

/// Seconds of learning left, while counting.
pub fn left() -> u64 {
    let until = UNTIL.load(Ordering::SeqCst);
    if state() != State::Counting || until == 0 {
        return 0;
    }
    until.saturating_sub(TICKS.load(Ordering::Relaxed)).div_ceil(SECOND)
}

/// The settings both engines learn and watch with: the lab's, stricter above `log` (N14.4: a
/// person's desktop has no false alarm above it). The first development boot (2026-12-03) took
/// WebKitNetworkProcess to `watch` for one call at 3.0 bits (threshold 2.9): with the lab's
/// evidence, `watch` takes a single call, and 2 % of the normal traces may reach it. Here `watch`
/// takes 10 calls in a row and 0.5 %, `limit` 30 and `isolate` 60: an attack is sustained (a
/// reverse shell's sequence again and again), a desktop's blip is not.
pub fn settings() -> Settings {
    // A first boot learns two minutes: too few traces for these rates, so the thresholds are
    // widened past the largest peak seen (docs/nucleo.md, N14: fs and virtio-blk were limited for
    // a tenth of a bit above it).
    Settings {
        evidence: [1, 10, 30, 60],
        false_rate: [0.05, 0.005, 0.001, 0.0005],
        widen_when_few: true,
        ..Settings::default()
    }
}

/// In the person's boot, before the system's services: watch with what was learned, or learn.
pub fn start() {
    let (mut loaded, mut kept) = (0, 0);
    for (p, path) in PERSONALITIES {
        match read(path).map(|bytes| immune::watch_saved(p, &bytes, settings().window)) {
            Some(Ok(programs)) => {
                loaded += 1;
                kept += 1;
                kprintln!("HELIX-IMMUNE: {p:?}: watching with what this machine learned ({programs} programs)");
            }
            Some(Err(why)) => {
                kept += 1;
                kprintln!("HELIX-IMMUNE: {p:?}: what was kept cannot be read ({why:?}): learning again");
            }
            None => {}
        }
    }
    if loaded == PERSONALITIES.len() {
        set(State::Loaded);
        return;
    }
    FIRST.store(kept == 0, Ordering::SeqCst);
    // Both learn again, together: one engine's self without the other's would be half a machine.
    for (p, _) in PERSONALITIES {
        immune::learn_within(p, SEGMENT, BUDGET);
    }
    set(State::Waiting);
    kprintln!("HELIX-IMMUNE: the first boot: learning this machine's self, {LEARN_SECS} s after a person enters");
    if let Some(t) = sched::spawn_kernel("learning", keeper, 0, false) {
        THREAD.store(t, Ordering::SeqCst);
    }
}

/// A person (`uid` 1000 or above) entered (login.rs): the count starts, the first time.
pub fn entered(uid: u32) {
    if uid >= 1000 && state() == State::Waiting {
        UNTIL.store(TICKS.load(Ordering::Relaxed) + LEARN_SECS * SECOND, Ordering::SeqCst);
        set(State::Counting);
        if let t @ 1.. = THREAD.load(Ordering::SeqCst) {
            sched::wake_thread(t);
        }
    }
}

extern "sysv64" fn keeper(_: u64) -> ! {
    while state() == State::Waiting {
        sched::nap(10 * SECOND, || state() != State::Waiting);
    }
    while TICKS.load(Ordering::Relaxed) < UNTIL.load(Ordering::SeqCst) {
        sched::nap(SECOND, || false);
    }
    set(State::Training);
    let heap = crate::heap::free_bytes();
    // Both engines are trained, what they learned is kept, and only then do they watch: keeping
    // it is the kernel's own act, which the engines are not to judge (immune::trained; the law
    // blocks all the while).
    let mut kept = Vec::new();
    let mut ready = Vec::new();
    for (p, path) in PERSONALITIES {
        let (calls, full) = immune::learning_kept(p).unwrap_or((0, false));
        match immune::trained(p, &settings(), MIN_OPEN) {
            Ok((engine, traces)) => {
                kprintln!(
                    "HELIX-IMMUNE: {p:?}: learned {calls} calls in {traces} traces{}",
                    if full { " (the budget was reached: the oldest of the newest made room)" } else { "" }
                );
                kept.push((path, immune::encoded(&engine)));
                ready.push((p, engine));
            }
            Err(why) => kprintln!("HELIX-IMMUNE: {p:?}: {why}"),
        }
    }
    kprintln!(
        "HELIX-IMMUNE: heap free {} KiB before training, {} KiB after",
        heap / 1024,
        crate::heap::free_bytes() / 1024
    );
    if storage::data_volume() {
        mkdir(b"/home/.helix");
        mkdir(DIR);
        let mut all = true;
        for (path, bytes) in &kept {
            all &= write(path, bytes);
        }
        sync();
        kprintln!(
            "HELIX-IMMUNE: what was learned is kept in /home/.helix/immune{}",
            if all { "" } else { " (not all of it)" }
        );
    } else {
        kprintln!("HELIX-IMMUNE: no data volume: what was learned holds for this boot only");
    }
    for (p, engine) in ready {
        immune::begin_watching(p, engine);
        kprintln!("HELIX-IMMUNE: {p:?}: watching");
    }
    set(State::Done);
    loop {
        sched::nap(3600 * SECOND, || false);
    }
}

/// The whole file at `path` of the data volume, if there.
fn read(path: &[u8]) -> Option<Vec<u8>> {
    if !storage::data_volume() {
        return None;
    }
    let (frames, attributes, _) = storage::read_file(path).ok()?;
    let mut bytes = Vec::with_capacity(attributes.size as usize);
    let mut left = attributes.size as usize;
    for &frame in &frames {
        let n = left.min(4096);
        bytes.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
        left -= n;
    }
    storage::drop_file(frames);
    (left == 0).then_some(bytes)
}

fn call(op: u8, handle: u64, position: u64, length: u64, path: Option<&[u8]>, data: &[u8]) -> i64 {
    use storage::protocol::Request;
    let r = Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 };
    match storage::call_with(r, path, data) {
        Ok((n, slot)) => {
            storage::free(slot);
            n
        }
        Err(_) => -5,
    }
}

/// A folder of user 0, 0700 (as clock.rs and net.rs keep theirs).
fn mkdir(path: &[u8]) {
    use storage::protocol::op;
    call(op::MKDIR, 0, 0o700, 0, Some(path), &[]);
    call(op::CHOWN, 0, 0, 0, Some(path), &[]);
}

/// `bytes` as the whole file `path`, of user 0 and 0600, a slot's data at a time.
fn write(path: &[u8], bytes: &[u8]) -> bool {
    use storage::protocol::op;
    let handle = call(op::CREATE, 0, 0o600, 1 | 0o100 | 0o1000, Some(path), &[]);
    if handle < 0 {
        return false;
    }
    let mut ok = true;
    for (i, chunk) in bytes.chunks(storage::protocol::SLOT_DATA).enumerate() {
        let at = (i * storage::protocol::SLOT_DATA) as u64;
        ok &= call(op::WRITE, handle as u64, at, chunk.len() as u64, None, chunk) == chunk.len() as i64;
    }
    call(op::CLOSE, handle as u64, 0, 0, None, &[]);
    call(op::CHOWN, 0, 0, 0, Some(path), &[]);
    call(op::CHMOD, 0, 0o600, 0, Some(path), &[]);
    ok
}

fn sync() {
    call(storage::protocol::op::SYNC, 0, 0, 0, None, &[]);
}
