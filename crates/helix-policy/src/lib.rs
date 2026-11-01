//! Innate immunity (whitepaper, "Seguridad determinista: la inmunidad innata"):
//! readable, fixed, auditable rules that always hold, with or without AI.
//!
//! ```text
//! # one rule per line
//! no process can read /etc/shadow
//! no process can connect to port 25
//! python3 cannot exec /usr/bin/nc*
//! browser cannot read ~/Documents/**
//! ```
//!
//! Patterns: `*` matches within one path segment, `**` across segments, `?` one
//! character. A policy that does not parse is an error, never an empty policy: the
//! law does not fail silently. It does not learn and it is not creative: if a rule
//! says no, it is no.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Who a rule applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    AnyProcess,
    Program(String),
}

/// What a rule forbids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Read(String),
    Write(String),
    Exec(String),
    Connect(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// 1-based line in the policy file.
    pub line: usize,
    /// The rule as written, for explanations and the audit log.
    pub text: String,
    pub subject: Subject,
    pub forbids: Action,
}

/// Something a process did (or tried), as seen by the sensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact<'a> {
    Read { program: &'a str, path: &'a str },
    Write { program: &'a str, path: &'a str },
    Exec { program: &'a str, path: &'a str },
    Connect { program: &'a str, port: u16 },
}

impl Fact<'_> {
    pub fn program(&self) -> &str {
        match self {
            Fact::Read { program, .. }
            | Fact::Write { program, .. }
            | Fact::Exec { program, .. }
            | Fact::Connect { program, .. } => program,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "policy line {}: {}", self.line, self.message)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    rules: Vec<Rule>,
}

impl Policy {
    /// Parses a policy. `home` replaces a leading `~` in patterns.
    pub fn parse(text: &str, home: &str) -> Result<Self, ParseError> {
        let mut rules = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = i + 1;
            let content = raw.split('#').next().unwrap_or("").trim();
            if content.is_empty() {
                continue;
            }
            let err = |message: &str| ParseError { line, message: message.to_string() };
            let words: Vec<&str> = content.split_whitespace().collect();
            let (subject, rest) = match words.as_slice() {
                ["no", "process", "can", rest @ ..] => (Subject::AnyProcess, rest),
                [program, "cannot", rest @ ..] => (Subject::Program((*program).to_string()), rest),
                _ => return Err(err("expected `no process can <action>` or `<program> cannot <action>`")),
            };
            let forbids = match rest {
                ["read", p] => Action::Read(expand(p, home)),
                ["write", p] => Action::Write(expand(p, home)),
                ["exec", p] => Action::Exec(expand(p, home)),
                ["connect", "to", "port", n] => {
                    Action::Connect(n.parse().map_err(|_| err("port must be a number from 0 to 65535"))?)
                }
                _ => {
                    return Err(err(
                        "action must be `read <path>`, `write <path>`, `exec <path>` or `connect to port <n>`",
                    ));
                }
            };
            rules.push(Rule { line, text: content.to_string(), subject, forbids });
        }
        Ok(Self { rules })
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// The first rule `fact` breaks, if any.
    pub fn check(&self, fact: &Fact<'_>) -> Option<&Rule> {
        self.rules.iter().find(|r| r.breaks(fact))
    }
}

/// A rule as the kernel can enforce it *before* the call takes effect (BPF LSM):
/// only shapes a BPF program can match without a general glob engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelRule<'a> {
    /// Opening `path` for reading (or writing); `prefix` when the rule was
    /// `<dir>/**`, in which case `path` is the directory with its trailing `/`.
    Open {
        write: bool,
        path: &'a str,
        prefix: bool,
    },
    Connect {
        port: u16,
    },
}

/// Longest path a kernel rule can hold (the BPF side's `RULE_PATH - 1`).
pub const KERNEL_PATH_MAX: usize = 127;
/// Longest program name the kernel keeps (`TASK_COMM_LEN - 1`).
pub const KERNEL_COMM_MAX: usize = 15;

