//! helix-mcp (docs/ampliacion.md, M1): Hélix's MCP server (Model Context Protocol, JSON-RPC 2.0),
//! for an AI agent to see the system, act on its services, and propose what only a person may
//! do. Two ways in:
//! - its standard input and output, one JSON-RPC message a line (MCP's stdio transport): for an
//!   agent that runs on Hélix and starts it;
//! - `--http`: a service of helix-launch, on demand, at /tmp/helix/mcp.sock and at
//!   127.0.0.1:7071, where each POST /mcp is one JSON-RPC message and its answer (MCP's
//!   Streamable HTTP, without streams: every answer is one JSON body).
//!
//! The tools read (the system, its tasks, services, logs, law, immune system, profiles, seal,
//! disk and network), act on services (start and stop), and propose: a change to the law or a
//! profile, isolating or releasing a task. A proposal changes nothing until a person approves
//! it (R3: relaxing takes a person). No tool relaxes anything.

use std::io::{BufRead, Write};

use helix_api::http::{self, Answer, Request};
use helix_api::json::{self, Value, n, obj, s};
use helix_api::system;

/// The protocol versions it speaks, the newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Hélix OS. Reading is free. Services may be started and stopped. \
Anything that would relax the system's security (the law, the immune system, a profile, a frozen task) \
can only be proposed with propose_change: a person approves it, never an agent.";

/// A tool: its name, what it does, and its arguments (name, what it is), all strings.
struct Tool {
    name: &'static str,
    description: &'static str,
    arguments: &'static [(&'static str, &'static str)],
    read_only: bool,
}

const TOOLS: [Tool; 15] = [
    Tool {
        name: "system_status",
        description: "The kernel's version, uptime, memory, tasks and service manager.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "list_tasks",
        description: "Every task: its number, name, personality (helix or linux), kind and state.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "list_services",
        description: "Every service helix-launch keeps: its state, process, starts, last code and how it starts.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "service_status",
        description: "One service's state.",
        arguments: &[("name", "The service's name.")],
        read_only: true,
    },
    Tool {
        name: "start_service",
        description: "Starts a service now (and again as before from then on).",
        arguments: &[("name", "The service's name.")],
        read_only: false,
    },
    Tool {
        name: "stop_service",
        description: "Stops a service (SIGTERM), and keeps it stopped until it is started.",
        arguments: &[("name", "The service's name.")],
        read_only: false,
    },
    Tool {
        name: "read_log",
        description: "The end (64 KiB) of what a service wrote.",
        arguments: &[("name", "The service's name.")],
        read_only: true,
    },
    Tool {
        name: "read_law",
        description: "The law's rules, and how many acts it has blocked.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "immune_status",
        description: "What the immune system does (off, learning or watching), and the tasks it took above normal.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "list_profiles",
        description: "The programs with a profile (what each may do), and how many acts profiles denied.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "seal_status",
        description: "Whether the system disk is sealed, its seal, and what did not match.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "disk_status",
        description: "The disk: its driver, size and restarts.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "net_status",
        description: "The network: whether it is up, its driver, its address.",
        arguments: &[],
        read_only: true,
    },
    Tool {
        name: "propose_change",
        description: "Proposes a change only a person may make: kind is law, profile, isolate, release or other. It waits for a person's approval and changes nothing by itself.",
        arguments: &[
            ("kind", "law, profile, isolate, release or other."),
            (
                "text",
                "For law, the whole new law; for isolate and release, the task's number; otherwise, what exactly.",
            ),
            ("why", "Why."),
        ],
        read_only: false,
    },
    Tool {
        name: "list_proposals",
        description: "Every proposal, and whether the person approved it at the person's console.",
        arguments: &[],
        read_only: true,
    },
];

fn tool_list() -> Value {
    let tools = TOOLS
        .iter()
        .map(|t| {
            let properties = Value::Object(
                t.arguments
                    .iter()
                    .map(|(a, d)| (a.to_string(), obj([("type", s("string")), ("description", s(*d))])))
                    .collect(),
            );
            let required = Value::Array(t.arguments.iter().map(|(a, _)| s(*a)).collect());
            obj([
                ("name", s(t.name)),
                ("description", s(t.description)),
                ("inputSchema", obj([("type", s("object")), ("properties", properties), ("required", required)])),
                (
                    "annotations",
                    obj([("readOnlyHint", Value::Bool(t.read_only)), ("destructiveHint", Value::Bool(false))]),
                ),
            ])
        })
        .collect();
    obj([("tools", Value::Array(tools))])
}

