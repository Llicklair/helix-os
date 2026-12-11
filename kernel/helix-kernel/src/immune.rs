//! The immune system inside the kernel (docs/nucleo.md, hitos N3 and N4): the same engine
//! (helix-immune) and the same law (helix-policy) as on Linux, fed straight from the
//! system calls of every task. No sensor and no bus: the kernel sees each call as it
//! happens.
//!
//! - Learning: each task's calls are kept, by task, until it ends (N3, N4); or, for the first
//!   boot's learning (N14.3, learning.rs), in segments and within a budget (`learn_within`).
//! - Watching: the engine judges every call, and what it decides is done at once: a
//!   limited task gets fewer turns, an isolated one none (sched.rs). It only ever tightens.
//!   A task whose own act the person approved at their console (P1, `person::vouched`) is the
//!   one exception: what the engine sees is registered, and no measure is taken on it. The law
//!   is not touched by that, and keeps blocking in the kernel.
//! - The law is checked before a message reaches its channel: sending to channel N is
//!   "connecting to port N". A Linux task opening a file is reading or writing that path.
//!   A blocked act is told on the serial port, and while watching the engine isolates
//!   whoever broke the rule, as on Linux.
//!
//! Each personality has its own engine: a Hélix task's call 1 and a Linux task's are not
//! the same call. They learn and watch apart, under the same law.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use helix_immune::explain::explain;
use helix_immune::{
    Abi, Engine, Escalation, Event, HumanAuthorization, Level, Memory, Recorder, Settings, codec, train_and_calibrate,
};
use helix_policy::{Fact, Policy};

use crate::arch::{Global, without_interrupts};
use crate::sched::{self, Personality};

enum Mode {
    Off,
    Learning(Recorder<'static>),
    Watching(Engine),
}

/// One engine per personality (`Personality as usize`).
#[unsafe(link_section = ".data.hot")]
static MODES: Global<[Mode; 2]> = Global::new([Mode::Off, Mode::Off]);
static LAW: Global<Option<Policy>> = Global::new(None);
/// The highest level the engine took each task to.
static LEVELS: Global<BTreeMap<u64, Level>> = Global::new(BTreeMap::new());
pub static LAW_BLOCKS: AtomicU64 = AtomicU64::new(0);

/// One of the last things the immune system did, in the words it told them on the serial port
/// (N14.6: the desktop shows them as the kernel says them): an escalation, or a law's block.
#[derive(Clone)]
pub struct Said {
    pub seq: u64,
    pub ms: u64,
    pub id: u64,
    pub program: String,
    /// The level taken to (`log` to `isolate`), or `blocked` for the law.
    pub what: &'static str,
    pub text: String,
}
static SAID: Global<VecDeque<Said>> = Global::new(VecDeque::new());
static SAID_SEQ: AtomicU64 = AtomicU64::new(0);
const SAID_KEPT: usize = 32;
/// Every entry takes the same room, whatever it says: a program's name in SAID_PROGRAM bytes and
/// a text in SAID_TEXT (cut at a character, if longer; the serial port has it whole). So one entry
/// pushing out another never changes the heap, which the second rounds of the boot tests count
/// (mejora 9's M9.5 saw 16 bytes go: a law's block pushing out a longer sentence).
const SAID_PROGRAM: usize = 64;
const SAID_TEXT: usize = 512;

/// `text` in a String of exactly `room` bytes of capacity, whitespace as `blank` turns it (a
/// program's name: `_`), if given.
fn bounded(text: &str, room: usize, blank: Option<char>) -> String {
    let mut out = String::with_capacity(room);
    for c in text.chars().map(|c| match blank {
        Some(b) if c.is_whitespace() => b,
        _ => c,
    }) {
        if out.len() + c.len_utf8() > room {
            break;
        }
        out.push(c);
    }
    out
}

fn say(id: u64, program: &str, what: &'static str, text: String) {
    let ms = crate::trap::TICKS.load(Ordering::Relaxed) * crate::linux::NS_PER_TICK / 1_000_000;
    let text = bounded(&text.replace(['\n', '\r'], " "), SAID_TEXT, None);
    let said = Said { seq: 0, ms, id, program: bounded(program, SAID_PROGRAM, Some('_')), what, text };
    without_interrupts(|| {
        let kept = unsafe { &mut *SAID.get() };
        if kept.capacity() < SAID_KEPT {
            kept.reserve_exact(SAID_KEPT - kept.len());
        }
        if kept.len() == SAID_KEPT {
            kept.pop_front();
        }
        kept.push_back(Said { seq: SAID_SEQ.fetch_add(1, Ordering::Relaxed) + 1, ..said });
    });
}

/// The last things the immune system did, oldest first.
pub fn said() -> Vec<Said> {
    without_interrupts(|| unsafe { (*SAID.get()).iter().cloned().collect() })
}

#[inline(always)]
fn mode(p: Personality) -> &'static mut Mode {
    unsafe { &mut (*MODES.get())[p as usize] }
}

