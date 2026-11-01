//! Gate 1a: ADFA-LD evaluation, following the protocol fixed in docs/fase1.md.
//!
//! Every trace goes through the same `Engine` that runs live, so what is measured
//! is exactly what is deployed.

use std::collections::BTreeMap;
use std::thread;

use helix_immune::{
    Engine, Event, Level, Memory, Scorer, Settings, Thresholds, calibrate_held_out, train_and_calibrate,
};
use serde::Serialize;

use crate::datasets::{Dataset, Half, PROGRAM};

/// What happened to one trace.
#[derive(Clone, Copy, Debug)]
struct Outcome {
    max_score: f32,
    /// Syscalls of the process when it reached each escalated level.
    reached: [Option<u64>; 4],
}

impl Outcome {
    fn hit(&self, i: usize) -> bool {
        self.reached[i].is_some()
    }
}

fn run_traces(engine: &Engine, traces: &[&[u16]]) -> Vec<Outcome> {
    let workers = thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    let chunk = traces.len().div_ceil(workers).max(1);
    thread::scope(|s| {
        let handles: Vec<_> = traces
            .chunks(chunk)
            .map(|part| {
                let mut engine = engine.clone();
                s.spawn(move || {
                    part.iter().enumerate().map(|(i, t)| run_one(&mut engine, i as u32, t)).collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("evaluation worker panicked")).collect()
    })
}

fn run_one(engine: &mut Engine, pid: u32, trace: &[u16]) -> Outcome {
    let mut reached = [None; 4];
    engine.observe(Event::Appears { pid, program: PROGRAM });
    for &nr in trace {
        if let Some(e) = engine.observe(Event::Syscall { pid, nr }) {
            for (i, l) in Level::ESCALATED.iter().enumerate() {
                if *l <= e.to && reached[i].is_none() {
                    reached[i] = Some(e.syscalls);
                }
            }
        }
    }
    engine.observe(Event::Exit { pid });
    let (model, _) = engine.profile().model_for(PROGRAM);
    let max_score = Scorer::top_scores(model, engine.window(), trace, 1).first().copied().unwrap_or(0.0);
    Outcome { max_score, reached }
}

#[derive(Debug, Serialize)]
pub struct LevelReport {
    pub level: &'static str,
    /// Normal processes that reached this level or above.
    pub normal_rate: f64,
    pub normal_hits: usize,
    /// Attack processes that reached it.
    pub attack_trace_rate: f64,
    /// Attack runs with at least one process that reached it.
    pub run_rate: f64,
    pub run_hits: usize,
    /// Per attack kind: (runs detected, runs).
    pub per_kind: BTreeMap<String, (usize, usize)>,
    /// Median syscalls of the first detected process of each detected run.
    pub median_latency: Option<u64>,
    /// Attack runs no process of which reached this level.
    pub missed_runs: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub dataset: &'static str,
    pub half: &'static str,
    pub calibration: Calibrate,
    pub order: usize,
    pub window: usize,
    pub evidence: [u32; 4],
    pub false_rate_target: [f64; 4],
    pub thresholds: [f32; 4],
    pub training_traces: usize,
    pub normal_traces: usize,
    pub attack_traces: usize,
    pub attack_runs: usize,
    /// Trace-level AUC of the maximum window score (normal vs attack processes).
    pub auc: f64,
    pub levels: Vec<LevelReport>,
    /// Normal processes (index within the half) that reached limit or above.
    pub normal_false_limits: Vec<usize>,
}

/// Mann-Whitney AUC: probability that a random attack trace scores above a random
/// normal one (ties count half).
fn auc(normal: &[f32], attack: &[f32]) -> f64 {
    let mut all: Vec<(f32, bool)> =
        normal.iter().map(|&s| (s, false)).chain(attack.iter().map(|&s| (s, true))).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rank_sum = 0.0;
    let mut i = 0;
    while i < all.len() {
        let mut j = i;
        while j < all.len() && all[j].0 == all[i].0 {
            j += 1;
        }
        let avg_rank = (i + j + 1) as f64 / 2.0;
        rank_sum += avg_rank * all[i..j].iter().filter(|x| x.1).count() as f64;
        i = j;
    }
    let (n, a) = (normal.len() as f64, attack.len() as f64);
    (rank_sum - a * (a + 1.0) / 2.0) / (n * a)
}

/// Where the thresholds come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Calibrate {
    /// Original protocol: 5-fold cross-validation on the 833 training traces.
    TrainingCv,
    /// Amendment 1 (docs/fase1.md): the dev half of the normal validation traces,
    /// set aside and never learned.
    DevNormals,
    /// The dataset's own calibration set (PLAID's validation list), never learned.
    Separate,
}

/// Learns self from the training traces only and calibrates the thresholds.
pub fn train(data: &Dataset, settings: &Settings, calibrate: Calibrate) -> Engine {
    let traces: Vec<(&str, &[u16])> = data.training.iter().map(|t| (PROGRAM, t.as_slice())).collect();
    let (profile, cv) = train_and_calibrate(data.abi, settings, &traces, &[]);
    let thresholds = match calibrate {
        Calibrate::TrainingCv => cv.thresholds,
        Calibrate::DevNormals => {
            let dev: Vec<(&str, &[u16])> =
                data.validation.iter().filter(|(h, _)| *h == Half::Dev).map(|(_, t)| (PROGRAM, t.as_slice())).collect();
            calibrate_held_out(&profile, settings, &dev).thresholds
        }
        Calibrate::Separate => {
            let set: Vec<(&str, &[u16])> = data.calibration.iter().map(|t| (PROGRAM, t.as_slice())).collect();
            calibrate_held_out(&profile, settings, &set).thresholds
        }
    };
    Engine::new(profile, thresholds, Memory::default(), settings.window)
}

/// Evaluates one half with an already trained engine.
pub fn evaluate(data: &Dataset, engine: &Engine, settings: &Settings, calibration: Calibrate, half: Half) -> Report {
    let normals: Vec<&[u16]> = data.validation.iter().filter(|(h, _)| *h == half).map(|(_, t)| t.as_slice()).collect();
    let runs: Vec<_> = data.attacks.iter().filter(|a| a.half == half).collect();
    let attack_traces: Vec<&[u16]> = runs.iter().flat_map(|r| r.traces.iter().map(Vec::as_slice)).collect();

    let normal_out = run_traces(engine, &normals);
    let attack_out = run_traces(engine, &attack_traces);

    // Regroup attack outcomes by run.
    let mut by_run: Vec<(&str, &str, &[Outcome])> = Vec::new();
    let mut at = 0;
    for r in &runs {
        by_run.push((r.kind.as_str(), r.run.as_str(), &attack_out[at..at + r.traces.len()]));
        at += r.traces.len();
    }

    let levels = Level::ESCALATED
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let normal_hits = normal_out.iter().filter(|o| o.hit(i)).count();
            let attack_hits = attack_out.iter().filter(|o| o.hit(i)).count();
            let mut per_kind: BTreeMap<String, (usize, usize)> = BTreeMap::new();
            let mut latencies = Vec::new();
            let mut run_hits = 0;
            let mut missed_runs = Vec::new();
            for (kind, run, outs) in &by_run {
                let first = outs.iter().filter_map(|o| o.reached[i]).min();
                let e = per_kind.entry((*kind).to_string()).or_default();
                e.1 += 1;
                if let Some(lat) = first {
                    e.0 += 1;
                    run_hits += 1;
                    latencies.push(lat);
                } else {
                    missed_runs.push((*run).to_string());
                }
            }
            latencies.sort_unstable();
            LevelReport {
                level: l.name(),
                normal_rate: ratio(normal_hits, normal_out.len()),
                normal_hits,
                attack_trace_rate: ratio(attack_hits, attack_out.len()),
                run_rate: ratio(run_hits, by_run.len()),
                run_hits,
                per_kind,
                median_latency: latencies.get(latencies.len() / 2).copied(),
                missed_runs,
            }
        })
        .collect();

    let ns: Vec<f32> = normal_out.iter().map(|o| o.max_score).collect();
    let as_: Vec<f32> = attack_out.iter().map(|o| o.max_score).collect();
    Report {
        dataset: data.name,
        half: half.name(),
        calibration,
        order: settings.order,
        window: settings.window,
        evidence: settings.evidence,
        false_rate_target: settings.false_rate,
        thresholds: engine.thresholds().score,
        training_traces: data.training.len(),
        normal_traces: normals.len(),
        attack_traces: attack_traces.len(),
        attack_runs: by_run.len(),
        auc: auc(&ns, &as_),
        levels,
        normal_false_limits: normal_out.iter().enumerate().filter(|(_, o)| o.hit(2)).map(|(i, _)| i).collect(),
    }
}