impl Rule {
    /// Does `fact` break this rule?
    pub fn breaks(&self, fact: &Fact<'_>) -> bool {
        applies(&self.subject, fact.program()) && forbids(&self.forbids, fact)
    }

    /// How the kernel can enforce this rule, or `None` if only the reactive layer can
    /// (glob patterns in the middle of a path, `exec`, overlong paths or names).
    pub fn kernel_form(&self) -> Option<KernelRule<'_>> {
        if let Subject::Program(p) = &self.subject {
            if p.len() > KERNEL_COMM_MAX {
                return None;
            }
        }
        let (write, pattern) = match &self.forbids {
            Action::Connect(port) => return Some(KernelRule::Connect { port: *port }),
            Action::Exec(_) => return None,
            Action::Read(p) => (false, p.as_str()),
            Action::Write(p) => (true, p.as_str()),
        };
        let literal = |s: &str| !s.contains(['*', '?']) && !s.contains(char::is_whitespace) && s.starts_with('/');
        let (path, prefix) = match pattern.strip_suffix("**") {
            Some(dir) if dir.ends_with('/') && literal(dir) => (dir, true),
            _ if literal(pattern) => (pattern, false),
            _ => return None,
        };
        (path.len() <= KERNEL_PATH_MAX).then_some(KernelRule::Open { write, path, prefix })
    }
}

fn expand(pattern: &str, home: &str) -> String {
    match pattern.strip_prefix('~') {
        Some(rest) => format!("{}{rest}", home.trim_end_matches('/')),
        None => pattern.to_string(),
    }
}

fn applies(subject: &Subject, program: &str) -> bool {
    match subject {
        Subject::AnyProcess => true,
        Subject::Program(p) => p == program,
    }
}

fn forbids(action: &Action, fact: &Fact<'_>) -> bool {
    match (action, fact) {
        (Action::Read(p), Fact::Read { path, .. }) => matches(p, path),
        (Action::Write(p), Fact::Write { path, .. }) => matches(p, path),
        (Action::Exec(p), Fact::Exec { path, .. }) => matches(p, path),
        (Action::Connect(port), Fact::Connect { port: q, .. }) => port == q,
        _ => false,
    }
}

/// Glob match: `*` within a segment, `**` across segments, `?` one non-`/` char.
pub fn matches(pattern: &str, path: &str) -> bool {
    glob(pattern.as_bytes(), path.as_bytes())
}

