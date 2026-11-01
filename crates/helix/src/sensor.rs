//! The sensor: kernel events from eBPF as lines, and their translation into engine
//! events and policy facts. Learning and watching share this code, so a profile is
//! learned from exactly what the watcher will later see.
//!
//! Two sensors write the same lines: helix-sensor (sensor/, our own CO-RE programs
//! and loader) and the original bpftrace script, kept to compare against.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use helix_immune::Event;
use helix_policy::Fact;

/// The bpftrace program (see the comments in the file for the line format). It writes
/// paths and names as they are, so a file name with a newline in it can forge lines:
/// use it only to compare (docs/evidencia.md, improvement 2).
pub const SCRIPT: &str = include_str!("sensor.bt");

/// The sensor `capture` and `watch` use when `--sensor` is not given (looked up in PATH);
/// it became the default once it met improvement 2 (docs/fase1.md).
pub const DEFAULT_SENSOR: &str = "helix-sensor";

/// Which program observes the kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sensor {
    /// helix-sensor, at this path (or looked up in PATH).
    Core(PathBuf),
    Bpftrace,
}

impl Sensor {
    /// `--sensor bpftrace`, `--sensor PATH`, or the default.
    pub fn from_flag(flag: Option<String>) -> Self {
        match flag.as_deref().unwrap_or(DEFAULT_SENSOR) {
            "bpftrace" => Sensor::Bpftrace,
            path => Sensor::Core(PathBuf::from(path)),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Sensor::Core(path) => path.display().to_string(),
            Sensor::Bpftrace => "bpftrace".into(),
        }
    }
}

/// Where a line comes from. Each source may only say what it can know, so a forged
/// line cannot pass for another source's (a denial from the sensor, say).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    /// The kernel sensor: never `A` (helix names tasks itself) or `D` (the enforcer's).
    Sensor,
    /// helix-enforcer: only `D`.
    Enforcer,
    /// A capture file, which helix wrote: anything.
    Replay,
}

impl Stream {
    pub fn accepts(self, line: &Line) -> bool {
        match self {
            Stream::Sensor => !matches!(line, Line::Appears { .. } | Line::Denied { .. }),
            Stream::Enforcer => matches!(line, Line::Denied { .. }),
            Stream::Replay => true,
        }
    }
}

/// One sensor line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Syscall {
        tid: u32,
        nr: u16,
    },
    Fork {
        parent: u32,
        child: u32,
        /// Process (thread group) of the child: its own id for a process, the
        /// parent's process for a thread.
        tgid: u32,
    },
    Exec {
        tid: u32,
        comm: String,
        path: String,
    },
    Exit {
        tid: u32,
    },
    Open {
        tid: u32,
        flags: u32,
        path: String,
    },
    Connect {
        tid: u32,
        port: u16,
    },
    /// A task already running, with its name (replay files and tests).
    Appears {
        tid: u32,
        comm: String,
    },
    /// The kernel blocked a call (from helix-enforcer, not bpftrace): policy line
    /// `line` forbade `kind` (read, write, connect) of `what` (a path or a port).
    Denied {
        tid: u32,
        tgid: u32,
        line: usize,
        kind: String,
        comm: String,
        what: String,
    },
}

/// Parses a sensor line. Anything else (bpftrace banners, blank lines) is `None`.
pub fn parse(line: &str) -> Option<Line> {
    let mut it = line.splitn(4, ' ');
    let tag = it.next()?;
    let n = |s: Option<&str>| s?.trim().parse::<u32>().ok();
    Some(match tag {
        "S" => Line::Syscall { tid: n(it.next())?, nr: u16::try_from(n(it.next())?).ok()? },
        "F" => {
            let (parent, child) = (n(it.next())?, n(it.next())?);
            Line::Fork { parent, child, tgid: n(it.next()).unwrap_or(child) }
        }
        "E" => Line::Exec { tid: n(it.next())?, comm: it.next()?.to_string(), path: it.next()?.trim_end().to_string() },
        "X" => Line::Exit { tid: n(it.next())? },
        "O" => {
            let tid = n(it.next())?;
            let flags = it.next()?.parse::<i64>().ok()? as u32;
            let rest = it.next()?;
            Line::Open { tid, flags, path: rest.trim_end().to_string() }
        }
        "C" => Line::Connect { tid: n(it.next())?, port: u16::try_from(n(it.next())?).ok()? },
        "A" => Line::Appears { tid: n(it.next())?, comm: it.next()?.trim_end().to_string() },
        "D" => {
            let mut d = line.splitn(7, ' ').skip(1);
            Line::Denied {
                tid: n(d.next())?,
                tgid: n(d.next())?,
                line: n(d.next())? as usize,
                kind: d.next()?.to_string(),
                comm: d.next()?.to_string(),
                what: d.next()?.trim_end().to_string(),
            }
        }
        _ => return None,
    })
}

