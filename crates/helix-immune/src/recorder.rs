//! What learning keeps, within a budget (docs/nucleo.md, N14.3).
//!
//! Learning needs traces: `train_and_calibrate` learns from some and calibrates the thresholds on
//! the others. A task that lives as long as the machine (the desktop's) never ends, so its whole
//! life would never be a trace, and keeping every call of every task grows without bound: the
//! Hélix kernel's heap is 16 MiB. The recorder keeps calls by task, and:
//! - closes a task's trace every `segment` calls, and starts another: a long-lived task gives
//!   several traces, as several shorter processes would;
//! - stops keeping anything once `budget` calls are kept in all: memory is bounded, whatever the
//!   machine does. The learning then goes on with what it has.
//!
//! A new segment starts with no context, as a new process does: the model learns a start that the
//! task did not really make. That is a few calls in thousands.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

pub struct Recorder<'a> {
    open: BTreeMap<u64, (&'a str, Vec<u16>)>,
    done: Vec<(&'a str, Vec<u16>)>,
    segment: usize,
    budget: usize,
    kept: usize,
}

impl<'a> Recorder<'a> {
    /// Traces of at most `segment` calls, and at most `budget` calls kept in all.
    pub fn new(segment: usize, budget: usize) -> Self {
        assert!(segment > 0);
        Self { open: BTreeMap::new(), done: Vec::new(), segment, budget, kept: 0 }
    }

    /// Task `id`, of `program`, made call `nr`.
    pub fn call(&mut self, id: u64, program: &'a str, nr: u16) {
        if self.kept >= self.budget {
            return;
        }
        self.kept += 1;
        let (name, trace) = self.open.entry(id).or_insert_with(|| (program, Vec::new()));
        trace.push(nr);
        if trace.len() >= self.segment {
            let whole = (*name, core::mem::take(trace));
            self.done.push(whole);
        }
    }

    /// Task `id` ended: what it did is a trace.
    pub fn ended(&mut self, id: u64) {
        if let Some((name, trace)) = self.open.remove(&id)
            && !trace.is_empty()
        {
            self.done.push((name, trace));
        }
    }

    /// Calls kept, of the budget.
    pub fn kept(&self) -> usize {
        self.kept
    }

    pub fn full(&self) -> bool {
        self.kept >= self.budget
    }

    /// Nothing more is kept from now on, as if the budget were reached (the kernel, when its heap
    /// runs low): learning goes on with what it has.
    pub fn stop(&mut self) {
        self.budget = self.kept;
    }

    /// Every trace: those closed, then what the tasks still alive did, if at least `min` calls
    /// (a task that just started says too little to learn from).
    pub fn traces(self, min: usize) -> Vec<(&'a str, Vec<u16>)> {
        let mut all = self.done;
        all.extend(self.open.into_values().filter(|(_, t)| t.len() >= min.max(1)));
        all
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
        assert_eq!(r.traces(1), vec![("b", vec![2]), ("a", vec![1, 3])]);
        // Ending an unknown task, or one twice, does nothing.
        let mut r = Recorder::new(100, 1000);
        r.ended(42);
        assert!(r.traces(1).is_empty());
    }
}
