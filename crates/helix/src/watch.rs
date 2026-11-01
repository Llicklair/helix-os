//! `helix watch`: the immune system running. Observe (sensor), compare and grade
//! (engine), enforce the law (policy), act (actuators), explain and record (audit),
//! and listen to people (control).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use helix_immune::explain::explain;
use helix_immune::{Engine, Escalation, Level};
use helix_policy::Policy;
use serde::Serialize;

use crate::actuator::Actuator;
use crate::auditlog::{AuditLog, now_ms};
use crate::control::{self, Action};
use crate::enforcer::Enforcer;
use crate::sensor::{self, Msg, Sensor, Stream, Tracker};
use crate::state::State;

pub enum Source {
    /// Live: this sensor on the cgroups under this root.
    Live { cgroups: PathBuf, sensor: Sensor },
    /// Replay of a capture file.
    File(PathBuf),
}

pub struct Options {
    pub state: PathBuf,
    pub policy: Policy,
    pub audit: PathBuf,
    pub control: Option<PathBuf>,
    pub source: Source,
    pub actuator: Box<dyn Actuator>,
    /// Stop after this long (live runs in scripts).
    pub duration: Option<Duration>,
    /// helix-enforcer, to block kernel-expressible rules before the call (live only).
    pub enforcer: Option<PathBuf>,
}

#[derive(Default, Serialize)]
struct Counters {
    lines: u64,
    syscalls: u64,
    escalations: BTreeMap<&'static str, u64>,
    policy_breaks: u64,
    policy_blocks: u64,
    sensor_warnings: u64,
}

#[derive(Serialize)]
struct Status<'a> {
    time_ms: u64,
    counters: &'a Counters,
    escalated: Vec<(u32, String, &'static str)>,
    audit_head: &'a str,
}

struct Daemon {
    engine: Engine,
    state: State,
    state_path: PathBuf,
    policy: Policy,
    tracker: Tracker,
    audit: AuditLog,
    actuator: Box<dyn Actuator>,
    counters: Counters,
    /// Policy lines the kernel enforces (the reactive layer leaves them alone).
    kernel_lines: Vec<usize>,
    /// Buffers for each line's events and facts, reused so a syscall allocates nothing.
    events: Vec<sensor::Ev>,
    facts: Vec<sensor::FactOwned>,
}

impl Daemon {
    fn record(&mut self, kind: &str, detail: &str) {
        if let Err(e) = self.audit.write(kind, detail) {
            // The audit log is part of the law: failing to write it is loud.
            eprintln!("helix: AUDIT WRITE FAILED: {e}");
        }
    }

    fn act(&mut self, e: &Escalation) {
        *self.counters.escalations.entry(e.to.name()).or_default() += 1;
        let text = explain(e, self.state.profile.abi);
        println!("{} {:>7} {text}", now_ms(), e.to.name().to_uppercase());
        let detail = serde_json::json!({
            "pid": e.pid, "program": e.program, "from": e.from.name(), "to": e.to.name(),
            "syscalls": e.syscalls, "explanation": text,
        });
        self.record("escalation", &detail.to_string());
        if e.to >= Level::Limit {
            let mut targets = vec![e.pid];
            targets.extend(self.engine.descendants(e.pid));
            for tid in targets {
                let outcome = self.actuator.apply(tid, self.tracker.tgid(tid), e.to);
                let line = match &outcome {
                    Ok(done) => format!("task {tid}: {done}"),
                    Err(err) => format!("task {tid}: MEASURE FAILED: {err}"),
                };
                println!("{} {:>7} {line}", now_ms(), "measure");
                self.record("measure", &line);
            }
        }
    }