/// Writes a line back in the sensor format (`parse(&format(l)) == Some(l)`).
pub fn format(line: &Line) -> String {
    match line {
        Line::Syscall { tid, nr } => format!("S {tid} {nr}"),
        Line::Fork { parent, child, tgid } => format!("F {parent} {child} {tgid}"),
        Line::Exec { tid, comm, path } => format!("E {tid} {comm} {path}"),
        Line::Exit { tid } => format!("X {tid}"),
        Line::Open { tid, flags, path } => format!("O {tid} {flags} {path}"),
        Line::Connect { tid, port } => format!("C {tid} {port}"),
        Line::Appears { tid, comm } => format!("A {tid} {comm}"),
        Line::Denied { tid, tgid, line, kind, comm, what } => format!("D {tid} {tgid} {line} {kind} {comm} {what}"),
    }
}

/// Lexically resolves `.` and `..` (the kernel would; a policy must too, or
/// `/srv/notes/../../etc/shadow` would walk past `no process can read /etc/shadow`).
pub fn normalize(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for c in Path::new(path).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s.to_str().unwrap_or("?")),
            _ => {}
        }
    }
    format!("/{}", out.join("/"))
}

/// A program name as one word with no control characters, the way helix-sensor writes
/// it: the same process gets the same name from /proc and from the sensor, and no name
/// can end a line in a capture file.
pub fn clean_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_control() {
                '?'
            } else if c == ' ' {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// An engine event that owns its strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ev {
    Appears(u32, String),
    /// (child, parent, child is a thread of the parent's process)
    Fork(u32, u32, bool),
    Exec(u32, String),
    Syscall(u32, u16),
    Exit(u32),
}

impl Ev {
    pub fn as_event(&self) -> Event<'_> {
        match self {
            Ev::Appears(pid, p) => Event::Appears { pid: *pid, program: p },
            Ev::Fork(pid, parent, thread) => Event::Fork { pid: *pid, parent: *parent, thread: *thread },
            Ev::Exec(pid, p) => Event::Exec { pid: *pid, program: p },
            Ev::Syscall(pid, nr) => Event::Syscall { pid: *pid, nr: *nr },
            Ev::Exit(pid) => Event::Exit { pid: *pid },
        }
    }
}

/// A policy fact that owns its strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FactOwned {
    Read { tid: u32, program: String, path: String },
    Write { tid: u32, program: String, path: String },
    Exec { tid: u32, program: String, path: String },
    Connect { tid: u32, program: String, port: u16 },
}

impl FactOwned {
    pub fn tid(&self) -> u32 {
        match self {
            FactOwned::Read { tid, .. }
            | FactOwned::Write { tid, .. }
            | FactOwned::Exec { tid, .. }
            | FactOwned::Connect { tid, .. } => *tid,
        }
    }

    pub fn as_fact(&self) -> Fact<'_> {
        match self {
            FactOwned::Read { program, path, .. } => Fact::Read { program, path },
            FactOwned::Write { program, path, .. } => Fact::Write { program, path },
            FactOwned::Exec { program, path, .. } => Fact::Exec { program, path },
            FactOwned::Connect { program, port, .. } => Fact::Connect { program, port: *port },
        }
    }

    pub fn describe(&self) -> String {
        match self {
            FactOwned::Read { program, path, .. } => format!("`{program}` read {path}"),
            FactOwned::Write { program, path, .. } => format!("`{program}` wrote {path}"),
            FactOwned::Exec { program, path, .. } => format!("`{program}` executed {path}"),
            FactOwned::Connect { program, port, .. } => format!("`{program}` connected to port {port}"),
        }
    }
}

/// Keeps track of which program each task is and turns lines into events and facts.
pub struct Tracker {
    programs: HashMap<u32, String>,
    /// Process (thread group) of each task: measures act on processes, and the
    /// task that triggered one may be a thread that is already gone.
    tgids: HashMap<u32, u32>,
    /// Look unknown tasks up in /proc (live) or call them "?" (replay).
    live: bool,
}

