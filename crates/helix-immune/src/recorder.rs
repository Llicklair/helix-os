//! What learning keeps, within a budget (docs/nucleo.md, N14.3).
//!
//! Learning needs traces: `train_and_calibrate` learns from some and calibrates the thresholds on
//! the others. A task that lives as long as the machine (the desktop's) never ends, so its whole
//! life would never be a trace, and keeping every call of every task grows without bound: the
//! Hélix kernel's heap is 16 MiB. The recorder keeps calls by task, and:
//! - closes a task's trace every `segment` calls, and starts another: a long-lived task gives
//!   several traces, as several shorter processes would;
//! - keeps the segments of each task in a ring, and never holds more than `budget` calls in all:
//!   memory is bounded, whatever the machine does.
//!
//! The ring is what makes the budget cover the whole of the learning, and not only its beginning
//! (decided on 2026-12-07, docs/nucleo.md, N14.3). Before it, a recorder that was full kept
//! nothing more: on Hélix's own side the budget filled while the system was starting, the 120 s of
//! the person's use were never learned, and the engine then judged the desktop's file server
//! against what that server did while booting, and froze it. Now, when the budget is reached, the
//! task that has most kept lets its oldest segment go and the newest comes in, so every task keeps
//! its most recent life and no task crowds out the others. A segment goes whole, because the model
//! judges sequences: thinning the calls out would teach it sequences that nobody made.
//!
//! But the ring alone forgot the start (2026-12-10): on Hélix's side the budget fills, and the
//! segments the file server made while the system booted were its oldest, so they went. The next
//! boot, which starts the same way, found `fs` doing what it had forgotten, and limited it. So the
//! first half of the budget is kept as it comes, and never let go: the system's start and the
//! session's, which every boot does again. Only the other half is the ring, of the most recent.
//!
//! A new segment starts with no context, as a new process does: the model learns a start that the
//! task did not really make. That is a few calls in thousands.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;

/// A task's closed segments: those kept as they came, and the ring of the most recent.
#[derive(Default)]
struct Kept {
    first: Vec<Vec<u16>>,
    ring: VecDeque<Vec<u16>>,
}

