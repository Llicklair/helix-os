//! The immune system inside the kernel (docs/nucleo.md, hitos N3 and N4): the same engine
//! (helix-immune) and the same law (helix-policy) as on Linux, fed straight from the
//! system calls of every task. No sensor and no bus: the kernel sees each call as it
//! happens.
//!
//! - Learning: each task's calls are kept, by task, until it ends.
//! - Watching: the engine judges every call, and what it decides is done at once: a
//!   limited task gets fewer turns, an isolated one none (sched.rs). It only ever tightens.
//! - The law is checked before a message reaches its channel: sending to channel N is
//!   "connecting to port N". A Linux task opening a file is reading or writing that path.
//!   A blocked act is told on the serial port, and while watching the engine isolates
//!   whoever broke the rule, as on Linux.
//!
//! Each personality has its own engine: a Hélix task's call 1 and a Linux task's are not
//! the same call. They learn and watch apart, under the same law.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use helix_immune::explain::explain;
use helix_immune::{Abi, Engine, Escalation, Event, HumanAuthorization, Level, Memory, Settings, train_and_calibrate};
use helix_policy::{Fact, Policy};

use crate::arch::{Global, without_interrupts};
use crate::sched::{self, Personality};

enum Mode {
    Off,
    Learning { open: BTreeMap<u64, (&'static str, Vec<u16>)>, done: Vec<(&'static str, Vec<u16>)> },
    Watching(Engine),
}

/// One engine per personality (`Personality as usize`).
#[unsafe(link_section = ".data.hot")]
static MODES: Global<[Mode; 2]> = Global::new([Mode::Off, Mode::Off]);
static LAW: Global<Option<Policy>> = Global::new(None);
/// The highest level the engine took each task to.
static LEVELS: Global<BTreeMap<u64, Level>> = Global::new(BTreeMap::new());
pub static LAW_BLOCKS: AtomicU64 = AtomicU64::new(0);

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
/// normal.
pub fn learn(p: Personality) {
    without_interrupts(|| *mode(p) = Mode::Learning { open: BTreeMap::new(), done: Vec::new() });
}

/// Learns from what was kept (the tasks that ended) and calibrates, as `helix learn` does,
/// then watches. Says how many traces it learned from.
pub fn watch(p: Personality, settings: &Settings) -> Result<usize, &'static str> {
    let done = without_interrupts(|| match core::mem::replace(mode(p), Mode::Off) {
        Mode::Learning { done, .. } => Ok(done),
        _ => Err("not learning"),
    })?;
    let traces: Vec<(&str, &[u16])> = done.iter().map(|(name, trace)| (*name, trace.as_slice())).collect();
    let (profile, calibration) = train_and_calibrate(abi(p), settings, &traces, &[]);
    let engine = Engine::new(profile, calibration.thresholds, Memory::default(), settings.window);
    without_interrupts(|| *mode(p) = Mode::Watching(engine));
    Ok(traces.len())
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

#[unsafe(link_section = ".text.hot")]
fn observe_syscall(id: u64, name: &'static str, nr: u64, p: Personality) {
    let nr = nr.min(u16::MAX as u64) as u16;
    match mode(p) {
        Mode::Off => {}
        Mode::Learning { open, .. } => open.entry(id).or_insert_with(|| (name, Vec::new())).1.push(nr),
        Mode::Watching(engine) => {
            let e = engine.observe(Event::Syscall { pid: id as u32, nr });
            apply(e, p);
        }
    }
}

/// Task `id` ended (and was freed).
pub fn ended(id: u64, p: Personality) {
    without_interrupts(|| match mode(p) {
        Mode::Off => {}
        Mode::Learning { open, done } => {
            if let Some(trace) = open.remove(&id) {
                done.push(trace);
            }
        }
        Mode::Watching(engine) => {
            engine.observe(Event::Exit { pid: id as u32 });
        }
    })
}

/// What the law says of `fact`, done by task `id` of personality `p`: if a rule forbids
/// it, it is told and, while watching, the engine isolates the task.
fn law(id: u64, fact: &Fact, p: Personality, what: core::fmt::Arguments) -> bool {
    let Some(policy) = (unsafe { &*LAW.get() }) else { return true };
    let Some(rule) = policy.check(fact) else { return true };
    LAW_BLOCKS.fetch_add(1, Ordering::Relaxed);
    kprintln!("HELIX-KERNEL: law: `{}` {what} BLOCKED in the kernel by \"{}\"", fact.program(), rule.text);
    if let Mode::Watching(engine) = mode(p) {
        let e = engine.impose_policy(id as u32, &rule.text, true);
        apply(e, p);
    }
    false
}

/// Whether the law lets `name` (task `id`) send to `channel`. If not, the message never
/// reaches it.
pub fn law_allows(id: u64, name: &'static str, channel: u16) -> bool {
    law(
        id,
        &Fact::Connect { program: name, port: channel },
        Personality::Helix,
        format_args!("sending to channel {channel}"),
    )
}

/// Whether the law lets the Linux task `id` (`name`) connect to `port` (hito N15: a TCP
/// connect, or the first datagram to a destination port). As on Linux, a forbidden connection
/// is told and, while watching, the engine isolates the task (R6). The law's `Fact::Connect`
/// carries the destination port, as `law_allows_file` carries the path.
pub fn law_allows_connect(id: u64, name: &'static str, port: u16) -> bool {
    law(id, &Fact::Connect { program: name, port }, Personality::Linux, format_args!("connecting to port {port}"))
}

/// Whether the law lets the Linux task `id` (`name`) open `path`, to read or to write.
pub fn law_allows_file(id: u64, name: &'static str, path: &str, write: bool) -> bool {
    let (fact, verb) = if write {
        (Fact::Write { program: name, path }, "writing")
    } else {
        (Fact::Read { program: name, path }, "reading")
    };
    law(id, &fact, Personality::Linux, format_args!("{verb} {path}"))
}

/// What the engine decided, done: told on the serial port, and the measure applied.
fn apply(e: Option<Escalation>, p: Personality) {
    let Some(e) = e else { return };
    let id = e.pid as u64;
    kprintln!("HELIX-KERNEL: immune: {}", explain(&e, abi(p)));
    let levels = unsafe { &mut *LEVELS.get() };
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
        Mode::Learning { .. } => "learning",
        Mode::Watching(_) => "watching",
    })
}

/// Every task the engine took above normal, and how far.
pub fn levels() -> Vec<(u64, Level)> {
    without_interrupts(|| unsafe { (*LEVELS.get()).iter().map(|(&id, &l)| (id, l)).collect() })
}

/// The highest level task `id` reached.
pub fn level(id: u64) -> Level {
    without_interrupts(|| unsafe { (*LEVELS.get()).get(&id).copied().unwrap_or(Level::Normal) })
}
