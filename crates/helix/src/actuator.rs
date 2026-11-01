//! Actuators: what limit and isolate actually do to a process, and how to undo it.
//!
//! On Linux they use cgroup v2 under a root (by default /sys/fs/cgroup/helix) with
//! three children: `watched` (where the service runs), `limited` (cpu.max capped)
//! and `quarantine` (cgroup.freeze = 1). Measures move a whole process (its thread
//! group); undoing moves it back where it was. Isolating never kills: the process is
//! frozen with its memory intact, and evidence is copied out of /proc first.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use helix_immune::Level;

pub trait Actuator {
    /// Applies the measure for `level` to the process of task `tid` (`tgid` when the
    /// sensor knows it: the task may be a thread that is already gone). Returns what
    /// was done, in words, for the audit log.
    fn apply(&mut self, tid: u32, tgid: Option<u32>, level: Level) -> Result<String, String>;
    /// Undoes whatever was applied to the process of `pid` (a tid or a tgid).
    fn undo(&mut self, pid: u32) -> Result<String, String>;
}

/// Does nothing, says what it would have done (replays and non-Linux hosts).
#[derive(Default)]
pub struct DryRun;

impl Actuator for DryRun {
    fn apply(&mut self, tid: u32, _tgid: Option<u32>, level: Level) -> Result<String, String> {
        Ok(format!("dry run: would apply `{}` to task {tid}", level.name()))
    }

    fn undo(&mut self, pid: u32) -> Result<String, String> {
        Ok(format!("dry run: would undo the measures on {pid}"))
    }
}

pub struct Cgroups {
    root: PathBuf,
    evidence: PathBuf,
    /// tgid -> (level applied, cgroup it came from)
    applied: HashMap<u32, (Level, PathBuf)>,
    /// tid -> tgid, for undoing by the task id shown in an alert
    groups: HashMap<u32, u32>,
}

/// A /proc file as text. Not `read_to_string`: a process picks its own name, which
/// shows up in some of these files, and a name that is not UTF-8 must not hide it.
pub fn read_proc(path: &str) -> Option<String> {
    fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Thread group (process) id of a task.
pub fn tgid_of(tid: u32) -> Option<u32> {
    let status = read_proc(&format!("/proc/{tid}/status"))?;
    status.lines().find_map(|l| l.strip_prefix("Tgid:")).and_then(|v| v.trim().parse().ok())
}

/// The cgroup2 mount point, from /proc/mounts.
fn cgroup2_mount() -> Option<PathBuf> {
    read_proc("/proc/mounts")?.lines().find_map(|line| {
        let mut f = line.split_whitespace();
        let (_, path, kind) = (f.next()?, f.next()?, f.next()?);
        (kind == "cgroup2").then(|| PathBuf::from(path))
    })
}

/// The cgroup directory a process is in (cgroup v2: the `0::` line).
fn cgroup_of(tgid: u32, mount: &Path) -> Option<PathBuf> {
    let text = read_proc(&format!("/proc/{tgid}/cgroup"))?;
    let rel = text.lines().find_map(|l| l.strip_prefix("0::"))?;
    Some(mount.join(rel.trim_start_matches('/')))
}

fn move_to(tgid: u32, cgroup: &Path) -> Result<(), String> {
    fs::write(cgroup.join("cgroup.procs"), tgid.to_string())
        .map_err(|e| format!("moving {tgid} to {}: {e}", cgroup.display()))
}

impl Cgroups {
    pub fn new(root: PathBuf, evidence: PathBuf) -> Result<Self, String> {
        for child in ["watched", "limited", "quarantine"] {
            if !root.join(child).is_dir() {
                return Err(format!("{} is missing (see lab/setup-cgroups.sh)", root.join(child).display()));
            }
        }
        fs::create_dir_all(&evidence).map_err(|e| format!("{}: {e}", evidence.display()))?;
        Ok(Self { root, evidence, applied: HashMap::new(), groups: HashMap::new() })
    }

    /// Where cgroup2 is mounted. The lab's root is `<mount>/helix`, but a systemd
    /// service's delegated subtree sits deeper (`<mount>/system.slice/helix.service`,
    /// docs/sistema.md), so ask /proc/mounts before guessing from the root.
    fn mount(&self) -> PathBuf {
        cgroup2_mount()
            .unwrap_or_else(|| self.root.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone()))
    }

    /// Copies what /proc knows about the process before touching it.
    fn collect_evidence(&self, tgid: u32) -> PathBuf {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let dir = self.evidence.join(format!("{tgid}-{stamp}"));
        let _ = fs::create_dir_all(&dir);
        for f in ["cmdline", "status", "maps", "cgroup", "environ"] {
            if let Ok(b) = fs::read(format!("/proc/{tgid}/{f}")) {
                let _ = fs::write(dir.join(f), b);
            }
        }
        let mut links = String::new();
        for l in ["exe", "cwd"] {
            if let Ok(t) = fs::read_link(format!("/proc/{tgid}/{l}")) {
                links += &format!("{l} -> {}\n", t.display());
            }
        }
        if let Ok(fds) = fs::read_dir(format!("/proc/{tgid}/fd")) {
            for fd in fds.flatten() {
                if let Ok(t) = fs::read_link(fd.path()) {
                    links += &format!("fd {} -> {}\n", fd.file_name().to_string_lossy(), t.display());
                }
            }
        }
        for net in ["tcp", "tcp6", "udp"] {
            if let Ok(t) = fs::read_to_string(format!("/proc/{tgid}/net/{net}")) {
                let _ = fs::write(dir.join(format!("net-{net}")), t);
            }
        }
        let _ = fs::write(dir.join("links"), links);
        dir
    }
}

impl Actuator for Cgroups {
    fn apply(&mut self, tid: u32, tgid: Option<u32>, level: Level) -> Result<String, String> {
        let target = match level {
            Level::Limit => "limited",
            Level::Isolate => "quarantine",
            _ => return Ok(format!("`{}` has no effect on the process", level.name())),
        };
        let tgid = tgid
            .filter(|g| Path::new(&format!("/proc/{g}")).exists())
            .or_else(|| tgid_of(tid))
            .ok_or_else(|| format!("not applied: task {tid} and its process already exited"))?;
        self.groups.insert(tid, tgid);
        if let Some((already, _)) = self.applied.get(&tgid) {
            if *already >= level {
                return Ok(format!("process {tgid} is already under `{}`", already.name()));
            }
        }
        let evidence = self.collect_evidence(tgid);
        let from = match self.applied.get(&tgid) {
            Some((_, from)) => from.clone(),
            None => cgroup_of(tgid, &self.mount()).unwrap_or_else(|| self.root.join("watched")),
        };
        move_to(tgid, &self.root.join(target))?;
        self.applied.insert(tgid, (level, from));
        Ok(format!("process {tgid} moved to {target}; evidence in {}", evidence.display()))
    }

    fn undo(&mut self, pid: u32) -> Result<String, String> {
        let tgid = self.groups.get(&pid).copied().unwrap_or(pid);
        let (level, from) = self.applied.remove(&tgid).ok_or_else(|| format!("no measure applied to {pid}"))?;
        move_to(tgid, &from)?;
        Ok(format!("process {tgid} released from `{}` back to {}", level.name(), from.display()))
    }
}