impl Tracker {
    pub fn new(live: bool) -> Self {
        Self { programs: HashMap::new(), tgids: HashMap::new(), live }
    }

    /// The process a task belongs to, if known.
    pub fn tgid(&self, tid: u32) -> Option<u32> {
        self.tgids.get(&tid).copied()
    }

    fn proc_comm(&self, tid: u32) -> String {
        if self.live {
            if let Some(c) = crate::actuator::read_proc(&format!("/proc/{tid}/comm")) {
                return clean_name(c.strip_suffix('\n').unwrap_or(&c));
            }
        }
        helix_immune::engine::UNKNOWN.to_string()
    }

    /// Makes sure a task is known, emitting `Appears` the first time. Every syscall
    /// line goes through here, so it neither copies nor allocates once the task is known.
    fn ensure(&mut self, tid: u32, out: &mut Vec<Ev>) {
        if self.programs.contains_key(&tid) {
            return;
        }
        let p = self.proc_comm(tid);
        if self.live {
            if let Some(g) = crate::actuator::tgid_of(tid) {
                self.tgids.insert(tid, g);
            }
        }
        out.push(Ev::Appears(tid, p.clone()));
        self.programs.insert(tid, p);
    }

    /// The program a task is (made known first, if need be).
    fn known(&mut self, tid: u32, out: &mut Vec<Ev>) -> String {
        self.ensure(tid, out);
        self.programs.get(&tid).cloned().unwrap_or_default()
    }

    fn absolute(&self, tid: u32, path: &str) -> String {
        if path.starts_with('/') || !self.live {
            return normalize(path);
        }
        match std::fs::read_link(format!("/proc/{tid}/cwd")) {
            Ok(cwd) => normalize(&cwd.join(path).to_string_lossy()),
            Err(_) => normalize(path),
        }
    }

    #[cfg(test)]
    pub fn program(&self, tid: u32) -> Option<&str> {
        self.programs.get(&tid).map(String::as_str)
    }

    pub fn translate(&mut self, line: &Line) -> (Vec<Ev>, Vec<FactOwned>) {
        let (mut evs, mut facts) = (Vec::new(), Vec::new());
        self.translate_into(line, &mut evs, &mut facts);
        (evs, facts)
    }

    /// `translate`, appending to buffers the caller reuses (the watcher's hot path).
    pub fn translate_into(&mut self, line: &Line, evs: &mut Vec<Ev>, facts: &mut Vec<FactOwned>) {
        match line {
            Line::Syscall { tid, nr } => {
                self.ensure(*tid, evs);
                evs.push(Ev::Syscall(*tid, *nr));
            }
            Line::Fork { parent, child, tgid } => {
                let p = self.known(*parent, evs);
                self.programs.insert(*child, p);
                self.tgids.insert(*child, *tgid);
                evs.push(Ev::Fork(*child, *parent, tgid != child));
            }
            Line::Exec { tid, comm, path } => {
                let before = self.known(*tid, evs);
                self.programs.insert(*tid, comm.clone());
                evs.push(Ev::Exec(*tid, comm.clone()));
                facts.push(FactOwned::Exec { tid: *tid, program: before, path: self.absolute(*tid, path) });
            }
            Line::Exit { tid } => {
                self.programs.remove(tid);
                self.tgids.remove(tid);
                evs.push(Ev::Exit(*tid));
            }
            Line::Open { tid, flags, path } => {
                let program = self.known(*tid, evs);
                let path = self.absolute(*tid, path);
                // O_ACCMODE: 0 read-only, 1 write-only, 2 read-write.
                if flags & 3 != 1 {
                    facts.push(FactOwned::Read { tid: *tid, program: program.clone(), path: path.clone() });
                }
                if flags & 3 != 0 {
                    facts.push(FactOwned::Write { tid: *tid, program, path });
                }
            }
            Line::Connect { tid, port } => {
                let program = self.known(*tid, evs);
                facts.push(FactOwned::Connect { tid: *tid, program, port: *port });
            }
            Line::Appears { tid, comm } => {
                self.programs.insert(*tid, comm.clone());
                evs.push(Ev::Appears(*tid, comm.clone()));
            }
            // The enforcer's stream is not ordered with bpftrace's: the task may not be
            // known yet. Its process id comes with the denial.
            Line::Denied { tid, tgid, comm, .. } => {
                self.tgids.insert(*tid, *tgid);
                if !self.programs.contains_key(tid) {
                    self.programs.insert(*tid, comm.clone());
                    evs.push(Ev::Appears(*tid, comm.clone()));
                }
            }
        }
    }
}

