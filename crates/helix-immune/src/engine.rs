//! The engine: reads the event bus, compares each process with self and raises its
//! level when there is evidence (whitepaper, "Ciclo de respuesta": observe, compare,
//! grade; explain and remember live in [`crate::explain`] and [`crate::memory`]).

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;

use crate::memory::{GRAMS_PER_SIGNATURE, Memory, Signature};
use crate::profile::{History, Model, Profile, full_key, normalize};
use crate::response::{Escalation, Level, Reason, Thresholds};

/// Syscalls recorded per process, to tolerate (learn) it if a person confirms it
/// was legitimate.
pub const RECORDING_MAX: usize = 16_384;
/// Syscalls quoted in an explanation.
pub const RECENT: usize = 12;
/// Program of a process the sensor knows nothing about.
pub const UNKNOWN: &str = "?";
/// Convalescence: syscalls of a process (all its threads) during which, after a
/// person reverts it, the adaptive layer watches but does not act on it. Coming out
/// of a freeze is itself unusual (a backlog of work, clients that gave up), and
/// punishing that is autoimmunity. The law and immune memory still apply, and
/// child processes are not covered.
pub const CONVALESCENCE: u64 = 20_000;

/// An event on the observation bus (whitepaper: "un bus de observación de solo
/// lectura"). The engine does not act on the system: it returns escalations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// A process the sensor sees for the first time without knowing who launched it
    /// (it existed before the sensor started, or it comes from a dataset).
    Appears {
        pid: u32,
        program: &'a str,
    },
    /// fork/clone: the child inherits its parent's program and level. `thread` when
    /// it shares the parent's process (a new thread rather than a new process).
    Fork {
        pid: u32,
        parent: u32,
        thread: bool,
    },
    /// execve: the process becomes another program.
    Exec {
        pid: u32,
        program: &'a str,
    },
    Syscall {
        pid: u32,
        nr: u16,
    },
    Exit {
        pid: u32,
    },
}

/// Record that a relaxation (revert, tolerate) was asked for by a person.
///
/// The engine never creates one: it only *receives* it in the methods that relax.
/// This is a checked convention (check.sh looks for constructors outside the user
/// interface), not a cryptographic proof.
#[derive(Clone, Debug)]
pub struct HumanAuthorization {
    who: String,
    why: String,
}

impl HumanAuthorization {
    pub fn from_person(who: impl Into<String>, why: impl Into<String>) -> Self {
        Self { who: who.into(), why: why.into() }
    }

    pub fn who(&self) -> &str {
        &self.who
    }

    pub fn why(&self) -> &str {
        &self.why
    }
}

/// Scoring step for one syscall.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    /// Bits of surprise of this syscall.
    pub surprise: f32,
    /// If the full sequence was not in self, its key.
    pub novel: Option<u64>,
    /// Mean surprise over the last `window` syscalls (missing ones at the start count
    /// as zero: a short process cannot be inflated by a single oddity).
    pub score: f32,
}

/// A syscall's surprise as the scorer keeps it, and the sum of a window: `f32` and `f64`,
/// or, with `fixed` (the Hélix kernel, which has no floating point), bits · 2^16 in
/// integers.
#[cfg(not(feature = "fixed"))]
type Bits = f32;
#[cfg(not(feature = "fixed"))]
type Total = f64;
#[cfg(feature = "fixed")]
type Bits = u32;
#[cfg(feature = "fixed")]
type Total = u64;

/// Online scoring of one process against one model.
#[derive(Clone, Debug)]
pub struct Scorer {
    history: History,
    surprises: VecDeque<Bits>,
    sum: Total,
    window: usize,
}

impl Scorer {
    pub fn new(order: usize, window: usize) -> Self {
        assert!(window > 0);
        Self {
            history: History::new(order),
            surprises: VecDeque::with_capacity(window + 1),
            sum: Total::default(),
            window,
        }
    }