fn ratio(a: usize, b: usize) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

/// One criterion of gate 1a.
pub struct Criterion {
    pub what: &'static str,
    pub value: f64,
    pub limit: f64,
    pub at_most: bool,
}

impl Criterion {
    pub fn passed(&self) -> bool {
        if self.at_most { self.value <= self.limit } else { self.value >= self.limit }
    }
}

/// The criteria fixed in docs/fase1.md (gate 1a).
pub fn gate_1a(r: &Report) -> Vec<Criterion> {
    let at = |name: &str| r.levels.iter().find(|l| l.level == name).expect("level present");
    vec![
        Criterion {
            what: "normal processes reaching limit+",
            value: at("limit").normal_rate,
            limit: 0.01,
            at_most: true,
        },
        Criterion {
            what: "normal processes reaching isolate",
            value: at("isolate").normal_rate,
            limit: 0.0025,
            at_most: true,
        },
        Criterion { what: "attack runs reaching limit+", value: at("limit").run_rate, limit: 0.90, at_most: false },
    ]
}

/// Markdown summary of a report.
pub fn markdown(r: &Report) -> String {
    let mut s = String::new();
    s += &format!(
        "**{} · half `{}`** · calibration {:?} · order {} · window {} · evidence {:?} · thresholds {:?} bits/syscall\n\n",
        r.dataset,
        r.half,
        r.calibration,
        r.order,
        r.window,
        r.evidence,
        r.thresholds.map(|t| (t * 100.0).round() / 100.0)
    );
    s += &format!(
        "{} normal processes · {} attack processes in {} runs · trace AUC {:.3}\n\n",
        r.normal_traces, r.attack_traces, r.attack_runs, r.auc
    );
    s += "| Level | Normal processes | Attack processes | Attack runs | Median latency (syscalls) |\n";
    s += "|---|---|---|---|---|\n";
    for l in &r.levels {
        s += &format!(
            "| {} | {:.2} % ({}) | {:.1} % | {:.0} % ({}/{}) | {} |\n",
            l.level,
            l.normal_rate * 100.0,
            l.normal_hits,
            l.attack_trace_rate * 100.0,
            l.run_rate * 100.0,
            l.run_hits,
            r.attack_runs,
            l.median_latency.map_or("-".into(), |x| x.to_string())
        );
    }
    let limit = r.levels.iter().find(|l| l.level == "limit").expect("level present");
    s += "\nAttack runs reaching limit+, per kind: ";
    let kinds: Vec<String> = limit.per_kind.iter().map(|(k, (d, t))| format!("{k} {d}/{t}")).collect();
    s += &kinds.join(" · ");
    s += "\n";
    s
}