/// How the calls of a personality are numbered.
fn abi(p: Personality) -> Abi {
    match p {
        Personality::Helix => Abi::Helix,
        Personality::Linux => Abi::X86_64,
    }
}

/// The law the kernel enforces from now on.
pub fn set_law(text: &str) -> Result<usize, &'static str> {
    let policy = Policy::parse(text, "/").map_err(|_| "the law does not parse")?;
    let rules = policy.rules().len();
    without_interrupts(|| unsafe { *LAW.get() = Some(policy) });
    Ok(rules)
}

/// From now on, the calls of every task of personality `p` are kept, to learn what is
/// normal: every call, each task's whole life (N3, N4).
pub fn learn(p: Personality) {
    learn_within(p, usize::MAX, usize::MAX);
}

/// `learn`, with each task's trace closed every `segment` calls and at most `budget` calls kept
/// (helix-immune's `Recorder`; N14.3).
pub fn learn_within(p: Personality, segment: usize, budget: usize) {
    without_interrupts(|| *mode(p) = Mode::Learning(Recorder::new(segment, budget)));
}

/// Learns from what was kept (the tasks that ended) and calibrates, as `helix learn` does,
/// then watches. Says how many traces it learned from.
pub fn watch(p: Personality, settings: &Settings) -> Result<usize, &'static str> {
    watch_from(p, settings, usize::MAX)
}

/// `watch`, learning also from the tasks still alive that made at least `min_open` calls (the
/// first boot's learning: the desktop's tasks never end).
pub fn watch_from(p: Personality, settings: &Settings, min_open: usize) -> Result<usize, &'static str> {
    let (engine, n) = trained(p, settings, min_open)?;
    begin_watching(p, engine);
    Ok(n)
}

/// What `watch_from` does before it watches: the engine of personality `p` stops learning (it
/// neither learns nor judges until `begin_watching`), and is trained and calibrated on what was
/// kept. The engine, and how many traces it learned from.
///
/// The first boot (learning.rs) keeps what was learned on the data volume between the two: that
/// writing is the kernel's own act, and the file server doing it was judged, as something it
/// never did while learning, when the engine watched first (`fs` to watch, 2026-12-10). The law
/// is not touched by any of this: it keeps blocking in the kernel all the while.
pub fn trained(p: Personality, settings: &Settings, min_open: usize) -> Result<(Engine, usize), &'static str> {
    let recorder = without_interrupts(|| match core::mem::replace(mode(p), Mode::Off) {
        Mode::Learning(recorder) => Ok(recorder),
        _ => Err("not learning"),
    })?;
    let (kept, lineages) = recorder.into_parts(min_open);
    let traces: Vec<(&str, &[u16])> = kept.iter().map(|(name, trace)| (*name, trace.as_slice())).collect();
    let (profile, calibration) = train_and_calibrate(abi(p), settings, &traces, &lineages);
    drop(traces);
    drop(kept);
    let engine = Engine::new(profile, calibration.thresholds, Memory::default(), settings.window);
    Ok((engine, calibration.processes))
}

