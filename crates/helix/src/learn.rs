//! `helix learn`: from a capture of normal activity to a calibrated state.
//!
//! The capture is cut into traces (one per task image: from fork or execve to the
//! next execve or exit) exactly as the engine sees processes, and split **in time**:
//! self is learned from the first part and the thresholds are calibrated on the
//! last, which the profile never saw. Long-lived processes are cut at the boundary
//! and land on both sides, as in deployment: learned from their past, judged on
//! their future. (Splitting by trace instead once put a server's whole main thread
//! on the calibration side, and the profile never learned its accept loop:
//! docs/fase1.md, gate 1b, attempt 1.)

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::BufRead;

use helix_immune::{Abi, Settings, calibrate_held_out, train_and_calibrate};

use crate::sensor::{Ev, Tracker, parse};
use crate::state::{Learned, State};

/// Cuts an event stream into traces and collects lineages.
#[derive(Default)]
pub struct Recorder {
    open: HashMap<u32, (String, Vec<u16>)>,
    pub traces: Vec<(String, Vec<u16>)>,
    pub lineages: BTreeSet<(String, String)>,
}

impl Recorder {
    pub fn feed(&mut self, ev: &Ev) {
        let unknown = || helix_immune::engine::UNKNOWN.to_string();
        match ev {
            Ev::Appears(t, p) => {
                self.close(*t);
                self.open.insert(*t, (p.clone(), Vec::new()));
            }
            Ev::Fork(child, parent, _) => {
                let p = self.open.get(parent).map_or_else(unknown, |x| x.0.clone());
                self.close(*child);
                self.open.insert(*child, (p, Vec::new()));
            }
            Ev::Exec(t, p) => {
                let before = self.open.get(t).map(|x| x.0.clone());
                self.close(*t);
                if let Some(b) = before.filter(|b| *b != unknown()) {
                    self.lineages.insert((b, p.clone()));
                }
                self.open.insert(*t, (p.clone(), Vec::new()));
            }
            Ev::Syscall(t, nr) => self.open.entry(*t).or_insert_with(|| (unknown(), Vec::new())).1.push(*nr),
            Ev::Exit(t) => self.close(*t),
        }
    }

    fn close(&mut self, t: u32) {
        if let Some((p, trace)) = self.open.remove(&t) {
            if !trace.is_empty() {
                self.traces.push((p, trace));
            }
        }
    }

    fn running(&self) -> Vec<u32> {
        let mut tids: Vec<u32> = self.open.keys().copied().collect();
        tids.sort_unstable();
        tids
    }

    /// Closes whatever is still running (in tid order, for determinism).
    pub fn finish(mut self) -> Self {
        self.close_all();
        self
    }

    /// Closes every running task and carries on (a recording ended; the next one
    /// starts with no tasks).
    pub fn close_all(&mut self) {
        for t in self.running() {
            self.close(t);
        }
    }

    /// Cuts every running task here: what it did so far stays in `self`, and the
    /// returned recorder carries on with the same tasks (and programs) from now on.
    fn split_off(&mut self) -> Recorder {
        let mut next = Recorder::default();
        for t in self.running() {
            if let Some((p, trace)) = self.open.remove(&t) {
                if !trace.is_empty() {
                    self.traces.push((p.clone(), trace));
                }
                next.open.insert(t, (p, Vec::new()));
            }
        }
        next
    }
}

/// Reads a capture and splits it in time: the first `1 - calibration_share` of its
/// events go to the first recorder (learning), the rest to the second (calibration).
pub fn record(capture: impl BufRead, calibration_share: f64) -> (Recorder, Recorder) {
    let mut lines: Vec<String> = Vec::new();
    crate::sensor::lossy_lines(capture, |l| {
        lines.push(l.to_string());
        true
    });
    let cut = ((1.0 - calibration_share.clamp(0.0, 1.0)) * lines.len() as f64) as usize;
    let mut tracker = Tracker::new(false);
    let mut learn = Recorder::default();
    let mut calibrate = None;
    for (i, line) in lines.iter().enumerate() {
        if i == cut {
            calibrate = Some(learn.split_off());
        }
        let Some(l) = parse(line) else { continue };
        let rec = calibrate.as_mut().unwrap_or(&mut learn);
        for ev in tracker.translate(&l).0 {
            rec.feed(&ev);
        }
    }
    let calibrate = calibrate.unwrap_or_else(|| learn.split_off());
    (learn.finish(), calibrate.finish())
}

/// Learns self from `learn` and calibrates the thresholds on `calibrate`.
pub fn learn(learn: &Recorder, calibrate: &Recorder, settings: &Settings) -> Result<State, String> {
    let train: Vec<(&str, &[u16])> = learn.traces.iter().map(|(p, t)| (p.as_str(), t.as_slice())).collect();
    let held: Vec<(&str, &[u16])> = calibrate.traces.iter().map(|(p, t)| (p.as_str(), t.as_slice())).collect();
    if train.is_empty() || held.is_empty() {
        return Err(format!(
            "{} traces to learn and {} to calibrate: not enough (capture for longer)",
            train.len(),
            held.len()
        ));
    }
    let lineages: Vec<(&str, &str)> = learn.lineages.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let (profile, _) = train_and_calibrate(Abi::X86_64, settings, &train, &lineages);
    let cal = calibrate_held_out(&profile, settings, &held);

    let mut programs: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for (p, t) in &train {
        let e = programs.entry((*p).to_string()).or_default();
        e.0 += 1;
        e.1 += t.len() as u64;
    }
    Ok(State {
        settings: *settings,
        profile,
        thresholds: cal.thresholds,
        memory: Default::default(),
        learned: Learned {
            train_traces: train.len(),
            held_out_traces: held.len(),
            programs,
            lineages: learn.lineages.iter().cloned().collect(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPTURE: &str = "\
Attaching 6 probes...
A 10 python3
S 10 0
S 10 1
F 10 11 11
S 11 56
E 11 sh /usr/bin/sh
S 11 59
S 11 1
F 11 12 12
E 12 wc /usr/bin/wc
S 12 0
X 12
X 11
S 10 3
";

    #[test]
    fn a_capture_is_cut_into_images_with_their_lineages() {
        let (rec, _) = record(CAPTURE.as_bytes(), 0.0);
        let got: Vec<(&str, &[u16])> = rec.traces.iter().map(|(p, t)| (p.as_str(), t.as_slice())).collect();
        assert_eq!(got, vec![("python3", &[56][..]), ("wc", &[0]), ("sh", &[59, 1]), ("python3", &[0, 1, 3])]);
        let lin: Vec<_> = rec.lineages.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        assert_eq!(lin, vec![("python3", "sh"), ("sh", "wc")]);
    }

    #[test]
    fn a_long_lived_process_lands_on_both_sides_of_the_split() {
        // 15 lines; the cut falls just before "S 11 59". The server (10) was running
        // then, so it contributes to learning *and* to calibration.
        let (learn, calibrate) = record(CAPTURE.as_bytes(), 0.5);
        let progs = |r: &Recorder| r.traces.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
        assert!(progs(&learn).contains(&"python3".to_string()), "{:?}", progs(&learn));
        assert!(progs(&calibrate).contains(&"python3".to_string()), "{:?}", progs(&calibrate));
        let server_learned: usize = learn.traces.iter().filter(|(p, _)| p == "python3").map(|(_, t)| t.len()).sum();
        let server_held: usize = calibrate.traces.iter().filter(|(p, _)| p == "python3").map(|(_, t)| t.len()).sum();
        assert_eq!((server_learned, server_held), (3, 1), "56 + [0, 1] learned, [3] judged later");
    }
}