fn glob(p: &[u8], s: &[u8]) -> bool {
    match p {
        [] => s.is_empty(),
        [b'*', b'*', rest @ ..] => {
            let rest = rest.strip_prefix(b"/").filter(|r| !r.is_empty() || s.is_empty()).unwrap_or(rest);
            (0..=s.len()).any(|i| glob(rest, &s[i..]))
        }
        [b'*', rest @ ..] => {
            let segment = s.iter().position(|&c| c == b'/').unwrap_or(s.len());
            (0..=segment).any(|i| glob(rest, &s[i..]))
        }
        [b'?', rest @ ..] => matches!(s, [c, tail @ ..] if *c != b'/' && glob(rest, tail)),
        [c, rest @ ..] => matches!(s, [d, tail @ ..] if c == d && glob(rest, tail)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLICY: &str = "\
# the examples from the whitepaper, and a couple more
browser cannot read ~/Documents/**
no process can connect to port 25
no process can read /etc/shadow   # credentials
python3 cannot exec /usr/bin/nc*
";

    fn policy() -> Policy {
        Policy::parse(POLICY, "/home/marcos").unwrap()
    }

    #[test]
    fn parses_every_rule_with_its_line() {
        let p = policy();
        assert_eq!(p.rules().len(), 4);
        assert_eq!(p.rules()[0].line, 2);
        assert_eq!(p.rules()[0].forbids, Action::Read("/home/marcos/Documents/**".into()));
        assert_eq!(p.rules()[2].text, "no process can read /etc/shadow");
    }

    #[test]
    fn breaks_and_allowances() {
        let p = policy();
        let broken = |f: Fact<'_>| p.check(&f).map(|r| r.line);
        assert_eq!(broken(Fact::Read { program: "browser", path: "/home/marcos/Documents/tax/2026.pdf" }), Some(2));
        assert_eq!(broken(Fact::Read { program: "editor", path: "/home/marcos/Documents/tax/2026.pdf" }), None);
        assert_eq!(broken(Fact::Connect { program: "anything", port: 25 }), Some(3));
        assert_eq!(broken(Fact::Connect { program: "anything", port: 587 }), None);
        assert_eq!(broken(Fact::Read { program: "cat", path: "/etc/shadow" }), Some(4));
        assert_eq!(broken(Fact::Write { program: "cat", path: "/etc/shadow" }), None);
        assert_eq!(broken(Fact::Exec { program: "python3", path: "/usr/bin/nc.openbsd" }), Some(5));
        assert_eq!(broken(Fact::Exec { program: "python3", path: "/usr/bin/sh" }), None);
    }

    #[test]
    fn a_bad_line_is_an_error_not_an_empty_policy() {
        let e = Policy::parse("no process can read /etc/shadow\nbrowser may read ~/x\n", "/h").unwrap_err();
        assert_eq!(e.line, 2);
        let e = Policy::parse("no process can connect to port 99999", "/h").unwrap_err();
        assert!(e.message.contains("port"));
    }

    #[test]
    fn the_kernel_takes_exact_paths_directories_and_ports_and_nothing_else() {
        let text = "\
no process can read /etc/shadow
no process can write /root/.ssh/**
no process can write /etc/cron*/**
no process can connect to port 25
python3 cannot exec /usr/bin/nc*
browser cannot read ~/Documents/**
a-very-long-program-name cannot read /etc/passwd
no process can read relative/path
";
        let p = Policy::parse(text, "/home/marcos").unwrap();
        let forms: Vec<_> = p.rules().iter().map(Rule::kernel_form).collect();
        assert_eq!(forms[0], Some(KernelRule::Open { write: false, path: "/etc/shadow", prefix: false }));
        assert_eq!(forms[1], Some(KernelRule::Open { write: true, path: "/root/.ssh/", prefix: true }));
        assert_eq!(forms[2], None, "a glob inside the path stays reactive");
        assert_eq!(forms[3], Some(KernelRule::Connect { port: 25 }));
        assert_eq!(forms[4], None, "exec stays reactive");
        assert_eq!(forms[5], Some(KernelRule::Open { write: false, path: "/home/marcos/Documents/", prefix: true }));
        assert_eq!(forms[6], None, "the kernel keeps only 15 characters of a name");
        assert_eq!(forms[7], None);
    }

    #[test]
    fn a_kernel_prefix_means_the_same_as_the_glob() {
        // The kernel matches "starts with /root/.ssh/"; the glob /root/.ssh/** must agree.
        for (path, expected) in [("/root/.ssh/authorized_keys", true), ("/root/.ssh/a/b", true), ("/root/.ssh", false)]
        {
            assert_eq!(matches("/root/.ssh/**", path), expected, "{path}");
            assert_eq!(path.starts_with("/root/.ssh/"), expected, "{path}");
        }
    }

    #[test]
    fn glob_segments() {
        assert!(matches("/etc/*", "/etc/passwd"));
        assert!(!matches("/etc/*", "/etc/ssl/certs"));
        assert!(matches("/etc/**", "/etc/ssl/certs/x.pem"));
        assert!(matches("/home/**/.ssh/*", "/home/a/.ssh/id_rsa"));
        assert!(matches("/home/**/.ssh/*", "/home/a/b/.ssh/id_rsa"));
        assert!(matches("/tmp/??.sh", "/tmp/ab.sh"));
        assert!(!matches("/tmp/??.sh", "/tmp/a/.sh"));
        assert!(matches("**", "/anything/at/all"));
    }
}
