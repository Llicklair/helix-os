//! The immune system inside the kernel (docs/nucleo.md, hito N3): the same engine
//! (helix-immune) and the same law (helix-policy) as on Linux, fed straight from the
//! system calls of every task. No sensor and no bus: the kernel sees each call as it
//! happens.
//!
//! - Learning: each task's calls are kept, by task, until it ends.
//! - Watching: the engine judges every call, and what it decides is done at once: a
//!   limited task gets fewer turns, an isolated one none (sched.rs). It only ever tightens.
//! - The law is checked before a message reaches its channel: sending to channel N is
//!   "connecting to port N". A blocked message is told on the serial port, and while
//!   watching the engine isolates whoever broke the rule, as on Linux.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use helix_immune::explain::explain;
use helix_immune::{Abi, Engine, Escalation, Event, Level, Memory, Settings, train_and_calibrate};
use helix_policy::{Fact, Policy};

use crate::arch::{Global, without_interrupts};
use crate::sched;

enum Mode {
    Off,
    Learning { open: BTreeMap<u64, (&'static str, Vec<u16>)>, done: Vec<(&'static str, Vec<u16>)> },
    Watching(Engine),
}

static MODE: Global<Mode> = Global::new(Mode::Off);
static LAW: Global<Option<Policy>> = Global::new(None);
/// The highest level the engine took each task to.
static LEVELS: Global<BTreeMap<u64, Level>> = Global::new(BTreeMap::new());
pub static LAW_BLOCKS: AtomicU64 = AtomicU64::new(0);

/// The law the kernel enforces from now on.
pub fn set_law(text: &str) -> Result<usize, &'static str> {
    let policy = Policy::parse(text, "/").map_err(|_| "the law does not parse")?;
    let rules = policy.rules().len();
    without_interrupts(|| unsafe { *LAW.get() = Some(policy) });
    Ok(rules)
}

/// From now on, every task's calls are kept, to learn what is normal.
pub fn learn() {
    without_interrupts(|| unsafe { *MODE.get() = Mode::Learning { open: BTreeMap::new(), done: Vec::new() } });
}

/// Learns from what was kept (the tasks that ended) and calibrates, as `helix learn` does,
/// then watches. Says how many traces it learned from.
pub fn watch(settings: &Settings) -> Result<usize, &'static str> {
    let done = without_interrupts(|| match core::mem::replace(unsafe { &mut *MODE.get() }, Mode::Off) {
        Mode::Learning { done, .. } => Ok(done),
        _ => Err("not learning"),
    })?;
    let traces: Vec<(&str, &[u16])> = done.iter().map(|(name, trace)| (*name, trace.as_slice())).collect();
    let (profile, calibration) = train_and_calibrate(Abi::Helix, settings, &traces, &[]);
    let engine = Engine::new(profile, calibration.thresholds, Memory::default(), settings.window);
    without_interrupts(|| unsafe { *MODE.get() = Mode::Watching(engine) });
    Ok(traces.len())
}

pub fn thresholds() -> Option<[f32; 4]> {
    without_interrupts(|| match unsafe { &*MODE.get() } {
        Mode::Watching(engine) => Some(engine.thresholds().score),
        _ => None,
    })
}

/// A task started.
pub fn appears(id: u64, name: &'static str) {
    without_interrupts(|| {
        if let Mode::Watching(engine) = unsafe { &mut *MODE.get() } {
            let e = engine.observe(Event::Appears { pid: id as u32, program: name });
            apply(e);
        }
    })
}

/// Task `id` (`name`) made system call `nr`. Called from the system call itself, with
/// interrupts off.
pub fn syscall(id: u64, name: &'static str, nr: u64) {
    let nr = nr.min(u16::MAX as u64) as u16;
    match unsafe { &mut *MODE.get() } {
        Mode::Off => {}
        Mode::Learning { open, .. } => open.entry(id).or_insert_with(|| (name, Vec::new())).1.push(nr),
        Mode::Watching(engine) => {
            let e = engine.observe(Event::Syscall { pid: id as u32, nr });
            apply(e);
        }
    }
}

/// Task `id` ended (and was freed).
pub fn ended(id: u64) {
    without_interrupts(|| match unsafe { &mut *MODE.get() } {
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

/// Whether the law lets `name` (task `id`) send to `channel`. If not, the message never
/// reaches it: the rule is told and, while watching, the engine isolates the task.
pub fn law_allows(id: u64, name: &'static str, channel: u16) -> bool {
    let Some(policy) = (unsafe { &*LAW.get() }) else { return true };
    let Some(rule) = policy.check(&Fact::Connect { program: name, port: channel }) else { return true };
    LAW_BLOCKS.fetch_add(1, Ordering::Relaxed);
    kprintln!("HELIX-KERNEL: law: `{name}` sending to channel {channel} BLOCKED in the kernel by \"{}\"", rule.text);
    if let Mode::Watching(engine) = unsafe { &mut *MODE.get() } {
        let e = engine.impose_policy(id as u32, &rule.text, true);
        apply(e);
    }
    false
}

/// What the engine decided, done: told on the serial port, and the measure applied.
fn apply(e: Option<Escalation>) {
    let Some(e) = e else { return };
    let id = e.pid as u64;
    kprintln!("HELIX-KERNEL: immune: {}", explain(&e, Abi::Helix));
    let levels = unsafe { &mut *LEVELS.get() };
    let level = levels.entry(id).or_insert(Level::Normal);
    *level = (*level).max(e.to);
    match e.to {
        Level::Limit => sched::limit(id),
        Level::Isolate => sched::freeze(id),
        _ => {}
    }
}

/// The highest level task `id` reached.
pub fn level(id: u64) -> Level {
    without_interrupts(|| unsafe { (*LEVELS.get()).get(&id).copied().unwrap_or(Level::Normal) })
}
