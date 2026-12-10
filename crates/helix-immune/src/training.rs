//! Training: learn self and calibrate the thresholds without fooling ourselves.
//!
//! Thresholds calibrated on the very traces the model learned would be far too
//! lenient (a model knows its training data by heart). So calibration uses k-fold
//! cross-validation: each fold is scored by a model that never saw it, exactly as a
//! new legitimate process will be scored in production. The final profile is then
//! learned from everything.

use alloc::vec::Vec;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::engine::Scorer;
use crate::profile::Profile;
use crate::response::Thresholds;
use crate::syscalls::Abi;

/// Training knobs.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Settings {
    /// N-gram length (1..=MAX_ORDER).
    pub order: usize,
    /// Syscalls in the scoring window.
    pub window: usize,
    /// Evidence (consecutive syscalls above threshold) required by each level.
    pub evidence: [u32; 4],
    /// Target fraction of unseen normal processes allowed to reach each level.
    pub false_rate: [f64; 4],
    /// Minimum threshold of each level (bits per syscall), see [`Thresholds::FLOOR`].
    #[cfg_attr(feature = "serde", serde(default = "default_floor"))]
    pub floor: [f32; 4],
    /// Cross-validation folds.
    pub folds: usize,
    /// Syscalls from which a program is judged by its own model.
    pub min_experience: u64,
    /// Widen a level's threshold when the held-out processes are too few for its false rate
    /// ([`Thresholds::calibrate_with`]). Off by default (the lab's evaluations).
    #[cfg_attr(feature = "serde", serde(default))]
    pub widen_when_few: bool,
}

impl Default for Settings {
    fn default() -> Self {
        // Window chosen on the ADFA-LD dev half (docs/evidencia.md): attacks there
        // are sustained deviations, which short windows miss.
        Self {
            order: 6,
            window: 200,
            evidence: Thresholds::EVIDENCE,
            false_rate: [0.05, 0.02, 0.005, 0.001],
            floor: Thresholds::FLOOR,
            folds: 5,
            min_experience: 2_000,
            widen_when_few: false,
        }
    }
}

#[cfg(feature = "serde")]
fn default_floor() -> [f32; 4] {
    Thresholds::FLOOR
}

/// What calibration found.
#[derive(Clone, Debug)]
pub struct Calibration {
    pub thresholds: Thresholds,
    /// Normal processes the thresholds were calibrated on (all held out).
    pub processes: usize,
}

/// A training trace: which program produced it and its syscalls.
pub type Trace<'a> = (&'a str, &'a [u16]);

