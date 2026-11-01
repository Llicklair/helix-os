//! The control channel: how a person talks to a running `helix watch`.
//!
//! The CLI drops a command file into the control directory and waits for the
//! daemon's answer. This module is the only place where a
//! [`HumanAuthorization`] is created (check.sh enforces it): every relaxation of a
//! measure traces back to a command a person typed, with their name and reason.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use helix_immune::HumanAuthorization;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Undo the measures on a process.
    Revert,
    /// It was legitimate: learn it as self and undo.
    Tolerate,
    /// It was a threat: remember it.
    Confirm,
    /// Stop the daemon cleanly.
    Stop,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Command {
    pub id: String,
    pub action: Action,
    pub pid: u32,
    /// Signature name for `confirm`.
    pub name: Option<String>,
    pub who: String,
    pub why: String,
}

impl Command {
    /// The person behind this command, as the engine needs it to relax a measure.
    pub fn authorization(&self) -> HumanAuthorization {
        HumanAuthorization::from_person(self.who.clone(), self.why.clone())
    }
}

/// CLI side: sends a command and waits for the daemon to answer it.
pub fn send(dir: &Path, mut cmd: Command, wait: Duration) -> Result<String, String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    cmd.id = format!("{}-{}", crate::auditlog::now_ms(), std::process::id());
    let tmp = dir.join(format!("{}.tmp", cmd.id));
    let text = serde_json::to_string(&cmd).map_err(|e| e.to_string())?;
    fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, dir.join(format!("{}.cmd", cmd.id))).map_err(|e| e.to_string())?;
    let answer = dir.join(format!("{}.done", cmd.id));
    let start = Instant::now();
    while start.elapsed() < wait {
        if let Ok(text) = fs::read_to_string(&answer) {
            let _ = fs::remove_file(&answer);
            return Ok(text);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!("no answer from helix watch within {wait:?} (is it running with --control {}?)", dir.display()))
}

/// Daemon side: commands waiting, oldest first.
pub fn pending(dir: &Path) -> Vec<(PathBuf, Result<Command, String>)> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> =
        rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "cmd")).collect();
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let cmd = fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
            (p, cmd)
        })
        .collect()
}

/// Daemon side: answers a command and removes it.
pub fn answer(command_file: &Path, text: &str) {
    let _ = fs::write(command_file.with_extension("done"), text);
    let _ = fs::remove_file(command_file);
}