pub struct Recorder<'a> {
    /// What each task is filling now.
    open: BTreeMap<u64, (&'a str, Vec<u16>)>,
    /// The segments each task has closed, its oldest first, by the task and the program it ran
    /// then: a task that runs another program (`execve`: the kernel calls `ended` first) keeps its
    /// number, and what it does after is the new program's, not the old one's (2026-12-10: keyed by
    /// the task alone, everything a WebKitWebProcess did was learned under the name of the process
    /// it was before its execve, and the next boot froze it as it started).
    done: BTreeMap<(u64, &'a str), Kept>,
    /// Calls in segments kept as they came (`Kept::first`), of all tasks: up to half the budget.
    pinned: usize,
    segment: usize,
    budget: usize,
    kept: usize,
    /// `stop`: nothing more is kept, not even by letting something go.
    stopped: bool,
    /// Which program started which (execve: the program before, the program after), each pair
    /// once, at most LINEAGES of them (docs/nucleo.md, N14: the engine's novel lineage).
    lineages: BTreeSet<(&'a str, &'a str)>,
}

/// The most pairs of programs kept: a machine has some tens; a few bytes each.
const LINEAGES: usize = 4096;

impl<'a> Recorder<'a> {
    /// Traces of at most `segment` calls, and at most `budget` calls kept in all.
    pub fn new(segment: usize, budget: usize) -> Self {
        assert!(segment > 0);
        Self {
            open: BTreeMap::new(),
            done: BTreeMap::new(),
            pinned: 0,
            segment,
            budget,
            kept: 0,
            stopped: false,
            lineages: BTreeSet::new(),
        }
    }

    /// Task `id`, of `program`, made call `nr`.
    pub fn call(&mut self, id: u64, program: &'a str, nr: u16) {
        if self.stopped || (self.kept >= self.budget && !self.let_the_oldest_go()) {
            return;
        }
        self.kept += 1;
        let closed = {
            let (name, trace) = self.open.entry(id).or_insert_with(|| (program, Vec::new()));
            trace.push(nr);
            if trace.len() >= self.segment { Some((*name, core::mem::take(trace))) } else { None }
        };
        if let Some((name, trace)) = closed {
            self.close(id, name, trace);
        }
    }

    /// Room for what comes: the oldest segment of the task that has most kept goes. Whether one
    /// did; it does not when every call kept is in a trace still open.
    ///
    /// A whole segment goes at once, so this looks at the tasks once every `segment` calls or so,
    /// and not on each: the kernel does it with interrupts off, on the way of every system call.
    fn let_the_oldest_go(&mut self) -> bool {
        let greediest = self
            .done
            .iter()
            .map(|(key, kept)| (kept.ring.iter().map(|t| t.len()).sum::<usize>(), *key))
            .max()
            .filter(|(kept, _)| *kept > 0);
        let Some((_, key)) = greediest else {
            return false;
        };
        match self.done.get_mut(&key).and_then(|kept| kept.ring.pop_front()) {
            Some(gone) => {
                self.kept -= gone.len();
                true
            }
            None => false,
        }
    }

    /// Task `id` ran another program (execve): its trace so far is closed, and the pair is kept.
    pub fn exec(&mut self, id: u64, before: &'a str, program: &'a str) {
        self.ended(id);
        if !self.stopped && self.lineages.len() < LINEAGES {
            self.lineages.insert((before, program));
        }
    }

    /// Task `id` ended: what it did is a trace.
    pub fn ended(&mut self, id: u64) {
        if let Some((name, trace)) = self.open.remove(&id)
            && !trace.is_empty()
        {
            self.close(id, name, trace);
        }
    }

    /// A segment closed: kept as it came while the first half of the budget has room, else in
    /// the task's ring.
    fn close(&mut self, id: u64, name: &'a str, trace: Vec<u16>) {
        let kept = self.done.entry((id, name)).or_default();
        if self.pinned + trace.len() <= self.budget / 2 {
            self.pinned += trace.len();
            kept.first.push(trace);
        } else {
            kept.ring.push_back(trace);
        }
    }

    /// Calls kept, of the budget.
    pub fn kept(&self) -> usize {
        self.kept
    }

    pub fn full(&self) -> bool {
        self.kept >= self.budget
    }

    /// Nothing more is kept from now on, and nothing kept is let go (the kernel, when its heap
    /// runs low): learning goes on with what it has.
    pub fn stop(&mut self) {
        self.budget = self.kept;
        self.stopped = true;
    }

    /// Every trace: those closed, by task and oldest first, then what the tasks still alive did,
    /// if at least `min` calls (a task that just started says too little to learn from).
    ///
    /// By task, and no longer in the order they closed: `train_and_calibrate` puts trace `i` in
    /// fold `i % folds`, so segments of the same task, which are next to each other here, fall in
    /// different folds, and every fold sees every task.
    pub fn traces(self, min: usize) -> Vec<(&'a str, Vec<u16>)> {
        self.into_parts(min).0
    }

    /// `traces`, and the pairs of programs (`exec`).
    #[allow(clippy::type_complexity)]
    pub fn into_parts(self, min: usize) -> (Vec<(&'a str, Vec<u16>)>, Vec<(&'a str, &'a str)>) {
        let lineages = self.lineages.into_iter().collect();
        let mut all: Vec<(&'a str, Vec<u16>)> = Vec::new();
        for ((_, name), kept) in self.done {
            all.extend(kept.first.into_iter().chain(kept.ring).map(|trace| (name, trace)));
        }
        all.extend(self.open.into_values().filter(|(_, t)| t.len() >= min.max(1)));
        (all, lineages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn a_task_that_ends_is_one_trace() {
        let mut r = Recorder::new(100, 1000);
        for nr in [1, 2, 3] {
            r.call(7, "sh", nr);
        }
        r.ended(7);
        assert_eq!(r.traces(1), vec![("sh", vec![1, 2, 3])]);
    }

    #[test]
    fn a_long_lived_task_gives_segments_and_its_open_rest() {
        let mut r = Recorder::new(4, 1000);
        for nr in 0..10 {
            r.call(1, "WebKitWebProcess", nr);
        }
        // 0..4 and 4..8 closed; 8, 9 still open.
        let t = r.traces(1);
        assert_eq!(
            t,
            vec![
                ("WebKitWebProcess", vec![0, 1, 2, 3]),
                ("WebKitWebProcess", vec![4, 5, 6, 7]),
                ("WebKitWebProcess", vec![8, 9]),
            ]
        );
    }

    #[test]
    fn too_short_an_open_rest_is_left_out() {
        let mut r = Recorder::new(4, 1000);
        for nr in 0..5 {
            r.call(1, "p", nr);
        }
        r.call(2, "q", 9);
        assert_eq!(r.traces(2), vec![("p", vec![0, 1, 2, 3])]);
    }

    #[test]
    fn nothing_past_the_budget() {
        let mut r = Recorder::new(1000, 5);
        for nr in 0..20 {
            r.call(nr as u64 % 2, "p", nr);
        }
        assert!(r.full());
        assert_eq!(r.kept(), 5);
        let kept: usize = r.traces(1).iter().map(|(_, t)| t.len()).sum();
        assert_eq!(kept, 5);
    }

    #[test]
    fn the_first_half_is_kept_as_it_came_and_the_rest_is_a_ring_of_the_newest() {
        let mut r = Recorder::new(4, 12);
        for nr in 0..40 {
            r.call(1, "fs", nr);
        }
        assert!(r.kept() <= 12, "never more than the budget: {} kept", r.kept());
        let kept: Vec<u16> = r.traces(1).into_iter().flat_map(|(_, t)| t).collect();
        assert!((0..4).all(|nr| kept.contains(&nr)), "the start stays (it is pinned): {kept:?}");
        assert!(!kept.contains(&4) && !kept.contains(&20), "the middle went: {kept:?}");
        assert!(kept.contains(&39), "the last call is there: {kept:?}");
    }

    #[test]
    fn the_task_with_most_kept_is_the_one_that_lets_a_segment_go() {
        let mut r = Recorder::new(2, 6);
        for nr in 0..2 {
            r.call(1, "net", nr); // says little, and says it first
        }
        for nr in 10..20 {
            r.call(2, "fs", nr); // chatty: it fills the budget, and pays for it itself
        }
        let traces = r.traces(1);
        assert!(
            traces.iter().any(|(name, t)| *name == "net" && t == &vec![0, 1]),
            "the quiet task keeps what it had: {traces:?}"
        );
    }

    #[test]
    fn with_nothing_closed_to_let_go_nothing_past_the_budget_is_kept() {
        // Every call kept is in a trace still open (a segment longer than the budget).
        let mut r = Recorder::new(1000, 5);
        for nr in 0..20 {
            r.call(1, "p", nr);
        }
        assert_eq!(r.kept(), 5);
    }

    #[test]
    fn a_task_that_runs_another_program_learns_it_under_the_new_name() {
        // The kernel ends the task's trace at execve (processes.rs), then the same task number
        // makes the new program's calls.
        let mut r = Recorder::new(2, 1000);
        for nr in 0..4 {
            r.call(7, "helix-kiosk", nr);
        }
        r.ended(7);
        for nr in 10..14 {
            r.call(7, "WebKitWebProcess", nr);
        }
        let traces = r.traces(1);
        let of =
            |who: &str| -> Vec<u16> { traces.iter().filter(|(n, _)| *n == who).flat_map(|(_, t)| t.clone()).collect() };
        assert_eq!(of("helix-kiosk"), vec![0, 1, 2, 3], "{traces:?}");
        assert_eq!(of("WebKitWebProcess"), vec![10, 11, 12, 13], "{traces:?}");
    }

    #[test]
    fn it_keeps_which_program_started_which_once() {
        let mut r = Recorder::new(100, 1000);
        r.call(1, "sh", 1);
        r.exec(1, "sh", "linux-check");
        r.call(1, "linux-check", 2);
        r.exec(1, "sh", "linux-check");
        let (traces, lineages) = r.into_parts(1);
        assert_eq!(lineages, vec![("sh", "linux-check")]);
        assert_eq!(traces.len(), 2, "the trace before the exec closed: {traces:?}");
    }

    #[test]
    fn stopped_it_keeps_nothing_more() {
        let mut r = Recorder::new(1000, 1000);
        r.call(1, "p", 1);
        r.call(1, "p", 2);
        r.stop();
        r.call(1, "p", 3);
        assert!(r.full());
        assert_eq!(r.traces(1), vec![("p", vec![1, 2])]);
    }

    #[test]
    fn tasks_are_kept_apart_and_named_by_their_first_call() {
        let mut r = Recorder::new(100, 1000);
        r.call(1, "a", 1);
        r.call(2, "b", 2);
        r.call(1, "a", 3);
        r.ended(2);
        r.ended(1);
        // By task (the ring is kept by task), not in the order they ended.
        assert_eq!(r.traces(1), vec![("a", vec![1, 3]), ("b", vec![2])]);
        // Ending an unknown task, or one twice, does nothing.
        let mut r = Recorder::new(100, 1000);
        r.ended(42);
        assert!(r.traces(1).is_empty());
    }
}
