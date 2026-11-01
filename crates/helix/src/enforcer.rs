//! The kernel arm of the law: `helix-enforcer` (BPF LSM programs and their loader,
//! in `enforcer/`) blocks the calls that a kernel-expressible rule forbids *before*
//! they take effect, for the watched cgroups only. Rules the kernel cannot express
//! stay with the reactive layer in `watch`.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use helix_policy::{KernelRule, Policy, Subject};

use crate::sensor::{self, Msg};

/// Rules the BPF side can hold (`MAX_RULES` in enforcer/helix_enforcer.h).
pub const RULES_MAX: usize = 16;

/// The rules file `helix-enforcer` reads, and the policy lines it covers. Rules the
/// kernel cannot express, or beyond `RULES_MAX`, are left out (they stay reactive).
pub fn rules_file(policy: &Policy) -> (String, Vec<usize>) {
    let mut text = String::from("# written by helix from the policy; format in enforcer/helix_enforcer.c\n");
    let mut lines = Vec::new();
    for r in policy.rules() {
        let Some(form) = r.kernel_form() else { continue };
        if lines.len() == RULES_MAX {
            break;
        }
        let subject = match &r.subject {
            Subject::AnyProcess => "*",
            Subject::Program(p) => p.as_str(),
        };
        text += &match form {
            KernelRule::Open { write, path, prefix } => format!(
                "{} {} {subject} {} {path}\n",
                if write { "write" } else { "read" },
                r.line,
                if prefix { "prefix" } else { "exact" }
            ),
            KernelRule::Connect { port } => format!("connect {} {subject} - {port}\n", r.line),
        };
        lines.push(r.line);
    }
    (text, lines)
}

pub struct Enforcer {
    child: Child,
    /// Policy lines the kernel enforces.
    pub kernel_lines: Vec<usize>,
}

impl Enforcer {
    /// Starts `helix-enforcer` and waits until its programs are attached. Its denials
    /// arrive on `tx` as sensor lines; anything it says on stderr, as warnings.
    pub fn start(exe: &Path, policy: &Policy, cgroups: &Path, tx: Sender<Msg>) -> Result<Self, String> {
        let ids = sensor::cgroup_ids(cgroups)?;
        let (text, kernel_lines) = rules_file(policy);
        let file = std::env::temp_dir().join(format!("helix-rules-{}.txt", std::process::id()));
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
        let mut child = Command::new(exe)
            .arg(&file)
            .args(ids.iter().map(u64::to_string))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
        let stdout = child.stdout.take().ok_or("no enforcer stdout")?;
        let stderr = child.stderr.take().ok_or("no enforcer stderr")?;

        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let (said2, tx2) = (said.clone(), tx.clone());
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                said2.lock().map(|mut v| v.push(line.clone())).ok();
                let _ = tx2.send(Msg::Warning(format!("enforcer: {line}")));
            }
        });
        let (ready_tx, ready_rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.starts_with("READY") {
                    let _ = ready_tx.send(());
                } else if let Some(n) = line.strip_prefix("L ") {
                    let _ = tx.send(Msg::Warning(format!("enforcer: {n} denials could not be reported")));
                } else if let Some(l) = sensor::parse(&line) {
                    let _ = tx.send(Msg::Line(l));
                }
            }
            // The law does not go quiet silently.
            let _ = tx.send(Msg::Warning("enforcer exited: the kernel no longer blocks anything".into()));
        });
        if ready_rx.recv_timeout(Duration::from_secs(20)).is_ok() {
            return Ok(Self { child, kernel_lines });
        }
        let _ = child.kill();
        let _ = child.wait();
        let why = said.lock().map(|v| v.join("; ")).unwrap_or_default();
        Err(format!("helix-enforcer did not start: {why}"))
    }

    pub fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_file_carries_only_what_the_kernel_can_hold() {
        let policy = Policy::parse(
            "no process can read /etc/shadow\n\
             no process can write /etc/cron*/**\n\
             python3 cannot write /root/.ssh/**\n\
             no process can connect to port 25\n\
             sh cannot exec /usr/bin/nc\n",
            "/root",
        )
        .unwrap();
        let (text, lines) = rules_file(&policy);
        let rules: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(rules, vec!["read 1 * exact /etc/shadow", "write 3 python3 prefix /root/.ssh/", "connect 4 * - 25"]);
        assert_eq!(lines, vec![1, 3, 4]);
    }
}
