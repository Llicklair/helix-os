//! Graded response (whitepaper: "registrar, vigilar, limitar, aislar") and the golden
//! rule: the AI may only harden, never grant.
//!
//! An [`Escalation`] can only be built inside this crate, and its constructor requires
//! the new level to be *higher* than the previous one. There is no escalation that
//! lowers a level and none that grants a permission: undoing is a person's call
//! ([`crate::HumanAuthorization`]).

use alloc::string::String;
use alloc::vec::Vec;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// A process's response level. Variant order is severity order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Level {
    Normal,
    /// Written to the audit log. No effect on the process.
    Log,
    /// The user is told and the full trace is kept as evidence.
    Watch,
    /// Resources (CPU) are cut without stopping it.
    Limit,
    /// Frozen in quarantine, not killed: the evidence is preserved.
    Isolate,
}

impl Level {
    /// Levels that carry a measure, weakest first.
    pub const ESCALATED: [Level; 4] = [Level::Log, Level::Watch, Level::Limit, Level::Isolate];

    pub fn name(self) -> &'static str {
        match self {
            Level::Normal => "normal",
            Level::Log => "log",
            Level::Watch => "watch",
            Level::Limit => "limit",
            Level::Isolate => "isolate",
        }
    }

    /// Index in [`Level::ESCALATED`] (None for Normal).
    pub fn index(self) -> Option<usize> {
        Level::ESCALATED.iter().position(|&l| l == self)
    }
}

/// Why a process goes up a level. This is what the user is told.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Reason {
    /// Its behavior strays from self.
    Behavior {
        /// Mean surprise (bits per syscall) over the window when it was decided.
        score: f32,
        /// Threshold of the level reached.
        threshold: f32,
        /// Syscalls during which the window stayed above that threshold (evidence).
        evidence: u32,
        /// The last syscalls before the decision, oldest first.
        recent: Vec<u16>,
        /// Whether it was judged by its program's own model (or the general one).
        own_model: bool,
    },
    /// A program launched another one it had never launched before.
    NovelLineage { parent: String, child: String },
    /// A program with no previous experience on this machine.
    UnknownProgram,
    /// Matches an already confirmed threat (immune memory).
    Recognized { signature: String, matches: u32 },
    /// Inherited from its parent: forking does not escape a measure.
    Inherited { parent: u32 },
    /// Broke a rule of the deterministic policy (innate immunity).
    /// `blocked`: the kernel stopped the call before it took effect; otherwise the
    /// law could only react after it.
    Policy { rule: String, blocked: bool },
}

/// A hardening measure on a process. `non_exhaustive`: nobody outside this crate
/// can build one, so every escalation passes through [`Escalation::new`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct Escalation {
    pub pid: u32,
    pub program: String,
    pub from: Level,
    pub to: Level,
    pub reason: Reason,
    /// Syscalls seen from the process when it was decided (response latency).
    pub syscalls: u64,
}

impl Escalation {
    pub(crate) fn new(
        pid: u32,
        program: String,
        from: Level,
        to: Level,
        reason: Reason,
        syscalls: u64,
    ) -> Option<Self> {
        // The golden rule, at its only gate: an escalation always hardens.
        (to > from).then_some(Self { pid, program, from, to, reason, syscalls })
    }
}

/// Thresholds for each escalated level ([`Level::ESCALATED`]).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Thresholds {
    /// Mean surprise over the window (bits per syscall) that counts as evidence.
    pub score: [f32; 4],
    /// *Consecutive* syscalls with the window above the threshold needed to act.
    /// Strong responses require sustained evidence; a long-lived process does not
    /// get there by adding up rare, scattered blips over hours.
    pub evidence: [u32; 4],
}

impl Thresholds {
    /// Default evidence: log and watch on the first signal; limit when the deviation
    /// lasts 10 syscalls in a row; isolate, 30.
    pub const EVIDENCE: [u32; 4] = [1, 1, 10, 30];
    /// Minimum effect size (bits per syscall over the window): below this a
    /// deviation is not evidence, however regular the workload that was learned.
    pub const FLOOR: [f32; 4] = [0.5, 1.0, 2.0, 4.0];

    /// Level matching some evidence counters.
    pub fn level(&self, counters: &[u32; 4]) -> Level {
        let mut level = Level::Normal;
        for (i, &l) in Level::ESCALATED.iter().enumerate() {
            if counters[i] >= self.evidence[i] {
                level = l;
            }
        }
        level
    }

    /// Calibrates the thresholds so that, on normal processes *not seen in training*,
    /// each level fires on at most the fraction `false_rate[i]` of them, and never
    /// below `floor[i]`.
    ///
    /// `peaks[j][i]` is the highest score normal process `j` held for `evidence[i]`
    /// consecutive syscalls (see [`crate::Scorer::sustained_peaks`]): the process
    /// reaches level `i` exactly when that peak clears the threshold.
    pub fn calibrate(peaks: &[[f32; 4]], evidence: [u32; 4], false_rate: [f64; 4], floor: [f32; 4]) -> Self {
        Self::calibrate_with(peaks, evidence, false_rate, floor, false)
    }