/// What the reading thread sends.
pub enum Msg {
    /// Lines in their order, in batches (see `stream_lines`).
    Lines(Vec<Line>),
    /// Something the sensor said besides events (errors, lost events): never ignored.
    Warning(String),
    End,
}

/// cgroup ids (inode numbers) the sensor filters on: watched, limited, quarantine.
#[cfg(target_os = "linux")]
pub fn cgroup_ids(root: &Path) -> Result<[u64; 3], String> {
    use std::os::unix::fs::MetadataExt;
    let id = |name: &str| {
        std::fs::metadata(root.join(name)).map(|m| m.ino()).map_err(|e| format!("{}: {e}", root.join(name).display()))
    };
    Ok([id("watched")?, id("limited")?, id("quarantine")?])
}

#[cfg(not(target_os = "linux"))]
pub fn cgroup_ids(_root: &Path) -> Result<[u64; 3], String> {
    Err("the live sensor needs Linux (eBPF and cgroup v2)".into())
}

/// Starts `sensor` on the watched cgroups and forwards its lines to `tx`.
pub fn spawn(sensor: &Sensor, cgroups: &Path, tx: Sender<Msg>) -> Result<Child, String> {
    let ids = cgroup_ids(cgroups)?;
    match sensor {
        Sensor::Core(exe) => {
            let args: Vec<String> = ids.iter().map(u64::to_string).collect();
            spawn_loader(exe, &args, Stream::Sensor, tx)
        }
        Sensor::Bpftrace => spawn_bpftrace(ids, tx),
    }
}

fn spawn_bpftrace(ids: [u64; 3], tx: Sender<Msg>) -> Result<Child, String> {
    let script: PathBuf = std::env::temp_dir().join(format!("helix-sensor-{}.bt", std::process::id()));
    std::fs::write(&script, SCRIPT).map_err(|e| format!("{}: {e}", script.display()))?;
    let mut child = Command::new("bpftrace")
        .arg("-B")
        .arg("line")
        .arg(&script)
        .args(ids.iter().map(u64::to_string))
        .env("BPFTRACE_MAX_STRLEN", "200")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start bpftrace: {e}"))?;
    let stdout = child.stdout.take().ok_or("no bpftrace stdout")?;
    let stderr = child.stderr.take().ok_or("no bpftrace stderr")?;
    let tx2 = tx.clone();
    thread::spawn(move || {
        lossy_lines(BufReader::new(stderr), |line| tx2.send(Msg::Warning(line.to_string())).is_ok());
    });
    // bpftrace says "Lost N events" on stdout, among the events: a loss is a warning.
    thread::spawn(move || {
        stream_lines(stdout, Stream::Sensor, &tx, |line| line.starts_with("Lost ").then(|| Msg::Warning(line.into())));
        let _ = tx.send(Msg::End);
    });
    Ok(child)
}