/// Learns a profile from normal traces (plus the lineages seen) and calibrates the
/// thresholds by cross-validation.
pub fn train_and_calibrate(
    abi: Abi,
    settings: &Settings,
    traces: &[Trace<'_>],
    lineages: &[(&str, &str)],
) -> (Profile, Calibration) {
    let folds = settings.folds.max(2);
    let mut peaks: Vec<[f32; 4]> = Vec::with_capacity(traces.len());
    for f in 0..folds {
        let mut p = new_profile(abi, settings);
        for (i, &(program, trace)) in traces.iter().enumerate() {
            if i % folds != f {
                p.learn(program, trace);
            }
        }
        for (i, &(program, trace)) in traces.iter().enumerate() {
            if i % folds == f {
                let (model, _) = p.model_for(program);
                peaks.push(Scorer::sustained_peaks(model, settings.window, trace, settings.evidence));
            }
        }
    }
    let thresholds = Thresholds::calibrate_with(
        &peaks,
        settings.evidence,
        settings.false_rate,
        settings.floor,
        settings.widen_when_few,
    );

    let mut profile = new_profile(abi, settings);
    for &(program, trace) in traces {
        profile.learn(program, trace);
    }
    for &(parent, child) in lineages {
        profile.learn_lineage(parent, child);
    }
    (profile, Calibration { thresholds, processes: peaks.len() })
}

/// Calibrates the thresholds on normal traces set aside (never learned). With a
/// small training set this is steadier than cross-validation: extreme quantiles
/// estimated from a few hundred traces hinge on a handful of outliers.
pub fn calibrate_held_out(profile: &Profile, settings: &Settings, held_out: &[Trace<'_>]) -> Calibration {
    let peaks: Vec<[f32; 4]> = held_out
        .iter()
        .map(|&(program, trace)| {
            Scorer::sustained_peaks(profile.model_for(program).0, settings.window, trace, settings.evidence)
        })
        .collect();
    let thresholds = Thresholds::calibrate_with(
        &peaks,
        settings.evidence,
        settings.false_rate,
        settings.floor,
        settings.widen_when_few,
    );
    Calibration { thresholds, processes: peaks.len() }
}

fn new_profile(abi: Abi, settings: &Settings) -> Profile {
    let mut p = Profile::new(abi, settings.order);
    p.min_experience = settings.min_experience;
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Event};
    use crate::memory::Memory;
    use crate::response::Level;
    use alloc::vec;

    /// Varied normal traces: a "server" loop with noise, deterministic.
    fn normal_traces(n: usize) -> Vec<Vec<u16>> {
        let mut seed = 7u32;
        (0..n)
            .map(|_| {
                let mut t = vec![59, 12, 9, 21];
                for _ in 0..60 {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    match (seed >> 16) % 4 {
                        0 => t.extend([0, 1, 3]),
                        1 => t.extend([0, 0, 1, 3]),
                        2 => t.extend([257, 0, 3]),
                        _ => t.extend([7, 0, 1]),
                    }
                }
                t.push(231);
                t
            })
            .collect()
    }

    #[test]
    fn calibrated_thresholds_spare_unseen_normal_traces_and_catch_attacks() {
        let train = normal_traces(200);
        let refs: Vec<Trace<'_>> = train.iter().map(|t| ("srv", t.as_slice())).collect();
        let s = Settings { min_experience: 10, window: 20, ..Settings::default() };
        let (profile, cal) = train_and_calibrate(Abi::X86_64, &s, &refs, &[]);
        assert_eq!(cal.processes, 200);
        assert!(cal.thresholds.score.windows(2).all(|w| w[0] <= w[1]));

        let mut engine = Engine::new(profile, cal.thresholds, Memory::default(), s.window);
        // Fresh normal traces: nobody limited or isolated.
        for (pid, t) in normal_traces(300).into_iter().enumerate().skip(200) {
            let pid = pid as u32;
            engine.observe(Event::Appears { pid, program: "srv" });
            for &nr in &t {
                if let Some(e) = engine.observe(Event::Syscall { pid, nr }) {
                    assert!(e.to < Level::Limit, "false positive: {e:?}");
                }
            }
        }
        // A reverse shell in the middle of a normal trace: isolated.
        let mut attack = normal_traces(1).remove(0);
        attack.truncate(40);
        for _ in 0..8 {
            attack.extend([41, 42, 33, 33, 33, 59, 4, 5]);
        }
        engine.observe(Event::Appears { pid: 9999, program: "srv" });
        let top = attack.iter().filter_map(|&nr| engine.observe(Event::Syscall { pid: 9999, nr })).map(|e| e.to).max();
        assert_eq!(top, Some(Level::Isolate));
    }

    #[test]
    fn held_out_calibration_honors_the_rate_on_its_own_traces() {
        let train = normal_traces(100);
        let held = normal_traces(400).split_off(100);
        let refs: Vec<Trace<'_>> = train.iter().map(|t| ("srv", t.as_slice())).collect();
        let held_refs: Vec<Trace<'_>> = held.iter().map(|t| ("srv", t.as_slice())).collect();
        let s = Settings { min_experience: 10, window: 20, ..Settings::default() };
        let (profile, _) = train_and_calibrate(Abi::X86_64, &s, &refs, &[]);
        let cal = calibrate_held_out(&profile, &s, &held_refs);
        assert_eq!(cal.processes, 300);
        let mut engine = Engine::new(profile, cal.thresholds, Memory::default(), s.window);
        let mut limited = 0;
        for (pid, t) in held.iter().enumerate() {
            let pid = pid as u32;
            engine.observe(Event::Appears { pid, program: "srv" });
            let top = t.iter().filter_map(|&nr| engine.observe(Event::Syscall { pid, nr })).map(|e| e.to).max();
            limited += usize::from(top >= Some(Level::Limit));
        }
        assert!(limited as f64 <= s.false_rate[2] * 300.0, "{limited} limited");
    }
}