    pub fn step(&mut self, model: &Model, nr: u16) -> Step {
        let ctx = self.history.context();
        #[cfg(not(feature = "fixed"))]
        let bits = model.surprise(ctx, nr) as f32;
        #[cfg(feature = "fixed")]
        let bits = model.surprise_fixed(ctx, nr);
        let novel = (!model.knows(ctx, nr)).then(|| full_key(ctx, nr));
        self.history.push(normalize(nr));
        self.surprises.push_back(bits);
        self.sum += Total::from(bits);
        if self.surprises.len() > self.window {
            self.sum -= Total::from(self.surprises.pop_front().unwrap_or_default());
        }
        #[cfg(not(feature = "fixed"))]
        let (surprise, score) = (bits, (self.sum / self.window as f64) as f32);
        #[cfg(feature = "fixed")]
        let (surprise, score) =
            (bits as f32 * (1.0 / 65536.0), (self.sum / self.window as u64) as f32 * (1.0 / 65536.0));
        Step { surprise, novel, score }
    }

    /// Every window score of a trace, in order, computed exactly as the engine does.
    pub fn scores(model: &Model, window: usize, trace: &[u16]) -> Vec<f32> {
        let mut s = Scorer::new(model.order(), window);
        trace.iter().map(|&nr| s.step(model, nr).score).collect()
    }

    /// The `k` highest window scores of a trace, descending.
    pub fn top_scores(model: &Model, window: usize, trace: &[u16], k: usize) -> Vec<f32> {
        let mut all = Self::scores(model, window, trace);
        all.sort_by(|a, b| b.total_cmp(a));
        all.truncate(k);
        all
    }

    /// For each evidence length `e`: the highest score the trace held for `e`
    /// consecutive syscalls (`-inf` if it is shorter than `e`). A process reaches
    /// level `i` exactly when `peaks[i]` clears its threshold; this is what
    /// [`Thresholds::calibrate`] needs.
    pub fn sustained_peaks(model: &Model, window: usize, trace: &[u16], evidence: [u32; 4]) -> [f32; 4] {
        let scores = Self::scores(model, window, trace);
        evidence.map(|e| sustained_peak(&scores, e.max(1) as usize))
    }
}

/// max over i of min(scores[i..i + e]), with a monotonic deque.
fn sustained_peak(scores: &[f32], e: usize) -> f32 {
    let mut best = f32::NEG_INFINITY;
    let mut mins: VecDeque<usize> = VecDeque::new();
    for (i, &x) in scores.iter().enumerate() {
        while mins.back().is_some_and(|&b| scores[b] >= x) {
            mins.pop_back();
        }
        mins.push_back(i);
        if mins[0] + e <= i {
            mins.pop_front();
        }
        if i + 1 >= e {
            best = best.max(scores[mins[0]]);
        }
    }
    best
}

#[derive(Clone, Debug)]
struct Process {
    program: String,
    parent: Option<u32>,
    /// The process (thread group) this task belongs to.
    group: u32,
    scorer: Scorer,
    counters: [u32; 4],
    level: Level,
    syscalls: u64,
    recording: Vec<u16>,
    novel: BTreeSet<u64>,
    hits: BTreeSet<u64>,
    matches: BTreeMap<usize, u32>,
}

impl Process {
    fn new(program: &str, parent: Option<u32>, group: u32, level: Level, order: usize, window: usize) -> Self {
        Self {
            program: String::from(program),
            parent,
            group,
            scorer: Scorer::new(order, window),
            counters: [0; 4],
            level,
            syscalls: 0,
            recording: Vec::new(),
            novel: BTreeSet::new(),
            hits: BTreeSet::new(),
            matches: BTreeMap::new(),
        }
    }

    /// A new image (execve): forget what the old one did, except its level.
    fn reimage(&mut self, program: &str, order: usize, window: usize) {
        *self = Self { parent: self.parent, ..Self::new(program, None, self.group, self.level, order, window) };
    }
}