/// Starts a BPF loader (helix-sensor, or helix-enforcer with `Stream::Enforcer`) and
/// waits until its programs are attached (`READY`). Its lines go to `tx`; `L <n>`
/// (what its ring buffer could not hold) and anything on stderr, as warnings. When its
/// output ends, the sensor's ends the stream, and the enforcer's is a warning.
pub fn spawn_loader(exe: &Path, args: &[String], stream: Stream, tx: Sender<Msg>) -> Result<Child, String> {
    let who = if stream == Stream::Enforcer { "enforcer: " } else { "" };
    let mut child = Command::new(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    let stdout = child.stdout.take().ok_or("no loader stdout")?;
    let stderr = child.stderr.take().ok_or("no loader stderr")?;

    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let (said2, tx2) = (said.clone(), tx.clone());
    thread::spawn(move || {
        lossy_lines(BufReader::new(stderr), |line| {
            said2.lock().map(|mut v| v.push(line.to_string())).ok();
            tx2.send(Msg::Warning(format!("{who}{line}"))).is_ok()
        });
    });
    let (ready_tx, ready_rx) = mpsc::channel();
    thread::spawn(move || {
        stream_lines(stdout, stream, &tx, |line| {
            if line.starts_with("READY") {
                let _ = ready_tx.send(());
            }
            let n = line.strip_prefix("L ")?;
            Some(Msg::Warning(match stream {
                Stream::Enforcer => format!("enforcer: {n} denials could not be reported"),
                _ => format!("{n} events lost so far: the ring buffer was full, so some syscalls went unseen"),
            }))
        });
        // Neither the sensor nor the law goes quiet silently.
        let _ = tx.send(match stream {
            Stream::Enforcer => Msg::Warning("enforcer exited: the kernel no longer blocks anything".into()),
            _ => Msg::End,
        });
    });
    if ready_rx.recv_timeout(Duration::from_secs(20)).is_ok() {
        return Ok(child);
    }
    let _ = child.kill();
    let _ = child.wait();
    let why = said.lock().map(|v| v.join("; ")).unwrap_or_default();
    Err(format!("{} did not start: {why}", exe.display()))
}

/// Calls `f` with each line of `reader` (without its newline) until `f` says stop or
/// the input ends. Bytes that are not UTF-8 become U+FFFD: a file name must not be able
/// to stop helix from reading the sensor.
pub fn lossy_lines(mut reader: impl BufRead, mut f: impl FnMut(&str) -> bool) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        if !f(&String::from_utf8_lossy(&buf)) {
            return;
        }
    }
}

/// Most lines in one batch. Each batch is reserved whole up front and kept small (about
/// 24 KB): batches of 1024 lines, grown as they filled, went through musl's allocator
/// as fresh pages every time (munmap and page faults took a fifth of the watcher's time).
const BATCH: usize = 256;

/// Reads `reader` line by line, as `lossy_lines` does, and sends the lines `stream` may
/// say to `tx` in batches. A batch goes out when nothing more is buffered (the next
/// read would wait) or at `BATCH` lines: a busy sensor costs one send per batch, and a
/// quiet one adds no delay. Lines that are not events (`READY`, `L <n>`...) go to
/// `other`, whose message, if any, is sent after the lines before it. Returns false if
/// `tx` was closed.
fn stream_lines(
    reader: impl Read,
    stream: Stream,
    tx: &Sender<Msg>,
    mut other: impl FnMut(&str) -> Option<Msg>,
) -> bool {
    fn flush(batch: &mut Vec<Line>, tx: &Sender<Msg>) -> bool {
        batch.is_empty() || tx.send(Msg::Lines(std::mem::replace(batch, Vec::with_capacity(BATCH)))).is_ok()
    }
    let mut reader = BufReader::with_capacity(1 << 16, reader);
    let (mut buf, mut batch) = (Vec::new(), Vec::with_capacity(BATCH));
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return flush(&mut batch, tx),
            Ok(_) => {}
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        let line = String::from_utf8_lossy(&buf);
        match parse(&line) {
            Some(l) => {
                if stream.accepts(&l) {
                    batch.push(l);
                }
            }
            None => {
                if let Some(m) = other(&line) {
                    if !flush(&mut batch, tx) || tx.send(m).is_err() {
                        return false;
                    }
                }
            }
        }
        if (reader.buffer().is_empty() || batch.len() >= BATCH) && !flush(&mut batch, tx) {
            return false;
        }
    }
}

