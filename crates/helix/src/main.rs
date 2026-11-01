//! `helix`: the phase 1 immune system as a command-line tool.

mod actuator;
mod args;
mod auditlog;
mod control;
mod datasets;
mod enforcer;
mod eval;
mod learn;
mod lidds;
mod sensor;
mod state;
mod top;
mod watch;

use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use helix_immune::Settings;
use helix_policy::Policy;

use crate::args::Args;
use crate::control::{Action, Command};
use crate::datasets::Half;

const USAGE: &str = "\
helix — Hélix OS phase 1: the immune system on Linux

LIVE (Linux, root, cgroup v2, eBPF):
  helix capture --out FILE [--seconds N] [--cgroups DIR] [--sensor PATH|bpftrace]
                [--policy FILE --enforce PATH-TO-helix-enforcer] [--ready FILE]
      Records the sensor's events (normal activity) for `learn`. --sensor picks
      helix-sensor (PATH, default: looked up in PATH) or the bpftrace script.
      --enforce keeps the law blocking in the kernel while learning. --ready
      creates FILE once helix-sensor is attached (bpftrace does not say when):
      start what has to be learned from its beginning (a service's start-up)
      only after that.
  helix learn --events FILE --out STATE [--calibration-share F] [--order N]
              [--window N] [--evidence a,b,c,d] [--false-rate a,b,c,d]
      Learns self from a capture and calibrates on set-aside traces.
  helix watch --state STATE [--policy FILE] [--audit FILE] [--control DIR]
              [--cgroups DIR] [--events FILE] [--dry-run] [--seconds N]
              [--enforce PATH-TO-helix-enforcer] [--sensor PATH|bpftrace]
      Runs the immune system. --events replays a capture instead of the live
      sensor (and implies --dry-run). --enforce blocks the policy rules the kernel
      can express before the call takes effect (BPF LSM, watched cgroups only).

PEOPLE (talk to a running watch through its --control DIR):
  helix revert <pid> --why TEXT [--who NAME] [--control DIR]
  helix tolerate <pid> --why TEXT [--who NAME] [--control DIR]
  helix confirm <pid> <name> --why TEXT [--who NAME] [--control DIR]
  helix stop [--control DIR]
  helix status [--control DIR]
  helix top [--control DIR] [--audit FILE] [--once] [--no-color] [--width N]
      A live view of a running watch, from its status and audit log (read-only).

CHECKS:
  helix audit verify <file> [--anchor HASH]
  helix policy check <file>

EVALUATION (gate 1a, docs/fase1.md):
  helix eval adfa <dir> [--half dev|test] [--calibrate dev|cv] [--order N]
                        [--window N] [--evidence a,b,c,d] [--json FILE]
  helix eval adfa-sweep <dir>
  helix eval adfa-explore <dir>

EVALUATION (gate 1a', PLAID; export it first with lab/plaid.sh):
  helix eval plaid-select <dir>            picks the window on the dev half (fixed rule)
  helix eval plaid <dir> [--half dev|test] [--window N] [--json FILE]

EVALUATION (gate 1a'', LID-DS 2021; export it first with lab/lidds_export.py):
  helix eval lidds-select <dir>            picks the window on the dev halves (fixed rule)
  helix eval lidds <dir> [--half dev|test] [--window N] [--json FILE]
";

const CGROUPS: &str = "/sys/fs/cgroup/helix";
const CONTROL: &str = "/run/helix";

fn main() -> ExitCode {
    let mut args = Args::from_env();
    let first = args.next();
    let result = match first.as_deref() {
        Some("eval") => match args.next().as_deref() {
            Some("adfa") => cmd_eval(args, Corpus::Adfa),
            Some("plaid") => cmd_eval(args, Corpus::Plaid),
            Some("plaid-select") => cmd_plaid_select(args),
            Some("lidds") => cmd_lidds(args),
            Some("lidds-select") => cmd_lidds_select(args),
            Some("adfa-sweep") => cmd_eval_sweep(args),
            Some("adfa-explore") => cmd_eval_explore(args),
            _ => Err(format!("unknown eval\n\n{USAGE}")),
        },
        Some("capture") => cmd_capture(args),
        Some("learn") => cmd_learn(args),
        Some("watch") => cmd_watch(args),
        Some("revert") => cmd_person(args, Action::Revert),
        Some("tolerate") => cmd_person(args, Action::Tolerate),
        Some("confirm") => cmd_person(args, Action::Confirm),
        Some("stop") => cmd_person(args, Action::Stop),
        Some("status") => cmd_status(args),
        Some("top") => cmd_top(args),
        Some("audit") => cmd_audit(args),
        Some("policy") => cmd_policy(args),
        Some("help" | "--help" | "-h") | None => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };
    result.unwrap_or_else(|e| {
        eprintln!("helix: {e}");
        ExitCode::from(2)
    })
}

fn numbers<T: std::str::FromStr>(v: &str, flag: &str) -> Result<[T; 4], String> {
    let parts: Vec<T> =
        v.split(',').map(str::parse).collect::<Result<_, _>>().map_err(|_| format!("{flag} takes a,b,c,d"))?;
    parts.try_into().map_err(|_| format!("{flag} takes four numbers"))
}

fn load_policy(path: Option<String>) -> Result<Policy, String> {
    let Some(path) = path else { return Ok(Policy::default()) };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    // Fail closed: a policy that does not parse stops helix from starting.
    Policy::parse(&text, &home).map_err(|e| format!("{path}: {e}"))
}

fn cmd_capture(mut args: Args) -> Result<ExitCode, String> {
    let out = PathBuf::from(args.flag("--out").ok_or("--out FILE is required")?);
    let seconds: u64 = args.flag("--seconds").map_or(Ok(300), |v| v.parse().map_err(|_| "--seconds takes a number"))?;
    let cgroups = PathBuf::from(args.flag("--cgroups").unwrap_or_else(|| CGROUPS.into()));
    let sensor = sensor::Sensor::from_flag(args.flag("--sensor"));
    // The law needs no learning: with --enforce it blocks in the kernel while self is
    // being learned (first boot, docs/sistema.md, hito C).
    let policy = load_policy(args.flag("--policy"))?;
    let enforce = args.flag("--enforce").map(PathBuf::from);
    let ready = args.flag("--ready").map(PathBuf::from);
    args.finish()?;
    let (tx, rx) = mpsc::channel();
    let enforcer = match &enforce {
        Some(exe) => Some(enforcer::Enforcer::start(exe, &policy, &cgroups, tx.clone())?),
        None => None,
    };
    let mut child = sensor::spawn(&sensor, &cgroups, tx)?;
    let mut w = BufWriter::new(File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?);
    // Loading BPF programs can take seconds (many more on an emulated machine): whatever
    // starts before this is already running when the capture begins, and its start-up
    // never becomes part of self (docs/sistema.md, hito C).
    if let Some(path) = &ready {
        File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let mut blocked = 0u64;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut lines = 0u64;
    // Name tasks that were already running (from /proc) the first time they show up,
    // so `learn` sees them exactly as the live watcher will.
    let mut tracker = sensor::Tracker::new(true);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(sensor::Msg::Lines(batch)) => {
                for l in batch {
                    // A blocked call is the law at work, not part of self: told, not learned.
                    if let sensor::Line::Denied { kind, comm, what, .. } = &l {
                        blocked += 1;
                        eprintln!("helix: blocked in the kernel while learning: `{comm}` tried to {kind} {what}");
                        continue;
                    }
                    lines += 1;
                    for ev in tracker.translate(&l).0 {
                        if let sensor::Ev::Appears(tid, comm) = ev {
                            writeln!(w, "{}", sensor::format(&sensor::Line::Appears { tid, comm }))
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    writeln!(w, "{}", sensor::format(&l)).map_err(|e| e.to_string())?;
                }
            }
            Ok(sensor::Msg::Warning(m)) if !m.contains("deprecated") => eprintln!("helix: sensor: {m}"),
            Ok(sensor::Msg::End) => break,
            _ => {}
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if let Some(e) = enforcer {
        e.stop();
    }
    w.flush().map_err(|e| e.to_string())?;
    eprintln!(
        "helix: captured {lines} events from {} in {} ({blocked} calls blocked in the kernel)",
        sensor.name(),
        out.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn cmd_learn(mut args: Args) -> Result<ExitCode, String> {
    let mut settings = settings_from(&mut args)?;
    if let Some(v) = args.flag("--false-rate") {
        settings.false_rate = numbers(&v, "--false-rate")?;
    }
    // The last third of the capture (in time) calibrates; the rest is learned.
    let share: f64 = args
        .flag("--calibration-share")
        .map_or(Ok(1.0 / 3.0), |v| v.parse().map_err(|_| "--calibration-share takes a fraction"))?;
    let events = PathBuf::from(args.flag("--events").ok_or("--events FILE is required")?);
    let out = PathBuf::from(args.flag("--out").ok_or("--out STATE is required")?);
    args.finish()?;
    let f = File::open(&events).map_err(|e| format!("{}: {e}", events.display()))?;
    let (learned, calibration) = learn::record(BufReader::new(f), share);
    let state = learn::learn(&learned, &calibration, &settings)?;
    state.save(&out)?;
    println!(
        "learned {} traces ({} set aside for calibration), {} lineages, {} programs with their own model",
        state.learned.train_traces,
        state.learned.held_out_traces,
        state.learned.lineages.len(),
        state.profile.programs().filter(|(p, _)| state.profile.knows_program(p)).count()
    );
    for (p, (traces, calls)) in &state.learned.programs {
        println!("  {p:<16} {traces:>6} traces {calls:>9} syscalls");
    }
    println!("thresholds {:?} bits/syscall, evidence {:?}", state.thresholds.score, state.thresholds.evidence);
    Ok(ExitCode::SUCCESS)
}

fn cmd_watch(mut args: Args) -> Result<ExitCode, String> {
    let state = PathBuf::from(args.flag("--state").ok_or("--state STATE is required")?);
    let policy = load_policy(args.flag("--policy"))?;
    let audit = PathBuf::from(args.flag("--audit").unwrap_or_else(|| "helix-audit.jsonl".into()));
    let control = args.flag("--control").map(PathBuf::from);
    let cgroups = PathBuf::from(args.flag("--cgroups").unwrap_or_else(|| CGROUPS.into()));
    let events = args.flag("--events").map(PathBuf::from);
    let evidence = PathBuf::from(args.flag("--evidence").unwrap_or_else(|| "helix-evidence".into()));
    let dry = args.switch("--dry-run") || events.is_some();
    let enforcer = args.flag("--enforce").map(PathBuf::from);
    let sensor = sensor::Sensor::from_flag(args.flag("--sensor"));
    let duration = args
        .flag("--seconds")
        .map(|v| v.parse().map(Duration::from_secs))
        .transpose()
        .map_err(|_| "--seconds takes a number")?;
    args.finish()?;
    let actuator: Box<dyn actuator::Actuator> =
        if dry { Box::new(actuator::DryRun) } else { Box::new(actuator::Cgroups::new(cgroups.clone(), evidence)?) };
    let source = match events {
        Some(f) => watch::Source::File(f),
        None => watch::Source::Live { cgroups, sensor },
    };
    if let Some(dir) = &control {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    watch::run(watch::Options { state, policy, audit, control, source, actuator, duration, enforcer })?;
    Ok(ExitCode::SUCCESS)
}

fn cmd_person(mut args: Args, action: Action) -> Result<ExitCode, String> {
    let dir = PathBuf::from(args.flag("--control").unwrap_or_else(|| CONTROL.into()));
    let who = args.flag("--who").or_else(|| std::env::var("USER").ok()).unwrap_or_else(|| "unknown".into());
    let why = args.flag("--why");
    let (pid, name) = if action == Action::Stop {
        (0, None)
    } else {
        let pid = args.next().ok_or("missing <pid>")?.parse().map_err(|_| "<pid> must be a number")?;
        let name = if action == Action::Confirm { Some(args.next().ok_or("missing <name>")?) } else { None };
        (pid, name)
    };
    // Relaxing a measure needs a reason on the record.
    let why = match (action, why) {
        (_, Some(w)) => w,
        (Action::Stop, None) => "stop requested".into(),
        (_, None) => return Err("--why TEXT is required: it goes to the audit log".into()),
    };
    args.finish()?;
    let cmd = Command { id: String::new(), action, pid, name, who, why };
    println!("{}", control::send(&dir, cmd, Duration::from_secs(10))?);
    Ok(ExitCode::SUCCESS)
}

fn cmd_status(mut args: Args) -> Result<ExitCode, String> {
    let dir = PathBuf::from(args.flag("--control").unwrap_or_else(|| CONTROL.into()));
    args.finish()?;
    let path = dir.join("status.json");
    print!("{}", std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    Ok(ExitCode::SUCCESS)
}

fn cmd_top(mut args: Args) -> Result<ExitCode, String> {
    let control = PathBuf::from(args.flag("--control").unwrap_or_else(|| CONTROL.into()));
    let audit = PathBuf::from(args.flag("--audit").unwrap_or_else(|| "helix-audit.jsonl".into()));
    let once = args.switch("--once");
    let color = !args.switch("--no-color");
    let width = args.flag("--width").map_or(Ok(150), |v| v.parse().map_err(|_| "--width takes a number"))?;
    args.finish()?;
    top::run(&control, &audit, once, color, width, Duration::from_secs(1));
    Ok(ExitCode::SUCCESS)
}

fn cmd_audit(mut args: Args) -> Result<ExitCode, String> {
    if args.next().as_deref() != Some("verify") {
        return Err("usage: helix audit verify <file> [--anchor HASH]".into());
    }
    let anchor = args.flag("--anchor");
    let file = PathBuf::from(args.next().ok_or("missing <file>")?);
    args.finish()?;
    match auditlog::check(&file) {
        Ok(sound) => {
            println!("sound chain: {} entries, head {}", sound.entries, sound.head);
            if let Some(a) = anchor {
                if a != sound.head {
                    println!("BUT the head does not match the anchor {a}: entries were cut off the end");
                    return Ok(ExitCode::from(1));
                }
                println!("head matches the anchor");
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            println!("{e}");
            Ok(ExitCode::from(1))
        }
    }
}

fn cmd_policy(mut args: Args) -> Result<ExitCode, String> {
    if args.next().as_deref() != Some("check") {
        return Err("usage: helix policy check <file>".into());
    }
    let file = args.next().ok_or("missing <file>")?;
    args.finish()?;
    let p = load_policy(Some(file))?;
    let (_, kernel) = enforcer::rules_file(&p);
    for r in p.rules() {
        let how = if kernel.contains(&r.line) { "kernel  " } else { "reactive" };
        println!("line {:>3} [{how}] {}", r.line, r.text);
    }
    println!(
        "{} rules, all valid: {} blocked in the kernel with --enforce, {} reactive (detected after the call)",
        p.rules().len(),
        kernel.len(),
        p.rules().len() - kernel.len()
    );
    Ok(ExitCode::SUCCESS)
}

fn settings_from(args: &mut Args) -> Result<Settings, String> {
    let mut s = Settings::default();
    if let Some(v) = args.flag("--order") {
        s.order = v.parse().map_err(|_| "--order takes a number")?;
    }
    if let Some(v) = args.flag("--window") {
        s.window = v.parse().map_err(|_| "--window takes a number")?;
    }
    if let Some(v) = args.flag("--evidence") {
        let parts: Vec<u32> =
            v.split(',').map(str::parse).collect::<Result<_, _>>().map_err(|_| "--evidence takes a,b,c,d")?;
        s.evidence = parts.try_into().map_err(|_| "--evidence takes four numbers")?;
    }
    Ok(s)
}

#[derive(Clone, Copy)]
enum Corpus {
    Adfa,
    Plaid,
}

fn load_corpus(corpus: Corpus, dir: &std::path::Path) -> Result<datasets::Dataset, String> {
    match corpus {
        Corpus::Adfa => datasets::adfa(dir),
        Corpus::Plaid => datasets::plaid(dir),
    }
    .map_err(|e| e.to_string())
}

fn cmd_eval(mut args: Args, corpus: Corpus) -> Result<ExitCode, String> {
    let settings = settings_from(&mut args)?;
    let half = match args.flag("--half").as_deref() {
        None | Some("test") => Half::Test,
        Some("dev") => Half::Dev,
        Some(h) => return Err(format!("unknown half {h}")),
    };
    let calibrate = match (args.flag("--calibrate").as_deref(), corpus) {
        (None, Corpus::Plaid) | (Some("separate"), _) => eval::Calibrate::Separate,
        (None | Some("dev"), _) => eval::Calibrate::DevNormals,
        (Some("cv"), _) => eval::Calibrate::TrainingCv,
        (Some(c), _) => return Err(format!("unknown calibration {c}")),
    };
    let json = args.flag("--json").map(PathBuf::from);
    let dir = PathBuf::from(args.next().ok_or("missing dataset folder")?);
    args.finish()?;

    let data = load_corpus(corpus, &dir)?;
    let engine = eval::train(&data, &settings, calibrate);
    let report = eval::evaluate(&data, &engine, &settings, calibrate, half);
    print!("{}", eval::markdown(&report));
    println!();
    let mut all_pass = true;
    for c in eval::gate_1a(&report) {
        let sign = if c.at_most { "<=" } else { ">=" };
        let mark = if c.passed() { "PASS" } else { "FAIL" };
        println!("  [{mark}] {}: {:.2} % ({sign} {:.2} %)", c.what, c.value * 100.0, c.limit * 100.0);
        all_pass &= c.passed();
    }
    if let Some(path) = json {
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(if all_pass { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// Gate 1a' step 3 (docs/fase1.md): the window, among {50, 100, 200}, that detects the
/// most dev attacks at limit or above while leaving at most 1 % of dev normal traces
/// there; ties go to the larger window. Looks at the dev half only.
fn cmd_plaid_select(mut args: Args) -> Result<ExitCode, String> {
    let dir = PathBuf::from(args.next().ok_or("missing PLAID folder")?);
    args.finish()?;
    let data = datasets::plaid(&dir).map_err(|e| e.to_string())?;
    let cal = eval::Calibrate::Separate;
    let reports: Vec<eval::Report> = thread::scope(|s| {
        let hs: Vec<_> = [50usize, 100, 200]
            .iter()
            .map(|&window| {
                let data = &data;
                s.spawn(move || {
                    let cfg = Settings { window, ..Settings::default() };
                    eval::evaluate(data, &eval::train(data, &cfg, cal), &cfg, cal, Half::Dev)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("select worker panicked")).collect()
    });
    println!("| window | AUC | normal limit+ | normal isolate | attacks limit+ | eligible |");
    println!("|---|---|---|---|---|---|");
    let mut best: Option<(f64, usize)> = None;
    for r in &reports {
        let lv = |n: &str| r.levels.iter().find(|l| l.level == n).expect("level present");
        let eligible = lv("limit").normal_rate <= 0.01;
        println!(
            "| {} | {:.3} | {:.2} % | {:.2} % | {:.1} % | {} |",
            r.window,
            r.auc,
            lv("limit").normal_rate * 100.0,
            lv("isolate").normal_rate * 100.0,
            lv("limit").run_rate * 100.0,
            if eligible { "yes" } else { "no" }
        );
        let key = (lv("limit").run_rate, r.window);
        if eligible && best.is_none_or(|b| key >= b) {
            best = Some(key);
        }
    }
    match best {
        Some((_, w)) => println!(
            "
chosen window: {w}"
        ),
        None => println!(
            "
no window keeps dev normal limit+ at or under 1 %: chosen window: 200 (the default)"
        ),
    }
    Ok(ExitCode::SUCCESS)
}

/// Gate 1a'' (docs/fase1.md) on every exported LID-DS scenario under <dir>: the
/// criteria must hold in each one.
fn cmd_lidds(mut args: Args) -> Result<ExitCode, String> {
    let half = match args.flag("--half").as_deref() {
        None | Some("test") => Half::Test,
        Some("dev") => Half::Dev,
        Some(h) => return Err(format!("unknown half {h}")),
    };
    let window: usize = args
        .flag("--window")
        .map_or(Ok(Settings::default().window), |v| v.parse().map_err(|_| "--window takes a number"))?;
    let json = args.flag("--json").map(PathBuf::from);
    let dir = PathBuf::from(args.next().ok_or("missing folder of exported LID-DS scenarios")?);
    args.finish()?;
    let mut reports = Vec::new();
    let mut all_pass = true;
    for s in lidds::load(&dir)? {
        let r = lidds::evaluate(&s, half, window)?;
        println!("## {} · {} half · window {}", r.scenario, r.half, r.window);
        println!();
        println!(
            "Learned from {} recordings, calibrated on {} ({} attack recordings left out of both); judged {} recordings, {} of them attacks. Thresholds {:?} bits/syscall.",
            r.training, r.validation, r.left_out, r.recordings, r.attacks, r.thresholds
        );
        println!();
        println!("| level | false alarms | rate | attacks detected | rate |");
        println!("|---|---|---|---|---|");
        for l in &r.levels {
            println!(
                "| {} | {} | {:.2} % | {} | {:.1} % |",
                l.level,
                l.false_alarms,
                l.false_alarm_rate * 100.0,
                l.detected,
                l.detection_rate * 100.0
            );
        }
        println!();
        for (what, value, limit, met) in r.criteria() {
            let sign = if what.starts_with("attack") { ">=" } else { "<=" };
            println!(
                "  [{}] {what}: {:.2} % ({sign} {:.2} %)",
                if met { "PASS" } else { "FAIL" },
                value * 100.0,
                limit * 100.0
            );
            all_pass &= met;
        }
        println!();
        reports.push(r);
    }
    if let Some(path) = json {
        let text = serde_json::to_string_pretty(&reports).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    println!(
        "**Gate 1a'' ({} half): {}**",
        half.name(),
        if all_pass { "PASSED in every scenario" } else { "NOT PASSED" }
    );
    Ok(if all_pass { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// Gate 1a'' step 3 (docs/fase1.md): one window for every scenario, among {50, 100,
/// 200}, that detects the most dev attacks at limit or above (summed over the
/// scenarios) while keeping the summed dev false alarms at limit or above at 1 % at
/// most; ties go to the larger window. Looks at the dev halves only.
fn cmd_lidds_select(mut args: Args) -> Result<ExitCode, String> {
    let dir = PathBuf::from(args.next().ok_or("missing folder of exported LID-DS scenarios")?);
    args.finish()?;
    let scenarios = lidds::load(&dir)?;
    println!(
        "| window | dev recordings | false alarms limit+ | false alarms isolate | attacks detected limit+ | eligible |"
    );
    println!("|---|---|---|---|---|---|");
    let mut best: Option<(f64, usize)> = None;
    for window in [50usize, 100, 200] {
        let (mut n, mut attacks, mut fa, mut fa_iso, mut det) = (0, 0, 0, 0, 0);
        for s in &scenarios {
            let r = lidds::evaluate(s, Half::Dev, window)?;
            n += r.recordings;
            attacks += r.attacks;
            fa += r.level("limit").false_alarms;
            fa_iso += r.level("isolate").false_alarms;
            det += r.level("limit").detected;
        }
        let pct = |a: usize, b: usize| if b == 0 { 0.0 } else { a as f64 / b as f64 };
        let eligible = pct(fa, n) <= 0.01;
        println!(
            "| {window} | {n} | {fa} ({:.2} %) | {fa_iso} ({:.2} %) | {det}/{attacks} ({:.1} %) | {} |",
            pct(fa, n) * 100.0,
            pct(fa_iso, n) * 100.0,
            pct(det, attacks) * 100.0,
            if eligible { "yes" } else { "no" }
        );
        let key = (pct(det, attacks), window);
        if eligible && best.is_none_or(|b| key >= b) {
            best = Some(key);
        }
    }
    println!();
    match best {
        Some((_, w)) => println!("chosen window: {w}"),
        None => {
            println!("no window keeps the dev false alarms at limit+ at or under 1 %: chosen window: 200 (the default)")
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_eval_explore(mut args: Args) -> Result<ExitCode, String> {
    let dir = PathBuf::from(args.next().ok_or("missing ADFA-LD folder")?);
    args.finish()?;
    let data = datasets::adfa(&dir).map_err(|e| e.to_string())?;
    let tables: Vec<String> = thread::scope(|s| {
        let hs: Vec<_> = [3, 4, 5, 6]
            .iter()
            .map(|&o| {
                let d = &data;
                s.spawn(move || eval::explore(d, o))
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("explore worker panicked")).collect()
    });
    for t in tables {
        println!("{t}");
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_eval_sweep(mut args: Args) -> Result<ExitCode, String> {
    let dir = PathBuf::from(args.next().ok_or("missing ADFA-LD folder")?);
    args.finish()?;
    let data = datasets::adfa(&dir).map_err(|e| e.to_string())?;
    let configs = eval::sweep_settings();
    println!(
        "| order | window | evidence | AUC | normal limit+ | normal isolate | runs limit+ | runs isolate | gate |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    // A few configurations at a time: each one already uses every core to evaluate.
    for batch in configs.chunks(3) {
        let reports: Vec<_> = thread::scope(|s| {
            let hs: Vec<_> = batch
                .iter()
                .map(|cfg| {
                    let data = &data;
                    let cal = eval::Calibrate::DevNormals;
                    s.spawn(move || eval::evaluate(data, &eval::train(data, cfg, cal), cfg, cal, Half::Dev))
                })
                .collect();
            hs.into_iter().map(|h| h.join().expect("sweep worker panicked")).collect()
        });
        for r in reports {
            let lv = |n: &str| r.levels.iter().find(|l| l.level == n).expect("level present");
            let pass = eval::gate_1a(&r).iter().all(eval::Criterion::passed);
            println!(
                "| {} | {} | {:?} | {:.3} | {:.2} % | {:.2} % | {:.0} % | {:.0} % | {} |",
                r.order,
                r.window,
                r.evidence,
                r.auc,
                lv("limit").normal_rate * 100.0,
                lv("isolate").normal_rate * 100.0,
                lv("limit").run_rate * 100.0,
                lv("isolate").run_rate * 100.0,
                if pass { "pass" } else { "-" }
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}