    /// `calibrate`; with `widen`, a level whose false rate the held-out processes are too few to
    /// resolve (fewer than `1 / false_rate`, so that its threshold would be the largest peak seen,
    /// just above it) gets the largest peak plus the distance from the median peak to it: past what
    /// a few processes showed, the tail is not known, and the spread of what they showed is the
    /// measure at hand. Hélix's kernel calibrates so (a machine's first boot learns two minutes:
    /// docs/nucleo.md, N14); the lab, with thousands of traces, as `calibrate`.
    pub fn calibrate_with(
        peaks: &[[f32; 4]],
        evidence: [u32; 4],
        false_rate: [f64; 4],
        floor: [f32; 4],
        widen: bool,
    ) -> Self {
        let mut score = [0f32; 4];
        let mut below = 0f32;
        for i in 0..4 {
            let mut stat: Vec<f32> = peaks.iter().map(|p| p[i]).collect();
            stat.sort_by(|a, b| b.total_cmp(a));
            let allowed = (false_rate[i] * stat.len() as f64) as usize;
            let few = (false_rate[i] * stat.len() as f64) < 1.0;
            let t = match stat.get(allowed) {
                Some(&max) if widen && few && max.is_finite() => {
                    let median = stat[stat.len() / 2];
                    next_up(max + (max - if median.is_finite() { median } else { max }).max(0.0))
                }
                // Just above the first process that must not fire.
                Some(&x) if x.is_finite() => next_up(x),
                _ => 0.0,
            };
            // A stronger level never fires before a weaker one.
            below = below.max(t).max(floor[i]);
            score[i] = below;
        }
        Self { score, evidence }
    }
}

/// The smallest `f32` strictly greater than `x`.
fn next_up(x: f32) -> f32 {
    if x == 0.0 {
        f32::from_bits(1)
    } else if x > 0.0 {
        f32::from_bits(x.to_bits() + 1)
    } else {
        f32::from_bits(x.to_bits() - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn with_too_few_processes_for_the_rate_the_threshold_is_widened_past_the_largest() {
        // Ten processes: a rate of 1 in 200 cannot be resolved, so the largest peak would be the
        // threshold. Widened: the largest (2) plus its distance from the median (1).
        let mut peaks = vec![[1.0f32; 4]; 9];
        peaks.push([2.0; 4]);
        let rates = [0.005; 4];
        let plain = Thresholds::calibrate_with(&peaks, Thresholds::EVIDENCE, rates, [0.0; 4], false);
        let wide = Thresholds::calibrate_with(&peaks, Thresholds::EVIDENCE, rates, [0.0; 4], true);
        assert!(plain.score[0] > 2.0 && plain.score[0] < 2.001, "{:?}", plain.score);
        assert!(wide.score[0] > 3.0 && wide.score[0] < 3.001, "{:?}", wide.score);
        // With enough processes for the rate, widening changes nothing.
        let many: Vec<[f32; 4]> = (0..400).map(|i| [i as f32 / 100.0; 4]).collect();
        let a = Thresholds::calibrate_with(&many, Thresholds::EVIDENCE, rates, [0.0; 4], false);
        let b = Thresholds::calibrate_with(&many, Thresholds::EVIDENCE, rates, [0.0; 4], true);
        assert_eq!(a.score, b.score);
    }

    #[test]
    fn an_escalation_never_lowers_or_repeats_a_level() {
        let r = || Reason::UnknownProgram;
        assert!(Escalation::new(1, "x".into(), Level::Watch, Level::Log, r(), 0).is_none());
        assert!(Escalation::new(1, "x".into(), Level::Watch, Level::Watch, r(), 0).is_none());
        assert!(Escalation::new(1, "x".into(), Level::Watch, Level::Isolate, r(), 0).is_some());
    }

    #[test]
    fn the_level_is_the_highest_with_enough_evidence() {
        let t = Thresholds { score: [1.0, 2.0, 3.0, 4.0], evidence: [1, 1, 10, 30] };
        assert_eq!(t.level(&[0, 0, 0, 0]), Level::Normal);
        assert_eq!(t.level(&[5, 5, 9, 9]), Level::Watch);
        assert_eq!(t.level(&[50, 50, 10, 29]), Level::Limit);
        assert_eq!(t.level(&[50, 50, 50, 30]), Level::Isolate);
    }

    #[test]
    fn calibrate_honors_the_false_rate_on_the_calibration_data() {
        // 1000 normal processes; the j-th holds j/100 bits at every evidence length.
        let peaks: Vec<[f32; 4]> = (0..1000).map(|j| [j as f32 / 100.0; 4]).collect();
        let rates = [0.10, 0.05, 0.01, 0.001];
        let t = Thresholds::calibrate(&peaks, Thresholds::EVIDENCE, rates, [0.0; 4]);
        for (i, rate) in rates.iter().enumerate() {
            let fired = peaks.iter().filter(|p| p[i] >= t.score[i]).count();
            assert!(fired as f64 <= rate * 1000.0, "level {i}: {fired}");
            assert!(fired as f64 >= rate * 1000.0 - 1.0, "level {i} too strict: {fired}");
        }
        assert!(t.score.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn a_process_that_cannot_sustain_the_evidence_does_not_count() {
        // The first one peaks at 9 bits but never for 10 syscalls in a row.
        let peaks = vec![[9.0, 9.0, f32::NEG_INFINITY, f32::NEG_INFINITY], [1.0; 4]];
        let t = Thresholds::calibrate(&peaks, [1, 1, 10, 30], [0.0; 4], [0.0; 4]);
        assert!(t.score[0] > 9.0);
        assert!(t.score[2] >= t.score[1]);
    }

    #[test]
    fn the_floor_wins_over_a_too_regular_calibration() {
        let peaks = vec![[0.01; 4]; 100];
        let t = Thresholds::calibrate(&peaks, Thresholds::EVIDENCE, [0.05, 0.02, 0.0, 0.0], Thresholds::FLOOR);
        assert_eq!(t.score, Thresholds::FLOOR);
    }
}