/// An engine `trained`, as bytes to keep (helix-immune's codec; `watch_saved` reads them).
pub fn encoded(engine: &Engine) -> Vec<u8> {
    codec::encode(engine.profile(), engine.thresholds())
}

/// The engine of personality `p` watches with `engine` from now on, every task already running
/// introduced to it.
pub fn begin_watching(p: Personality, engine: Engine) {
    without_interrupts(|| *mode(p) = Mode::Watching(engine));
    introduce_the_living(p);
}

/// The tasks already running when the engine begins to watch, introduced to it by the name of
/// their program.
///
/// Without this they are strangers to it: their calls arrive with no `Appears` before them, so
/// the engine knows them as `?` (helix-immune's `UNKNOWN`) and judges them against the general
/// profile instead of what it learned of each of them. The tasks that the boot itself starts are
/// all of them in that case —they were already running while it learned— and a burst of unusual
/// calls from one walks it up to isolate: on 2026-12-07, in N14.7's first boot, two tasks of the
/// system (3 and 5, a dozen `unmap` in a row) were frozen a moment after training ended, and the
/// desktop stopped answering. Learning keeps each task's calls under its name
/// (`Recorder::call`), so the profile has them; only the engine's pid-to-program was missing.
fn introduce_the_living(p: Personality) {
    for t in crate::sched::tasks() {
        if t.personality == p && t.user && !t.ended {
            appears(t.id, t.name, p);
        }
    }
}

/// While learning: the calls kept, and whether the budget was reached (the ring recycling).
pub fn learning_kept(p: Personality) -> Option<(usize, bool)> {
    without_interrupts(|| match mode(p) {
        Mode::Learning(recorder) => Some((recorder.kept(), recorder.full())),
        _ => None,
    })
}

/// Watches from now on with what an earlier boot learned (`saved`'s bytes). Says how many
/// programs it knows.
pub fn watch_saved(p: Personality, bytes: &[u8], window: usize) -> Result<usize, codec::Error> {
    let (profile, thresholds) = codec::decode(bytes)?;
    if profile.abi != abi(p) {
        return Err(codec::Error::Invalid);
    }
    let programs = profile.programs().count();
    let engine = Engine::new(profile, thresholds, Memory::default(), window);
    without_interrupts(|| *mode(p) = Mode::Watching(engine));
    introduce_the_living(p);
    Ok(programs)
}

/// The engine of personality `p` stops: it neither learns nor judges from now on.
pub fn stop(p: Personality) {
    without_interrupts(|| *mode(p) = Mode::Off);
}

pub fn thresholds(p: Personality) -> Option<[f32; 4]> {
    without_interrupts(|| match mode(p) {
        Mode::Watching(engine) => Some(engine.thresholds().score),
        _ => None,
    })
}

/// A task started.
pub fn appears(id: u64, name: &'static str, p: Personality) {
    without_interrupts(|| {
        if let Mode::Watching(engine) = mode(p) {
            let e = engine.observe(Event::Appears { pid: id as u32, program: name });
            apply(e, p);
        }
    })
}

/// Task `id` (`name`) made system call `nr`. Called from the system call itself, with
/// interrupts off: with the engine off, it costs a test.
#[inline(always)]
pub fn syscall(id: u64, name: &'static str, nr: u64, p: Personality) {
    if !matches!(mode(p), Mode::Off) {
        observe_syscall(id, name, nr, p);
    }
}

/// While learning, below this much free heap nothing more is kept (N14.3): the rest of the kernel
/// needs it more than the learning does.
const HEAP_RESERVE: usize = 8 << 20;

