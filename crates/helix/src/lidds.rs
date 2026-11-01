//! Gate 1a'' (docs/fase1.md): LID-DS 2021, the first recorded dataset that says which
//! program made each call. lab/lidds_export.py turns every recording into a capture in
//! the bus's line format; here the captures go through the same `Tracker`, `Recorder`
//! and `Engine` as a live run: learned from training/, calibrated on validation/,
//! judged on test/, one model per program.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::thread;

use helix_immune::{Engine, Event, Level, Memory, Settings};
use serde::{Deserialize, Serialize};

use crate::datasets::Half;
use crate::learn::{self, Recorder};
use crate::sensor::{self, Ev, Tracker};
use crate::state::State;

/// What lidds_export.py wrote next to each capture.
#[derive(Deserialize)]
struct Meta {
    exploit: bool,
    exploit_line: Option<usize>,
}

pub struct Recording {
    pub name: String,
    log: PathBuf,
    pub attack: bool,
    /// Line of the capture where the attack starts (past the end if it never got to it).
    attack_at: usize,
}

pub struct Scenario {
    pub name: String,
    pub training: Vec<Recording>,
    pub validation: Vec<Recording>,
    pub test: Vec<(Half, Recording)>,
    /// Attack recordings found in training/ or validation/, left out of both.
    pub left_out: usize,
}

fn recordings(dir: &Path) -> Result<Vec<Recording>, String> {
    let mut metas: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    metas.sort();
    metas
        .into_iter()
        .map(|meta| {
            let text = fs::read_to_string(&meta).map_err(|e| format!("{}: {e}", meta.display()))?;
            let m: Meta = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", meta.display()))?;
            let name = meta.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            Ok(Recording {
                log: meta.with_extension("log"),
                name,
                attack: m.exploit,
                attack_at: m.exploit_line.unwrap_or(usize::MAX),
            })
        })
        .collect()
}