/// What a tool gave, as MCP says it: its text, and whether it is an error.
fn tool_result(r: Result<Value, String>) -> Value {
    let (text, error) = match r {
        Ok(v) => (v.text(), false),
        Err(why) => (why, true),
    };
    obj([
        ("content", Value::Array(vec![obj([("type", s("text")), ("text", s(text))])])),
        ("isError", Value::Bool(error)),
    ])
}

fn call(name: &str, args: &Value) -> Result<Value, String> {
    let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string).ok_or(format!("{name} needs `{k}`"));
    match name {
        "system_status" => system::kernel("system"),
        "list_tasks" => system::kernel("tasks"),
        "list_services" => system::services(),
        "service_status" => system::service_status(&arg("name")?),
        "start_service" => system::service_action("start", &arg("name")?).map(|said| obj([("ok", s(said))])),
        "stop_service" => system::service_action("stop", &arg("name")?).map(|said| obj([("ok", s(said))])),
        "read_log" => system::log(&arg("name")?),
        "read_law" => system::kernel("law"),
        "immune_status" => system::kernel("immune"),
        "list_profiles" => system::kernel("profiles"),
        "seal_status" => system::kernel("seal"),
        "disk_status" => system::kernel("disk"),
        "net_status" => system::kernel("net"),
        "propose_change" => system::propose(&arg("kind")?, &arg("text")?, &arg("why")?, "helix-mcp"),
        "list_proposals" => Ok(system::proposals()),
        _ => Err(format!("no tool {name}")),
    }
}

fn error(id: Value, code: i32, message: &str) -> Value {
    obj([("jsonrpc", s("2.0")), ("id", id), ("error", obj([("code", n(code)), ("message", s(message))]))])
}

/// One JSON-RPC message: its answer, or none for a notification.
fn answer(text: &str) -> Option<Value> {
    let m = match json::parse(text) {
        Ok(m) => m,
        Err(e) => return Some(error(Value::Null, -32700, &format!("not JSON: {e}"))),
    };
    let id = m.get("id").cloned();
    let Some(method) = m.get("method").and_then(Value::as_str) else {
        return id.map(|id| error(id, -32600, "a request names its method"));
    };
    let id = id?; // a notification (notifications/initialized, cancelled...): no answer
    let params = m.get("params").cloned().unwrap_or(Value::Object(Vec::new()));
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(VERSIONS[0]);
            let version = VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]);
            obj([
                ("protocolVersion", s(*version)),
                ("capabilities", obj([("tools", obj([("listChanged", Value::Bool(false))]))])),
                ("serverInfo", obj([("name", s("helix-mcp")), ("version", s(env!("CARGO_PKG_VERSION")))])),
                ("instructions", s(INSTRUCTIONS)),
            ])
        }
        "ping" => Value::Object(Vec::new()),
        "tools/list" => tool_list(),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "tools/call names its tool"));
            };
            if !TOOLS.iter().any(|t| t.name == name) {
                return Some(error(id, -32602, &format!("no tool {name}")));
            }
            let args = params.get("arguments").cloned().unwrap_or(Value::Object(Vec::new()));
            tool_result(call(name, &args))
        }
        _ => return Some(error(id, -32601, &format!("no method {method}"))),
    };
    Some(obj([("jsonrpc", s("2.0")), ("id", id), ("result", result)]))
}

fn handle_http(r: &Request) -> Answer {
    let path = r.path.split('?').next().unwrap_or("");
    if path != "/mcp" {
        return Answer::json(404, helix_api::error_json("MCP is at /mcp"));
    }
    if r.method != "POST" {
        return Answer::json(405, helix_api::error_json("POST a JSON-RPC message to /mcp"));
    }
    match answer(&String::from_utf8_lossy(&r.body)) {
        Some(v) => Answer::json(200, v.text()),
        None => Answer { status: 202, kind: "application/json", body: Vec::new() },
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--http") {
        if !http::serve("helix-mcp", handle_http) {
            std::process::exit(2);
        }
        return;
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(v) = answer(&line) {
            let _ = writeln!(out, "{}", v.text());
            let _ = out.flush();
        }
    }
}