#[unsafe(link_section = ".text.hot")]
fn observe_syscall(id: u64, name: &'static str, nr: u64, p: Personality) {
    let nr = nr.min(u16::MAX as u64) as u16;
    match mode(p) {
        Mode::Off => {}
        Mode::Learning(recorder) => {
            recorder.call(id, name, nr);
            // Every 4096 calls kept, a look at the heap (a load: interrupts are off here).
            if recorder.kept() % 4096 == 0 && !recorder.full() && crate::heap::free_bytes() < HEAP_RESERVE {
                recorder.stop();
                kprintln!("HELIX-IMMUNE: {p:?}: the heap runs low; learning keeps no more calls");
            }
        }
        Mode::Watching(engine) => {
            let e = engine.observe(Event::Syscall { pid: id as u32, nr });
            apply(e, p);
        }
    }
}

/// Task `id` runs another program (execve): `before` was its program, `program` is. While learning,
/// its trace so far closes and the pair is kept; while watching, the engine is told (Exec), and a
/// pair it never learned is a novel lineage (docs/nucleo.md, N14: a reverse shell is one).
pub fn exec(id: u64, before: &'static str, program: &'static str, p: Personality) {
    without_interrupts(|| match mode(p) {
        Mode::Off => {}
        Mode::Learning(recorder) => recorder.exec(id, before, program),
        Mode::Watching(engine) => {
            let e = engine.observe(Event::Exec { pid: id as u32, program });
            apply(e, p);
        }
    })
}

/// Task `id` ended (and was freed).
pub fn ended(id: u64, p: Personality) {
    without_interrupts(|| match mode(p) {
        Mode::Off => {}
        Mode::Learning(recorder) => recorder.ended(id),
        Mode::Watching(engine) => {
            engine.observe(Event::Exit { pid: id as u32 });
        }
    })
}

/// What the law says of `fact`, done by task `id` of personality `p`: if a rule forbids
/// it, it is told and, while watching, the engine isolates the task.
fn law(id: u64, fact: &Fact, p: Personality) -> bool {
    let Some(policy) = (unsafe { &*LAW.get() }) else { return true };
    let Some(rule) = policy.check(fact) else { return true };
    LAW_BLOCKS.fetch_add(1, Ordering::Relaxed);
    // In the words `helix watch` wrote on Hélix Live, which the desktop reads (ui/apps.js, plain),
    // and the same on the serial port: the page shows the kernel's own sentence (N14.6).
    let (kind, object) = match fact {
        Fact::Read { path, .. } => ("read", String::from(*path)),
        Fact::Write { path, .. } => ("write", String::from(*path)),
        Fact::Exec { path, .. } => ("exec", String::from(*path)),
        Fact::Connect { port, .. } => ("connect", format!("{port}")),
    };
    let told = format!("`{}` tried to {kind} {object} — BLOCKED in the kernel by \"{}\"", fact.program(), rule.text);
    kprintln!("HELIX-KERNEL: law: {told}");
    say(id, fact.program(), "blocked", told);
    if let Mode::Watching(engine) = mode(p) {
        let e = engine.impose_policy(id as u32, &rule.text, true);
        apply(e, p);
    }
    false
}

/// Whether the law lets `name` (task `id`) send to `channel`. If not, the message never
/// reaches it.
pub fn law_allows(id: u64, name: &'static str, channel: u16) -> bool {
    law(id, &Fact::Connect { program: name, port: channel }, Personality::Helix)
}

/// Whether the law lets the Linux task `id` (`name`) connect to `port` (hito N15: a TCP
/// connect, or the first datagram to a destination port). As on Linux, a forbidden connection
/// is told and, while watching, the engine isolates the task (R6). The law's `Fact::Connect`
/// carries the destination port, as `law_allows_file` carries the path.
pub fn law_allows_connect(id: u64, name: &'static str, port: u16) -> bool {
    law(id, &Fact::Connect { program: name, port }, Personality::Linux)
}

/// Whether the law lets the Linux task `id` (`name`) open `path`, to read or to write.
pub fn law_allows_file(id: u64, name: &'static str, path: &str, write: bool) -> bool {
    let fact = if write { Fact::Write { program: name, path } } else { Fact::Read { program: name, path } };
    law(id, &fact, Personality::Linux)
}