/// Loads every scenario under `root` (a folder of exported scenarios, or one of them).
pub fn load(root: &Path) -> Result<Vec<Scenario>, String> {
    let dirs: Vec<PathBuf> = if root.join("training").is_dir() {
        vec![root.to_path_buf()]
    } else {
        let mut d: Vec<PathBuf> = fs::read_dir(root)
            .map_err(|e| format!("{}: {e}", root.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("training").is_dir())
            .collect();
        d.sort();
        d
    };
    if dirs.is_empty() {
        return Err(format!("no exported LID-DS scenario under {} (see lab/lidds_export.py)", root.display()));
    }
    dirs.iter()
        .map(|dir| {
            let (training, attacks_t): (Vec<_>, Vec<_>) =
                recordings(&dir.join("training"))?.into_iter().partition(|r| !r.attack);
            let (validation, attacks_v): (Vec<_>, Vec<_>) =
                recordings(&dir.join("validation"))?.into_iter().partition(|r| !r.attack);
            let test = recordings(&dir.join("test"))?
                .into_iter()
                .enumerate()
                .map(|(i, r)| (if i % 2 == 0 { Half::Dev } else { Half::Test }, r))
                .collect();
            let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            Ok(Scenario { name, training, validation, test, left_out: attacks_t.len() + attacks_v.len() })
        })
        .collect()
}

/// Calls `f` with each line of a recording's capture.
fn each_line(r: &Recording, f: impl FnMut(&str) -> bool) -> Result<(), String> {
    let file = File::open(&r.log).map_err(|e| format!("{}: {e}", r.log.display()))?;
    sensor::lossy_lines(BufReader::new(file), f);
    Ok(())
}

/// Cuts recordings into traces as `helix learn` does, each recording on its own.
fn record(recordings: &[Recording]) -> Result<Recorder, String> {
    let mut rec = Recorder::default();
    for r in recordings {
        let mut tracker = Tracker::new(false);
        each_line(r, |line| {
            if let Some(l) = sensor::parse(line) {
                for ev in tracker.translate(&l).0 {
                    rec.feed(&ev);
                }
            }
            true
        })?;
        rec.close_all();
    }
    Ok(rec)
}

/// Learns a scenario's self from training/ and calibrates it on validation/.
pub fn train(s: &Scenario, settings: &Settings) -> Result<State, String> {
    learn::learn(&record(&s.training)?, &record(&s.validation)?, settings)
}

/// What one test recording came to, per escalated level (log, watch, limit, isolate).
#[derive(Clone, Debug, Serialize)]
pub struct Verdict {
    pub name: String,
    pub attack: bool,
    /// Reached the level before the attack (anywhere, in a normal recording).
    pub false_alarm: [bool; 4],
    /// Reached it from the moment of the attack on.
    pub detected: [bool; 4],
}

fn tid(ev: &Ev) -> u32 {
    match ev {
        Ev::Appears(t, _) | Ev::Fork(t, _, _) | Ev::Exec(t, _) | Ev::Syscall(t, _) | Ev::Exit(t) => *t,
    }
}

fn judge_one(engine: &mut Engine, r: &Recording) -> Result<Verdict, String> {
    let mut tracker = Tracker::new(false);
    let mut tasks = BTreeSet::new();
    let (mut early, mut late) = ([false; 4], [false; 4]);
    let mut at = 0usize;
    each_line(r, |line| {
        if let Some(l) = sensor::parse(line) {
            for ev in tracker.translate(&l).0 {
                tasks.insert(tid(&ev));
                if let Some(e) = engine.observe(ev.as_event()) {
                    let seen = if r.attack && at >= r.attack_at { &mut late } else { &mut early };
                    for (i, level) in Level::ESCALATED.iter().enumerate() {
                        seen[i] |= *level <= e.to;
                    }
                }
            }
        }
        at += 1;
        true
    })?;
    // The recording is over: its tasks end, so nothing carries into the next one.
    for t in tasks {
        engine.observe(Event::Exit { pid: t });
    }
    Ok(Verdict { name: r.name.clone(), attack: r.attack, false_alarm: early, detected: late })
}

/// Judges the recordings of one half, in parallel, each with a fresh view of the engine.
pub fn judge(state: &State, s: &Scenario, half: Half, window: usize) -> Result<Vec<Verdict>, String> {
    let recs: Vec<&Recording> = s.test.iter().filter(|(h, _)| *h == half).map(|(_, r)| r).collect();
    let engine = Engine::new(state.profile.clone(), state.thresholds, Memory::default(), window);
    let workers = thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    let chunk = recs.len().div_ceil(workers).max(1);
    thread::scope(|sc| {
        let handles: Vec<_> = recs
            .chunks(chunk)
            .map(|part| {
                let mut engine = engine.clone();
                sc.spawn(move || part.iter().map(|r| judge_one(&mut engine, r)).collect::<Result<Vec<_>, _>>())
            })
            .collect();
        let mut all = Vec::new();
        for h in handles {
            all.extend(h.join().map_err(|_| "a judging worker panicked".to_string())??);
        }
        Ok(all)
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct LevelRow {
    pub level: &'static str,
    pub false_alarms: usize,
    pub false_alarm_rate: f64,
    pub detected: usize,
    pub detection_rate: f64,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub scenario: String,
    pub half: &'static str,
    pub window: usize,
    pub thresholds: [f32; 4],
    pub training: usize,
    pub validation: usize,
    pub left_out: usize,
    pub recordings: usize,
    pub attacks: usize,
    pub levels: Vec<LevelRow>,
    pub verdicts: Vec<Verdict>,
}

impl Report {
    pub fn level(&self, name: &str) -> &LevelRow {
        self.levels.iter().find(|l| l.level == name).expect("every escalated level has a row")
    }

    /// The criteria of gate 1a'' (docs/fase1.md): (what, value, limit, met).
    pub fn criteria(&self) -> [(&'static str, f64, f64, bool); 3] {
        let (fa_limit, fa_isolate, det) = (
            self.level("limit").false_alarm_rate,
            self.level("isolate").false_alarm_rate,
            self.level("limit").detection_rate,
        );
        [
            ("recordings with a false alarm at limit+", fa_limit, 0.01, fa_limit <= 0.01),
            ("recordings with a false alarm at isolate", fa_isolate, 0.0025, fa_isolate <= 0.0025),
            ("attack recordings detected at limit+", det, 0.90, det >= 0.90),
        ]
    }
}

fn rate(n: usize, of: usize) -> f64 {
    if of == 0 { 0.0 } else { n as f64 / of as f64 }
}

pub fn report(s: &Scenario, state: &State, half: Half, window: usize, verdicts: Vec<Verdict>) -> Report {
    let attacks = verdicts.iter().filter(|v| v.attack).count();
    let levels = Level::ESCALATED
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let false_alarms = verdicts.iter().filter(|v| v.false_alarm[i]).count();
            let detected = verdicts.iter().filter(|v| v.attack && v.detected[i]).count();
            LevelRow {
                level: l.name(),
                false_alarms,
                false_alarm_rate: rate(false_alarms, verdicts.len()),
                detected,
                detection_rate: rate(detected, attacks),
            }
        })
        .collect();
    Report {
        scenario: s.name.clone(),
        half: half.name(),
        window,
        thresholds: state.thresholds.score,
        training: s.training.len(),
        validation: s.validation.len(),
        left_out: s.left_out,
        recordings: verdicts.len(),
        attacks,
        levels,
        verdicts,
    }
}

/// Learns, calibrates and judges one half of one scenario with this window.
pub fn evaluate(s: &Scenario, half: Half, window: usize) -> Result<Report, String> {
    let settings = Settings { window, ..Settings::default() };
    let state = train(s, &settings)?;
    let verdicts = judge(&state, s, half, window)?;
    Ok(report(s, &state, half, window, verdicts))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny exported scenario: a server that reads and writes, and in the attack
    /// recording a shell that appears halfway and does something else entirely.
    fn scenario(dir: &Path) {
        let normal = |n: usize| -> String {
            let mut s = String::from("A 1 server\n");
            for i in 0..n {
                s += &format!("S 1 {}\nS 1 {}\n", i % 3, 1 + i % 2);
            }
            s + "X 1\n"
        };
        let write = |split: &str, name: &str, log: &str, exploit: Option<usize>| {
            fs::create_dir_all(dir.join(split)).unwrap();
            fs::write(dir.join(split).join(format!("{name}.log")), log).unwrap();
            let meta = format!(
                "{{\"exploit\": {}, \"exploit_line\": {}}}",
                exploit.is_some(),
                exploit.map_or("null".into(), |l| l.to_string())
            );
            fs::write(dir.join(split).join(format!("{name}.json")), meta).unwrap();
        };
        for i in 0..6 {
            write("training", &format!("t{i}"), &normal(1500), None);
        }
        for i in 0..3 {
            write("validation", &format!("v{i}"), &normal(1500), None);
        }
        let mut attack = normal(300).replace("X 1\n", "");
        let at = attack.lines().count();
        attack += "F 1 2 2\nE 2 sh ?\n";
        for i in 0..400 {
            attack += &format!("S 2 {}\n", 200 + i % 50);
        }
        attack += "X 2\nX 1\n";
        for i in 0..4 {
            write("test", &format!("n{i}"), &normal(1500), None);
            write("test", &format!("x{i}"), &attack, Some(at));
        }
    }

    #[test]
    fn an_attack_after_its_start_is_detected_and_normal_runs_stay_quiet() {
        let dir = std::env::temp_dir().join(format!("helix-lidds-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        scenario(&dir);
        let s = load(&dir).unwrap().remove(0);
        assert_eq!((s.training.len(), s.validation.len(), s.test.len()), (6, 3, 8));
        // n0 x0 n1 x1 ... sorted by name: n0 n1 n2 n3 x0 x1 x2 x3 → even dev, odd test.
        let dev: Vec<&str> = s.test.iter().filter(|(h, _)| *h == Half::Dev).map(|(_, r)| r.name.as_str()).collect();
        assert_eq!(dev, vec!["n0", "n2", "x0", "x2"]);
        let r = evaluate(&s, Half::Test, 50).unwrap();
        assert_eq!((r.recordings, r.attacks), (4, 2));
        assert_eq!(r.level("limit").false_alarms, 0, "{:?}", r.verdicts);
        assert_eq!(r.level("limit").detected, 2, "{:?}", r.verdicts);
        fs::remove_dir_all(&dir).unwrap();
    }
}