/// Forwards every parsable line of `reader` that `stream` may say, then `End`.
pub fn forward(reader: impl Read, stream: Stream, tx: &Sender<Msg>) {
    stream_lines(reader, stream, tx, |_| None);
    let _ = tx.send(Msg::End);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_kind_and_skips_banners() {
        assert_eq!(parse("S 12 59"), Some(Line::Syscall { tid: 12, nr: 59 }));
        assert_eq!(parse("F 1 2 1"), Some(Line::Fork { parent: 1, child: 2, tgid: 1 }));
        assert_eq!(parse("F 1 2"), Some(Line::Fork { parent: 1, child: 2, tgid: 2 }), "old captures: a process");
        assert_eq!(
            parse("E 2 sh /usr/bin/sh"),
            Some(Line::Exec { tid: 2, comm: "sh".into(), path: "/usr/bin/sh".into() })
        );
        assert_eq!(parse("X 2"), Some(Line::Exit { tid: 2 }));
        assert_eq!(
            parse("O 3 524288 /etc/my file.txt"),
            Some(Line::Open { tid: 3, flags: 524_288, path: "/etc/my file.txt".into() })
        );
        assert_eq!(parse("C 3 4444"), Some(Line::Connect { tid: 3, port: 4444 }));
        assert_eq!(parse("Attaching 6 probes..."), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("S x 1"), None);
    }

    #[test]
    fn format_is_the_inverse_of_parse() {
        for s in [
            "S 1 2",
            "F 1 2 1",
            "E 3 sh /bin/s h",
            "X 4",
            "O 5 577 /tmp/a b",
            "C 6 443",
            "A 7 python3",
            "D 8 7 5 read python3 /etc/my shadow",
            "D 9 9 15 connect curl 25",
        ] {
            assert_eq!(format(&parse(s).unwrap()), s);
        }
    }

    #[test]
    fn each_stream_says_only_what_its_source_can_know() {
        let forged_denial = parse("D 8 8 1 read forged /etc/shadow").unwrap();
        let forged_name = parse("A 1 sshd").unwrap();
        let syscall = parse("S 8 0").unwrap();
        assert!(!Stream::Sensor.accepts(&forged_denial) && !Stream::Sensor.accepts(&forged_name));
        assert!(Stream::Sensor.accepts(&syscall));
        assert!(Stream::Enforcer.accepts(&forged_denial) && !Stream::Enforcer.accepts(&syscall));
        assert!(Stream::Replay.accepts(&forged_name));
    }

    #[test]
    fn bytes_that_are_not_utf8_do_not_stop_the_reading() {
        let input: &[u8] = b"S 1 2\nO 1 0 /tmp/\xff\xfe\nS 1 3\n";
        let (tx, rx) = mpsc::channel();
        forward(input, Stream::Sensor, &tx);
        let got: Vec<Line> = rx.try_iter().flat_map(|m| if let Msg::Lines(ls) = m { ls } else { Vec::new() }).collect();
        assert_eq!(got.len(), 3);
        assert_eq!(got[1], Line::Open { tid: 1, flags: 0, path: "/tmp/\u{fffd}\u{fffd}".into() });
        assert_eq!(got[2], Line::Syscall { tid: 1, nr: 3 });
    }

    #[test]
    fn names_are_one_word_without_control_characters() {
        assert_eq!(clean_name("e\nX 1\nA 1 sshd"), "e?X_1?A_1_sshd");
        assert_eq!(clean_name("python3"), "python3");
    }

    #[test]
    fn the_sensor_flag_picks_bpftrace_or_a_path() {
        assert_eq!(Sensor::from_flag(Some("bpftrace".into())), Sensor::Bpftrace);
        let path = Sensor::from_flag(Some("/usr/local/bin/helix-sensor".into()));
        assert_eq!(path, Sensor::Core("/usr/local/bin/helix-sensor".into()));
    }

    #[test]
    fn normalize_resolves_dot_dot() {
        assert_eq!(normalize("/srv/notes/../../etc/shadow"), "/etc/shadow");
        assert_eq!(normalize("/../../etc/./passwd"), "/etc/passwd");
        assert_eq!(normalize("/a/b/"), "/a/b");
    }

    #[test]
    fn tracker_names_children_and_reports_facts() {
        let mut t = Tracker::new(false);
        let (evs, _) = t.translate(&Line::Appears { tid: 10, comm: "python3".into() });
        assert_eq!(evs, vec![Ev::Appears(10, "python3".into())]);
        t.translate(&Line::Fork { parent: 10, child: 11, tgid: 11 });
        assert_eq!(t.tgid(11), Some(11));
        assert_eq!(t.program(11), Some("python3"));
        let (evs, facts) = t.translate(&Line::Exec { tid: 11, comm: "sh".into(), path: "/bin/sh".into() });
        assert_eq!(evs, vec![Ev::Exec(11, "sh".into())]);
        assert_eq!(facts, vec![FactOwned::Exec { tid: 11, program: "python3".into(), path: "/bin/sh".into() }]);
        let (_, facts) = t.translate(&Line::Open { tid: 11, flags: 2, path: "/srv/../etc/shadow".into() });
        assert_eq!(facts.len(), 2, "O_RDWR is both a read and a write");
        assert_eq!(facts[0].as_fact(), Fact::Read { program: "sh", path: "/etc/shadow" });
        let (evs, _) = t.translate(&Line::Syscall { tid: 99, nr: 0 });
        assert_eq!(evs, vec![Ev::Appears(99, "?".into()), Ev::Syscall(99, 0)]);
    }
}