/// The immune engine of one machine.
#[derive(Clone, Debug)]
pub struct Engine {
    profile: Profile,
    thresholds: Thresholds,
    memory: Memory,
    window: usize,
    processes: BTreeMap<u32, Process>,
    /// Process groups in convalescence -> syscalls left.
    convalescent: BTreeMap<u32, u64>,
}

impl Engine {
    pub fn new(profile: Profile, thresholds: Thresholds, memory: Memory, window: usize) -> Self {
        Self { profile, thresholds, memory, window, processes: BTreeMap::new(), convalescent: BTreeMap::new() }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    pub fn thresholds(&self) -> &Thresholds {
        &self.thresholds
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn window(&self) -> usize {
        self.window
    }

    pub fn level(&self, pid: u32) -> Option<Level> {
        self.processes.get(&pid).map(|p| p.level)
    }

    pub fn program(&self, pid: u32) -> Option<&str> {
        self.processes.get(&pid).map(|p| p.program.as_str())
    }

    /// Live processes above Normal.
    pub fn escalated(&self) -> impl Iterator<Item = (u32, &str, Level)> {
        self.processes
            .iter()
            .filter(|(_, p)| p.level > Level::Normal)
            .map(|(&pid, p)| (pid, p.program.as_str(), p.level))
    }

    /// Live descendants (direct or not) of `pid`.
    pub fn descendants(&self, pid: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut pending = alloc::vec![pid];
        while let Some(p) = pending.pop() {
            for (&c, proc_) in &self.processes {
                if proc_.parent == Some(p) && !out.contains(&c) {
                    out.push(c);
                    pending.push(c);
                }
            }
        }
        out
    }

    /// Handles one event. Returns an escalation if a process goes up a level.
    pub fn observe(&mut self, ev: Event<'_>) -> Option<Escalation> {
        let (order, window) = (self.profile.order(), self.window);
        match ev {
            Event::Appears { pid, program } => {
                self.processes.insert(pid, Process::new(program, None, pid, Level::Normal, order, window));
                self.program_signal(pid)
            }
            Event::Fork { pid, parent, thread } => {
                // Measures (limit, isolate) are inherited: forking does not escape them.
                // Log and watch are about the parent's own behavior and are not.
                let (program, level, group) = match self.processes.get(&parent) {
                    Some(p) => (
                        p.program.clone(),
                        if p.level >= Level::Limit { p.level } else { Level::Normal },
                        if thread { p.group } else { pid },
                    ),
                    None => (String::from(UNKNOWN), Level::Normal, pid),
                };
                self.processes.insert(pid, Process::new(&program, Some(parent), group, Level::Normal, order, window));
                self.raise(pid, level, Reason::Inherited { parent })
            }
            Event::Exec { pid, program } => {
                let p = self
                    .processes
                    .entry(pid)
                    .or_insert_with(|| Process::new(UNKNOWN, None, pid, Level::Normal, order, window));
                let before = core::mem::take(&mut p.program);
                p.reimage(program, order, window);
                let lineage = (before != UNKNOWN && !self.profile.knows_lineage(&before, program))
                    .then(|| Reason::NovelLineage { parent: before, child: String::from(program) });
                let by_program = self.program_signal(pid);
                let by_lineage = lineage.and_then(|r| self.raise(pid, Level::Watch, r));
                by_lineage.or(by_program)
            }
            Event::Syscall { pid, nr } => self.syscall(pid, nr),
            Event::Exit { pid } => {
                self.processes.remove(&pid);
                None
            }
        }
    }

    fn program_signal(&mut self, pid: u32) -> Option<Escalation> {
        let program = &self.processes.get(&pid)?.program;
        if self.profile.knows_program(program) {
            return None;
        }
        self.raise(pid, Level::Log, Reason::UnknownProgram)
    }

    fn syscall(&mut self, pid: u32, nr: u16) -> Option<Escalation> {
        let (order, window) = (self.profile.order(), self.window);
        let p =
            self.processes.entry(pid).or_insert_with(|| Process::new(UNKNOWN, None, pid, Level::Normal, order, window));
        let (model, own_model) = self.profile.model_for(&p.program);
        let step = p.scorer.step(model, nr);
        p.syscalls += 1;
        if p.recording.len() < RECORDING_MAX {
            p.recording.push(nr);
        }

        let mut candidate: Option<(Level, Reason)> = None;

        // Immune memory: what was seen before is recognized at once.
        if let Some(g) = step.novel {
            if p.novel.len() < GRAMS_PER_SIGNATURE * 4 {
                p.novel.insert(g);
            }
            let signatures = self.memory.containing(g);
            if !signatures.is_empty() && p.hits.insert(g) {
                for &id in signatures {
                    let n = p.matches.entry(id).or_insert(0);
                    *n += 1;
                    let sig = self.memory.signature(id);
                    if *n >= sig.min_matches && candidate.is_none() {
                        candidate =
                            Some((Level::Isolate, Reason::Recognized { signature: sig.name.clone(), matches: *n }));
                    }
                }
            }
        }

        // Behavior: sustained evidence above each threshold (consecutive syscalls).
        // A process in convalescence is watched but not acted upon.
        let convalescent = match self.convalescent.get_mut(&p.group) {
            Some(left) => {
                *left = left.saturating_sub(1);
                if *left == 0 {
                    self.convalescent.remove(&p.group);
                }
                true
            }
            None => false,
        };
        for i in 0..4 {
            let above = step.score >= self.thresholds.score[i] && !convalescent;
            p.counters[i] = if above { p.counters[i].saturating_add(1) } else { 0 };
        }
        let by_behavior = self.thresholds.level(&p.counters);
        if candidate.is_none() && by_behavior > p.level {
            let i = by_behavior.index().unwrap_or(0);
            let from = p.recording.len().saturating_sub(RECENT);
            candidate = Some((
                by_behavior,
                Reason::Behavior {
                    score: step.score,
                    threshold: self.thresholds.score[i],
                    evidence: p.counters[i],
                    recent: p.recording[from..].to_vec(),
                    own_model,
                },
            ));
        }

        let (level, reason) = candidate?;
        self.raise(pid, level, reason)
    }

    /// The only place where a process's level changes upwards.
    fn raise(&mut self, pid: u32, level: Level, reason: Reason) -> Option<Escalation> {
        let p = self.processes.get_mut(&pid)?;
        let e = Escalation::new(pid, p.program.clone(), p.level, level, reason, p.syscalls)?;
        p.level = e.to;
        Some(e)
    }

    /// The deterministic layer isolates `pid` for breaking a policy rule. The engine
    /// records it so levels stay coherent (and children inherit it). It hardens, so
    /// no person is needed.
    pub fn impose_policy(&mut self, pid: u32, rule: &str, blocked: bool) -> Option<Escalation> {
        self.raise(pid, Level::Isolate, Reason::Policy { rule: String::from(rule), blocked })
    }

    // --- Only a person can ask for these ------------------------------------------

    /// Undoes the measures on the process of `pid` (every thread back to Normal,
    /// evidence reset) and starts its [`CONVALESCENCE`]. Returns the highest level its
    /// threads had. If it keeps misbehaving afterwards it will go up again.
    pub fn revert(&mut self, pid: u32, _auth: &HumanAuthorization) -> Option<Level> {
        let group = self.processes.get(&pid)?.group;
        let mut before = Level::Normal;
        for p in self.processes.values_mut().filter(|p| p.group == group) {
            before = before.max(p.level);
            p.level = Level::Normal;
            p.counters = [0; 4];
        }
        self.convalescent.insert(group, CONVALESCENCE);
        Some(before)
    }

    /// Tolerance: what `pid` did was legitimate. Its recorded trace (and its lineage,
    /// if any) is learned as its program's own, and it is reverted. Returns the
    /// number of syscalls learned.
    pub fn tolerate(&mut self, pid: u32, auth: &HumanAuthorization) -> Option<usize> {
        let p = self.processes.get(&pid)?;
        let (program, recording) = (p.program.clone(), p.recording.clone());
        if let Some(parent) = p.parent.and_then(|pp| self.processes.get(&pp)) {
            let parent = parent.program.clone();
            self.profile.learn_lineage(&parent, &program);
        }
        self.profile.learn(&program, &recording);
        self.revert(pid, auth);
        Some(recording.len())
    }

    /// A person confirms `pid` was a threat: its novel sequences go to immune memory.
    /// This hardens, but it still takes a person: a false memory is autoimmunity.
    pub fn confirm_threat(&mut self, pid: u32, name: &str, _auth: &HumanAuthorization) -> Option<&Signature> {
        let p = self.processes.get(&pid)?;
        let sig = Signature::new(String::from(name), p.novel.iter().copied())?;
        self.memory.remember(sig);
        self.memory.signatures().last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syscalls::Abi;
    use alloc::vec;

    const NORMAL: [u16; 8] = [0, 1, 3, 0, 1, 3, 5, 9];
    const ATTACK: [u16; 8] = [41, 42, 33, 33, 33, 59, 41, 42];

    fn engine() -> Engine {
        let mut profile = Profile::new(Abi::X86_64, 4);
        profile.min_experience = 100;
        for _ in 0..40 {
            profile.learn("web", &NORMAL.repeat(4));
        }
        profile.learn_lineage("web", "web");
        let thresholds = Thresholds { score: [1.0, 2.0, 4.0, 6.0], evidence: [1, 1, 5, 15] };
        Engine::new(profile, thresholds, Memory::default(), 10)
    }

    fn run(e: &mut Engine, pid: u32, syscalls: &[u16]) -> Vec<Escalation> {
        syscalls.iter().filter_map(|&nr| e.observe(Event::Syscall { pid, nr })).collect()
    }

    fn attacked() -> Vec<u16> {
        let mut t = NORMAL.to_vec();
        t.extend(ATTACK.repeat(6));
        t
    }

    #[test]
    fn self_does_not_escalate() {
        let mut e = engine();
        assert!(e.observe(Event::Appears { pid: 1, program: "web" }).is_none());
        assert!(run(&mut e, 1, &NORMAL.repeat(30)).is_empty());
        assert_eq!(e.level(1), Some(Level::Normal));
    }

    #[test]
    fn non_self_escalates_by_steps_and_never_goes_down() {
        let mut e = engine();
        e.observe(Event::Appears { pid: 1, program: "web" });
        let mut trace = NORMAL.repeat(5);
        trace.extend(ATTACK.repeat(6));
        let esc = run(&mut e, 1, &trace);
        let levels: Vec<Level> = esc.iter().map(|o| o.to).collect();
        assert_eq!(levels.last(), Some(&Level::Isolate), "{levels:?}");
        assert!(levels.windows(2).all(|w| w[0] < w[1]), "only up: {levels:?}");
        assert!(esc.iter().all(|o| o.from < o.to));
        // Isolating took more evidence than watching: it came later.
        assert!(esc.last().unwrap().syscalls > esc[0].syscalls);
        // Behaving well again does not lower the level: only a person does that.
        assert!(run(&mut e, 1, &NORMAL.repeat(30)).is_empty());
        assert_eq!(e.level(1), Some(Level::Isolate));
    }

    #[test]
    fn a_child_inherits_its_parents_level() {
        let mut e = engine();
        e.observe(Event::Appears { pid: 1, program: "web" });
        run(&mut e, 1, &attacked());
        let o = e.observe(Event::Fork { pid: 2, parent: 1, thread: false }).unwrap();
        assert_eq!(o.to, Level::Isolate);
        assert_eq!(o.reason, Reason::Inherited { parent: 1 });
        assert_eq!(e.descendants(1), vec![2]);
    }

    #[test]
    fn a_new_lineage_is_watched_and_a_new_program_is_logged() {
        let mut e = engine();
        e.observe(Event::Appears { pid: 1, program: "web" });
        e.observe(Event::Fork { pid: 2, parent: 1, thread: false });
        let o = e.observe(Event::Exec { pid: 2, program: "sh" }).unwrap();
        assert_eq!(o.to, Level::Watch);
        assert_eq!(o.reason, Reason::NovelLineage { parent: "web".into(), child: "sh".into() });
        let o = e.observe(Event::Appears { pid: 3, program: "miner" }).unwrap();
        assert_eq!((o.to, o.reason), (Level::Log, Reason::UnknownProgram));
    }

    #[test]
    fn tolerating_takes_a_person_and_learns() {
        let mut e = engine();
        let me = HumanAuthorization::from_person("marcos", "it is the backup job");
        e.observe(Event::Appears { pid: 1, program: "web" });
        let trace = attacked();
        assert!(!run(&mut e, 1, &trace).is_empty());
        assert_eq!(e.tolerate(1, &me), Some(trace.len()));
        assert_eq!(e.level(1), Some(Level::Normal));
        // What was tolerated is now self: another identical process does not escalate.
        e.observe(Event::Appears { pid: 7, program: "web" });
        let esc = run(&mut e, 7, &trace);
        assert!(esc.iter().all(|o| o.to < Level::Limit), "{esc:?}");
    }

    #[test]
    fn memory_recognizes_a_confirmed_threat_at_once() {
        let mut e = engine();
        let me = HumanAuthorization::from_person("marcos", "confirmed reverse shell");
        e.observe(Event::Appears { pid: 1, program: "web" });
        let trace = attacked();
        let first = run(&mut e, 1, &trace);
        let first_latency = first.iter().find(|o| o.to == Level::Isolate).unwrap().syscalls;
        assert!(e.confirm_threat(1, "reverse shell", &me).is_some());

        e.observe(Event::Appears { pid: 2, program: "web" });
        let second = run(&mut e, 2, &trace);
        let isolated = second.iter().find(|o| o.to == Level::Isolate).unwrap();
        assert!(matches!(isolated.reason, Reason::Recognized { .. }), "{:?}", isolated.reason);
        assert!(isolated.syscalls < first_latency, "{} vs {first_latency}", isolated.syscalls);
    }

    #[test]
    fn policy_isolation_is_recorded_and_inherited() {
        let mut e = engine();
        e.observe(Event::Appears { pid: 1, program: "web" });
        let o = e.impose_policy(1, "no process can read /etc/shadow", true).unwrap();
        assert_eq!((o.from, o.to), (Level::Normal, Level::Isolate));
        assert!(e.impose_policy(1, "again", false).is_none(), "already isolated: nothing to raise");
        assert_eq!(e.observe(Event::Fork { pid: 2, parent: 1, thread: false }).unwrap().to, Level::Isolate);
    }

    #[test]
    fn a_reverted_process_convalesces_but_its_children_and_the_memory_do_not() {
        let mut e = engine();
        let me = HumanAuthorization::from_person("marcos", "service restored after the incident");
        e.observe(Event::Appears { pid: 1, program: "web" });
        run(&mut e, 1, &attacked());
        e.observe(Event::Fork { pid: 2, parent: 1, thread: true });
        assert_eq!(e.level(2), Some(Level::Isolate), "a new thread inherits the measure");
        assert_eq!(e.revert(1, &me), Some(Level::Isolate));
        assert_eq!(e.level(2), Some(Level::Normal), "revert covers every thread of the process");

        // Coming out of the freeze looks odd: a new thread doing odd things is not acted on.
        e.observe(Event::Fork { pid: 3, parent: 1, thread: true });
        assert!(run(&mut e, 3, &ATTACK.repeat(6)).is_empty());
        // A child *process* is not covered: a shell spawned from it is still judged.
        e.observe(Event::Fork { pid: 4, parent: 1, thread: false });
        assert!(run(&mut e, 4, &ATTACK.repeat(6)).iter().any(|o| o.to == Level::Isolate));
        // Once the convalescence is spent, the process is judged again.
        run(&mut e, 1, &NORMAL.repeat((CONVALESCENCE as usize) / NORMAL.len()));
        e.observe(Event::Fork { pid: 5, parent: 1, thread: true });
        assert!(run(&mut e, 5, &ATTACK.repeat(6)).iter().any(|o| o.to == Level::Isolate));
    }

    #[test]
    fn immune_memory_still_works_during_convalescence() {
        let mut e = engine();
        let me = HumanAuthorization::from_person("marcos", "test");
        e.observe(Event::Appears { pid: 1, program: "web" });
        run(&mut e, 1, &attacked());
        e.confirm_threat(1, "reverse shell", &me).unwrap();
        e.revert(1, &me);
        e.observe(Event::Fork { pid: 2, parent: 1, thread: true });
        let esc = run(&mut e, 2, &attacked());
        assert!(esc.iter().any(|o| matches!(o.reason, Reason::Recognized { .. })), "{esc:?}");
    }

    #[test]
    fn execve_does_not_wash_the_level() {
        let mut e = engine();
        e.observe(Event::Appears { pid: 1, program: "web" });
        run(&mut e, 1, &attacked());
        e.observe(Event::Exec { pid: 1, program: "web" });
        assert_eq!(e.level(1), Some(Level::Isolate));
    }

    #[test]
    fn a_level_is_reached_exactly_when_its_sustained_peak_clears_the_threshold() {
        // Calibration (sustained_peaks) and the engine (consecutive counters) must
        // agree on every trace, or the calibrated false-positive rate is a lie.
        let e = engine();
        let model = e.profile().model_for("web").0;
        let mut seed = 1u32;
        for case in 0..200u32 {
            let mut trace = Vec::new();
            for _ in 0..40 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let chunk: &[u16] = if (seed >> 16) % 5 == 0 { &ATTACK } else { &NORMAL };
                trace.extend_from_slice(&chunk[..(seed >> 8) as usize % chunk.len() + 1]);
            }
            let peaks = Scorer::sustained_peaks(model, 10, &trace, e.thresholds().evidence);
            let mut eng = e.clone();
            eng.observe(Event::Appears { pid: case, program: "web" });
            let top = run(&mut eng, case, &trace).iter().map(|o| o.to).max().unwrap_or(Level::Normal);
            let expected = Level::ESCALATED
                .iter()
                .enumerate()
                .filter(|(i, _)| peaks[*i] >= e.thresholds().score[*i])
                .map(|(_, l)| *l)
                .max()
                .unwrap_or(Level::Normal);
            assert_eq!(top, expected, "case {case}: peaks {peaks:?}");
        }
    }

    #[test]
    fn sustained_peak_is_the_best_floor_of_e_in_a_row() {
        let s = [1.0, 5.0, 4.0, 6.0, 0.0, 9.0];
        assert_eq!(sustained_peak(&s, 1), 9.0);
        assert_eq!(sustained_peak(&s, 2), 4.0);
        assert_eq!(sustained_peak(&s, 3), 4.0);
        assert_eq!(sustained_peak(&s, 4), 1.0);
        assert_eq!(sustained_peak(&s, 7), f32::NEG_INFINITY);
    }

    #[test]
    fn top_scores_matches_what_the_engine_sees() {
        let e = engine();
        let model = e.profile().model_for("web").0;
        let mut trace = NORMAL.repeat(3);
        trace.extend(ATTACK);
        let top = Scorer::top_scores(model, 10, &trace, 3);
        let mut s = Scorer::new(4, 10);
        let mut all: Vec<f32> = trace.iter().map(|&nr| s.step(model, nr).score).collect();
        all.sort_by(|a, b| b.total_cmp(a));
        assert_eq!(top, all[..3]);
    }
}