    fn handle(&mut self, line: &sensor::Line) {
        self.counters.lines += 1;
        let (mut events, mut facts) = (std::mem::take(&mut self.events), std::mem::take(&mut self.facts));
        self.tracker.translate_into(line, &mut events, &mut facts);
        for ev in &events {
            if matches!(ev, sensor::Ev::Syscall(..)) {
                self.counters.syscalls += 1;
            }
            if let Some(e) = self.engine.observe(ev.as_event()) {
                self.act(&e);
            }
        }
        if let sensor::Line::Denied { tid, line, kind, comm, what, .. } = line {
            self.counters.policy_blocks += 1;
            let rule = self.policy.rules().iter().find(|r| r.line == *line).map(|r| r.text.clone());
            let rule = rule.unwrap_or_else(|| format!("policy line {line}"));
            let detail = format!("`{comm}` tried to {kind} {what} — BLOCKED in the kernel by \"{rule}\"");
            println!("{} {:>7} {detail}", now_ms(), "blocked");
            self.record("policy", &detail);
            if let Some(e) = self.engine.impose_policy(*tid, &rule, true) {
                self.act(&e);
            }
        }
        for fact in &facts {
            // Rules the kernel enforces are reported by the enforcer, blocked; the
            // reactive layer takes the rest.
            let kernel = &self.kernel_lines;
            let Some(rule) =
                self.policy.rules().iter().find(|r| !kernel.contains(&r.line) && r.breaks(&fact.as_fact()))
            else {
                continue;
            };
            let rule = rule.text.clone();
            self.counters.policy_breaks += 1;
            let detail = format!("{} — breaks \"{rule}\"", fact.describe());
            self.record("policy", &detail);
            if let Some(e) = self.engine.impose_policy(fact.tid(), &rule, false) {
                self.act(&e);
            }
        }
        events.clear();
        facts.clear();
        (self.events, self.facts) = (events, facts);
    }

    fn command(&mut self, cmd: &control::Command) -> String {
        let auth = cmd.authorization();
        let (kind, text) = match cmd.action {
            Action::Revert => {
                let before = self.engine.revert(cmd.pid, &auth);
                let undone = self.actuator.undo(cmd.pid);
                let level = before.map_or("gone", Level::name);
                let rest = if before.is_some() {
                    format!("; convalescence for its next {} syscalls", helix_immune::engine::CONVALESCENCE)
                } else {
                    String::new()
                };
                ("revert", format!("{}; engine level before: {level}{rest}", fmt(undone)))
            }
            Action::Tolerate => match self.engine.tolerate(cmd.pid, &auth) {
                Some(n) => {
                    let undone = self.actuator.undo(cmd.pid);
                    self.persist();
                    ("tolerate", format!("{n} syscalls of {} learned as self; {}", cmd.pid, fmt(undone)))
                }
                None => ("tolerate", format!("task {} is gone: nothing to learn", cmd.pid)),
            },
            Action::Confirm => {
                let name = cmd.name.clone().unwrap_or_else(|| format!("threat seen in {}", cmd.pid));
                match self.engine.confirm_threat(cmd.pid, &name, &auth).map(|s| s.grams.len()) {
                    Some(n) => {
                        self.persist();
                        ("memory", format!("\"{name}\" remembered: {n} novel sequences of task {}", cmd.pid))
                    }
                    None => ("memory", format!("task {} is gone or did nothing novel", cmd.pid)),
                }
            }
            Action::Stop => ("stop", "stopping on request".to_string()),
        };
        let detail = format!("{text} — by {} because \"{}\"", auth.who(), auth.why());
        println!("{} {:>7} {detail}", now_ms(), kind);
        self.record(kind, &detail);
        detail
    }

    /// Saves what people taught the engine (tolerance, memory) back to the state file.
    fn persist(&mut self) {
        self.state.profile = self.engine.profile().clone();
        self.state.memory = self.engine.memory().clone();
        if let Err(e) = self.state.save(&self.state_path) {
            eprintln!("helix: cannot save state: {e}");
        }
    }

    fn write_status(&self, dir: &std::path::Path) {
        let escalated = self.engine.escalated().map(|(p, prog, l)| (p, prog.to_string(), l.name())).collect();
        let s = Status { time_ms: now_ms(), counters: &self.counters, escalated, audit_head: self.audit.head() };
        if let Ok(text) = serde_json::to_string_pretty(&s) {
            let tmp = dir.join("status.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(tmp, dir.join("status.json"));
            }
        }
    }
}