/// What the engine decided, done: told on the serial port, and the measure applied.
///
/// Unless the person approved what the task is doing at their console (`person::vouched`): then
/// what the engine saw is registered, with its explanation, and no measure is taken on it.
fn apply(e: Option<Escalation>, p: Personality) {
    let Some(e) = e else { return };
    let id = e.pid as u64;
    let text = explain(&e, abi(p));
    if e.to > Level::Log && crate::person::vouched(id) {
        let text =
            format!("the person approved what this task is doing, so it is registered and no measure is taken. {text}");
        kprintln!("HELIX-KERNEL: immune: not done: {text}");
        say(id, &e.program, Level::Log.name(), text);
        let levels = unsafe { &mut *LEVELS.get() };
        let level = levels.entry(id).or_insert(Level::Normal);
        *level = (*level).max(Level::Log);
        return;
    }
    let levels = unsafe { &mut *LEVELS.get() };
    kprintln!("HELIX-KERNEL: immune: {text}");
    say(id, &e.program, e.to.name(), text);
    let level = levels.entry(id).or_insert(Level::Normal);
    *level = (*level).max(e.to);
    match e.to {
        Level::Limit => sched::limit(id),
        Level::Isolate => sched::freeze(id),
        _ => {}
    }
}

/// A person's order (R3; docs/ampliacion.md, P1, person.rs): task `id` isolated.
pub fn isolate(id: u64) {
    without_interrupts(|| {
        let level = unsafe { (*LEVELS.get()).entry(id).or_insert(Level::Normal) };
        *level = (*level).max(Level::Isolate);
    });
    sched::freeze(id);
}

/// A person's order (R3): task `id` let go. The engines undo their measures on it
/// (`Engine::revert`, which asks for the person), and it runs as any other again.
pub fn release(id: u64, person: &HumanAuthorization) {
    without_interrupts(|| {
        for p in [Personality::Helix, Personality::Linux] {
            if let Mode::Watching(engine) = mode(p) {
                engine.revert(id as u32, person);
            }
        }
        unsafe { (*LEVELS.get()).remove(&id) };
    });
    sched::thaw(id);
}

/// The law's rules, as they were written (ampliacion.md, A1); none without a law.
pub fn law_rules() -> Vec<alloc::string::String> {
    without_interrupts(|| match unsafe { &*LAW.get() } {
        Some(policy) => policy.rules().iter().map(|r| r.text.clone()).collect(),
        None => Vec::new(),
    })
}

/// What the engine of personality `p` is doing: "off", "learning" or "watching".
pub fn mode_name(p: Personality) -> &'static str {
    without_interrupts(|| match mode(p) {
        Mode::Off => "off",
        Mode::Learning(_) => "learning",
        Mode::Watching(_) => "watching",
    })
}

/// Every task the engine took above normal, and how far.
pub fn levels() -> Vec<(u64, Level)> {
    without_interrupts(|| unsafe { (*LEVELS.get()).iter().map(|(&id, &l)| (id, l)).collect() })
}

/// The highest level task `id` reached.
/// Whether the engine of `p`, watching, knows `program` well enough to judge it by its own model
/// (hito N16, D5: linuxkpi, learned as any task).
pub fn knows(p: Personality, program: &str) -> bool {
    without_interrupts(|| match mode(p) {
        Mode::Watching(engine) => engine.profile().knows_program(program),
        _ => false,
    })
}

/// The programs the engine of `p`, watching, has a model of, with how many calls each model saw
/// (hito N18: which name a program was learned by).
pub fn programs(p: Personality) -> Vec<(String, u64)> {
    without_interrupts(|| match mode(p) {
        Mode::Watching(engine) => {
            engine.profile().programs().map(|(name, m)| (String::from(name), m.syscalls())).collect()
        }
        _ => Vec::new(),
    })
}

pub fn level(id: u64) -> Level {
    without_interrupts(|| unsafe { (*LEVELS.get()).get(&id).copied().unwrap_or(Level::Normal) })
}
