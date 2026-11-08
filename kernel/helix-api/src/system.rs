//! What the API and MCP say of the system, and the little they may change: the kernel's
//! /proc/helix (A1), the service manager's control socket (S1), the services' logs, and the
//! proposals that wait for a person (R3).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use crate::json::{self, Value, n, obj, s};

const PROC: &str = "/proc/helix";
const CONTROL: &str = "/tmp/helix/launch.sock";
const LOGS: &str = "/tmp/helix/log";
const PROPOSALS: &str = "/dev/helix/proposals";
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
/// may do (R3), and notes.
pub const PROPOSAL_KINDS: [&str; 5] = ["law", "profile", "isolate", "release", "other"];

/// Makes a proposal to the kernel (/dev/helix/proposals, ampliacion.md P1), pending until a
/// person approves it at the person's console: what the kernel kept of it. For `law`, `text` is
/// the whole new law; for `isolate` and `release`, the task's number. Who proposed is the
/// kernel's to say (this program), whatever `_by` says.
pub fn propose(kind: &str, text: &str, why: &str, _by: &str) -> Result<Value, String> {
    if !PROPOSAL_KINDS.contains(&kind) {
        return Err(format!("not a kind of proposal: {kind} (one of {})", PROPOSAL_KINDS.join(", ")));
    }
    let why = why.replace('\n', " ");
    if why.trim().is_empty() {
        return Err(String::from("a proposal says why"));
    }
    let body = match kind {
        "isolate" | "release" => format!("{kind} {}\n{why}\n", text.trim()),
        _ => format!("{kind}\n{why}\n{text}"),
    };
    let mut f =
        std::fs::OpenOptions::new().read(true).write(true).open(PROPOSALS).map_err(|e| format!("{PROPOSALS}: {e}"))?;
    f.write_all(body.as_bytes()).map_err(|e| format!("the kernel did not take it: {e}"))?;
    let mut kept = String::new();
    f.read_to_string(&mut kept).map_err(|e| format!("{PROPOSALS}: {e}"))?;
    read_proposals(&kept).into_iter().next().ok_or_else(|| String::from("the kernel said nothing of it"))
}

/// Every proposal, the oldest first, as the kernel keeps them.
pub fn proposals() -> Value {
    Value::Array(std::fs::read_to_string(PROPOSALS).map(|t| read_proposals(&t)).unwrap_or_default())
}

/// The kernel's proposals ("proposal ID KIND [TARGET] STATE", "by", "why", "text"..., "decided",
/// "end"), as JSON.
fn read_proposals(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut fields: Vec<(String, Value)> = Vec::new();
    let mut body: Vec<&str> = Vec::new();
    for line in text.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "proposal" => {
                let mut w = rest.splitn(3, ' ');
                let id = w.next().and_then(|i| i.parse::<f64>().ok()).unwrap_or(0.0);
                let kind = w.next().unwrap_or("");
                let mut more = w.next().unwrap_or("");
                fields = vec![(String::from("id"), n(id)), (String::from("kind"), s(kind))];
                if matches!(kind, "isolate" | "release")
                    && let Some((target, state)) = more.split_once(' ')
                {
                    fields.push((String::from("target"), n(target.parse::<f64>().unwrap_or(0.0))));
                    more = state;
                }
                fields.push((String::from("state"), s(more)));
                body.clear();
            }
            "by" => {
                let (program, pid) = rest.rsplit_once(' ').unwrap_or((rest, "0"));
                fields.push((String::from("by"), s(program)));
                fields.push((String::from("process"), n(pid.parse::<f64>().unwrap_or(0.0))));
            }
            "why" => fields.push((String::from("why"), s(rest))),
            "text" => body.push(rest),
            "decided" => {
                let ms = rest.split(' ').next().and_then(|m| m.parse::<f64>().ok()).unwrap_or(0.0);
                fields.push((String::from("decided_ms"), n(ms)));
            }
            "end" => {
                fields.push((String::from("text"), s(body.join("\n"))));
                out.push(Value::Object(std::mem::take(&mut fields)));
            }
            _ => {}
        }
    }
    out
}