/// Dev-half exploration: how well do different per-trace statistics separate
/// attack processes from normal ones? Prints AUC and the attack-run detection rate
/// when the threshold lets through 1 % of normal processes.
pub fn explore(data: &Dataset, order: usize) -> String {
    use helix_immune::profile::History;

    let settings = Settings { order, ..Settings::default() };
    let engine = train(data, &settings, Calibrate::TrainingCv);
    let (model, _) = engine.profile().model_for(PROGRAM);

    // Per trace: whole-trace mean surprise, and online statistics that could
    // approximate it while the process runs.
    const N: usize = 10;
    let stats = |t: &[u16]| -> [f32; N] {
        let mut h = History::new(order);
        let mut s = Vec::with_capacity(t.len());
        for &nr in t {
            s.push(model.surprise(h.context(), nr) as f32);
            h.push(nr);
        }
        let n = t.len().max(1) as f32;
        let win = |w: usize| -> f32 {
            let (mut best, mut sum) = (0f32, 0f32);
            for i in 0..s.len() {
                sum += s[i];
                if i >= w {
                    sum -= s[i - w];
                }
                best = best.max(sum / w as f32);
            }
            best
        };
        // Mean of the last `w` syscalls, shrunk towards 0 by `m` phantom ones:
        // sum(last w) / (min(t, w) + m). w = infinity is a shrunk running mean.
        let hybrid = |w: usize, m: f32| -> f32 {
            let (mut best, mut sum) = (0f32, 0f32);
            for i in 0..s.len() {
                sum += s[i];
                if i >= w {
                    sum -= s[i - w];
                }
                best = best.max(sum / ((i + 1).min(w) as f32 + m));
            }
            best
        };
        [
            s.iter().sum::<f32>() / n,
            win(20),
            win(200),
            hybrid(usize::MAX, 50.0),
            hybrid(200, 25.0),
            hybrid(200, 50.0),
            hybrid(500, 50.0),
            hybrid(1000, 50.0),
            hybrid(500, 100.0),
            hybrid(1000, 100.0),
        ]
    };
    let names = [
        "mean surprise (offline)",
        "max window 20",
        "max window 200",
        "running mean m=50",
        "hybrid w=200 m=25",
        "hybrid w=200 m=50",
        "hybrid w=500 m=50",
        "hybrid w=1000 m=50",
        "hybrid w=500 m=100",
        "hybrid w=1000 m=100",
    ];

    let normal: Vec<[f32; N]> =
        data.validation.iter().filter(|(h, _)| *h == Half::Dev).map(|(_, t)| stats(t)).collect();
    let runs: Vec<Vec<[f32; N]>> = data
        .attacks
        .iter()
        .filter(|a| a.half == Half::Dev)
        .map(|a| a.traces.iter().map(|t| stats(t)).collect())
        .collect();

    let mut out = format!(
        "order {order}\n| statistic | trace AUC | attack procs @1% | runs @1% | attack procs @0.25% | runs @0.25% | caught procs per caught run @0.25% |\n|---|---|---|---|---|---|---|\n"
    );
    for (k, name) in names.iter().enumerate() {
        let ns: Vec<f32> = normal.iter().map(|s| s[k]).collect();
        let at: Vec<f32> = runs.iter().flatten().map(|s| s[k]).collect();
        let threshold = |rate: f64| {
            let mut sorted = ns.clone();
            sorted.sort_by(|a, b| b.total_cmp(a));
            sorted[(rate * sorted.len() as f64) as usize]
        };
        let procs = |t: f32| at.iter().filter(|&&x| x > t).count() as f64 / at.len() as f64 * 100.0;
        let per_run = |t: f32| -> Vec<usize> { runs.iter().map(|r| r.iter().filter(|s| s[k] > t).count()).collect() };
        let (t1, t2) = (threshold(0.01), threshold(0.0025));
        let (r1, r2) = (per_run(t1), per_run(t2));
        let mut hits: Vec<usize> = r2.iter().copied().filter(|&n| n > 0).collect();
        hits.sort_unstable();
        out += &format!(
            "| {name} | {:.3} | {:.1} % | {}/{} | {:.1} % | {}/{} | median {} |\n",
            auc(&ns, &at),
            procs(t1),
            r1.iter().filter(|&&n| n > 0).count(),
            runs.len(),
            procs(t2),
            hits.len(),
            runs.len(),
            hits.get(hits.len() / 2).copied().unwrap_or(0)
        );
    }
    out
}

/// The configurations tried on the dev half when choosing hyperparameters.
pub fn sweep_settings() -> Vec<Settings> {
    let mut out = Vec::new();
    for order in [4, 5, 6] {
        for window in [100, 200, 300] {
            for evidence in [[1, 1, 1, 1], Thresholds::EVIDENCE, [1, 1, 25, 75]] {
                out.push(Settings { order, window, evidence, ..Settings::default() });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auc_of_perfect_random_and_inverted_scores() {
        assert_eq!(auc(&[1.0, 2.0], &[3.0, 4.0]), 1.0);
        assert_eq!(auc(&[3.0, 4.0], &[1.0, 2.0]), 0.0);
        assert_eq!(auc(&[1.0, 1.0], &[1.0, 1.0]), 0.5);
    }
}
