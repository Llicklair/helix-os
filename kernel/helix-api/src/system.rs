//! What the API and MCP say of the system, and the little they may change: the kernel's
//! /proc/helix (A1), the service manager's control socket (S1), the services' logs, and the
//! proposals that wait for a person (R3).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use crate::json::{self, Value, n, obj, s};

const PROC: &str = "/proc/helix";
const CONTROL: &str = "/tmp/helix/launch.sock";
const LOGS: &str = "/tmp/helix/log";
const PROPOSALS: &str = "/tmp/helix/proposals";
/// The most of a log that is given: its end.
const LOG_TAIL: usize = 64 << 10;

/// The things /proc/helix says, by the name of its file.
pub const KINDS: [&str; 8] = ["system", "tasks", "law", "immune", "profiles", "seal", "disk", "net"];

fn proc_file(name: &str) -> Result<String, String> {
    std::fs::read_to_string(format!("{PROC}/{name}")).map_err(|e| format!("{PROC}/{name}: {e}"))
}

/// /proc/helix/`name` as JSON: the tasks as a list, every other file as its pairs.
pub fn kernel(name: &str) -> Result<Value, String> {
    if !KINDS.contains(&name) {
        return Err(format!("no such thing: {name}"));
    }
    let text = proc_file(name)?;
    if name != "tasks" {
        return Ok(json::pairs(&text));
    }
    let tasks = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w.len() >= 6).then(|| {
                obj([
                    ("id", json::scalar(w[0])),
                    ("name", s(w[1])),
                    ("personality", s(w[2])),
                    ("kind", s(w[3])),
                    ("state", s(w[4])),
                    ("syscalls", json::scalar(w[5])),
                ])
            })
        })
        .collect();
    Ok(Value::Array(tasks))
}

/// One request to the service manager: its answer.
fn ask_manager(line: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(CONTROL).map_err(|e| format!("the service manager: {e}"))?;
    stream.write_all(format!("{line}\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(|e| e.to_string())?;
    Ok(answer)
}

/// A name of a service or a log: letters, digits, `-` and `_`.
fn good_name(name: &str) -> Result<&str, String> {
    let fine = !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if fine { Ok(name) } else { Err(format!("not a name of a service: {name:?}")) }
}

fn service(line: &str) -> Option<Value> {
    let w: Vec<&str> = line.split_whitespace().collect();
    (w.len() >= 6).then(|| {
        obj([
            ("name", s(w[0])),
            ("state", s(w[1])),
            ("pid", if w[2] == "-" { Value::Null } else { json::scalar(w[2]) }),
            ("starts", json::scalar(w[3])),
            ("last_code", if w[4] == "-" { Value::Null } else { json::scalar(w[4]) }),
            ("how", s(w[5..].join(" "))),
        ])
    })
}

/// Every service the manager keeps.
pub fn services() -> Result<Value, String> {
    let answer = ask_manager("list")?;
    Ok(Value::Array(answer.lines().filter_map(service).collect()))
}

pub fn service_status(name: &str) -> Result<Value, String> {
    let answer = ask_manager(&format!("status {}", good_name(name)?))?;
    if let Some(error) = answer.strip_prefix("error: ") {
        return Err(error.trim().to_string());
    }
    answer.lines().find_map(service).ok_or_else(|| String::from("the manager said nothing of it"))
}

/// `start` or `stop` a service: what the manager said.
pub fn service_action(verb: &str, name: &str) -> Result<String, String> {
    if verb != "start" && verb != "stop" {
        return Err(format!("not an action on a service: {verb}"));
    }
    let answer = ask_manager(&format!("{verb} {}", good_name(name)?))?;
    match answer.strip_prefix("error: ") {
        Some(error) => Err(error.trim().to_string()),
        None => Ok(answer.trim().trim_start_matches("ok: ").to_string()),
    }
}

/// The end of a service's log.
pub fn log(name: &str) -> Result<Value, String> {
    let path = format!("{LOGS}/{}.log", good_name(name)?);
    let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let tail = &bytes[bytes.len().saturating_sub(LOG_TAIL)..];
    Ok(obj([("name", s(name)), ("bytes", n(bytes.len() as f64)), ("log", s(String::from_utf8_lossy(tail)))]))
}

/// What a proposal may be about: what would relax the system's security, which only a person
/// may do (R3).
pub const PROPOSAL_KINDS: [&str; 5] = ["law", "profile", "isolate", "release", "other"];

/// Records a proposal, pending until a person approves it: its number.
pub fn propose(kind: &str, text: &str, why: &str, by: &str) -> Result<Value, String> {
    if !PROPOSAL_KINDS.contains(&kind) {
        return Err(format!("not a kind of proposal: {kind} (one of {})", PROPOSAL_KINDS.join(", ")));
    }
    if text.trim().is_empty() || text.len() > 4096 || why.len() > 4096 {
        return Err(String::from("a proposal says what (at most 4096 bytes) and why"));
    }
    let _ = std::fs::create_dir_all(PROPOSALS);
    let id = std::fs::read_dir(PROPOSALS).map(|d| d.count()).unwrap_or(0) + 1;
    let uptime =
        proc_file("system").ok().and_then(|t| json::pairs(&t).get("uptime_ms").cloned()).unwrap_or(Value::Null);
    let proposal = obj([
        ("id", n(id as f64)),
        ("kind", s(kind)),
        ("text", s(text)),
        ("why", s(why)),
        ("by", s(by)),
        ("uptime_ms", uptime),
        ("state", s("pending: a person has to approve it")),
    ]);
    let path = format!("{PROPOSALS}/{id:06}.json");
    std::fs::write(&path, proposal.text() + "\n").map_err(|e| format!("{path}: {e}"))?;
    Ok(proposal)
}

/// Every proposal, the oldest first.
pub fn proposals() -> Value {
    let mut files: Vec<_> =
        std::fs::read_dir(PROPOSALS).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.sort();
    Value::Array(
        files
            .iter()
            .filter_map(|f| std::fs::read_to_string(f).ok())
            .filter_map(|t| json::parse(t.trim()).ok())
            .collect(),
    )
}