fn fmt(r: Result<String, String>) -> String {
    r.unwrap_or_else(|e| format!("not undone: {e}"))
}

pub fn run(opts: Options) -> Result<(), String> {
    let state = State::load(&opts.state)?;
    let engine = Engine::new(state.profile.clone(), state.thresholds, state.memory.clone(), state.settings.window);
    let audit = AuditLog::open(&opts.audit)?;
    let live = matches!(opts.source, Source::Live { .. });
    let mut d = Daemon {
        engine,
        state,
        state_path: opts.state.clone(),
        policy: opts.policy,
        tracker: Tracker::new(live),
        audit,
        actuator: opts.actuator,
        counters: Counters::default(),
        kernel_lines: Vec::new(),
        events: Vec::new(),
        facts: Vec::new(),
    };

    let (tx, rx) = mpsc::channel();
    let enforcer = match (&opts.enforcer, &opts.source) {
        (Some(exe), Source::Live { cgroups, .. }) => Some(Enforcer::start(exe, &d.policy, cgroups, tx.clone())?),
        (Some(_), Source::File(_)) => return Err("--enforce needs the live sensor, not a replay".into()),
        (None, _) => None,
    };
    d.kernel_lines = enforcer.as_ref().map(|e| e.kernel_lines.clone()).unwrap_or_default();
    let th = d.state.thresholds;
    let rules = format!(
        "{} policy rules ({} blocked in the kernel, the rest reactive)",
        d.policy.rules().len(),
        d.kernel_lines.len()
    );
    let engine = format!(
        "thresholds {:?} bits/syscall with evidence {:?}; {} remembered threats",
        th.score,
        th.evidence,
        d.engine.memory().signatures().len()
    );
    let source = match &opts.source {
        Source::Live { sensor, .. } => format!("sensor {}", sensor.name()),
        Source::File(path) => format!("replay of {}", path.display()),
    };
    d.record("start", &format!("watching ({source}); {rules}; {engine}"));

    let mut child: Option<Child> = None;
    match &opts.source {
        Source::Live { cgroups, sensor } => child = Some(sensor::spawn(sensor, cgroups, tx)?),
        Source::File(path) => {
            let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            thread::spawn(move || sensor::forward(f, Stream::Replay, &tx));
        }
    }

    let start = Instant::now();
    let mut last_tick = Instant::now();
    let mut stop = false;
    while !stop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Msg::Lines(lines)) => lines.iter().for_each(|l| d.handle(l)),
            Ok(Msg::Warning(w)) => {
                if !w.contains("deprecated") {
                    d.counters.sensor_warnings += 1;
                    eprintln!("helix: sensor: {w}");
                    // A blind sensor is a security event, not a log line.
                    d.record("sensor", &w);
                }
            }
            Ok(Msg::End) | Err(RecvTimeoutError::Disconnected) => stop = true,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if last_tick.elapsed() >= Duration::from_millis(250) {
            last_tick = Instant::now();
            if let Some(dir) = &opts.control {
                for (file, cmd) in control::pending(dir) {
                    match cmd {
                        Ok(cmd) => {
                            let text = d.command(&cmd);
                            control::answer(&file, &text);
                            stop |= cmd.action == Action::Stop;
                        }
                        Err(e) => control::answer(&file, &format!("bad command: {e}")),
                    }
                }
                d.write_status(dir);
            }
            if opts.duration.is_some_and(|max| start.elapsed() >= max) {
                stop = true;
            }
        }
    }
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
    if let Some(e) = enforcer {
        e.stop();
    }
    let summary = serde_json::to_string(&d.counters).unwrap_or_default();
    d.record("stop", &summary);
    if let Some(dir) = &opts.control {
        d.write_status(dir);
    }
    eprintln!("helix: {summary}");
    std::io::stdout().flush().ok();
    Ok(())
}
