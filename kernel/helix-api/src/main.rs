//! helix-api (docs/ampliacion.md, A2): the system's local API, in HTTP and JSON. A service of
//! helix-launch, on demand, at /tmp/helix/api.sock and at 127.0.0.1:7070
//! (/etc/helix/services.d/sistema).
//!
//! ```text
//! GET  /v1/system /v1/tasks /v1/law /v1/immune /v1/profiles /v1/seal /v1/disk /v1/net
//! GET  /v1/services             GET /v1/services/NAME
//! POST /v1/services/NAME/start  POST /v1/services/NAME/stop
//! GET  /v1/logs/NAME
//! GET  /v1/proposals            POST /v1/proposals {"kind", "text", "why"}
//! ```

use helix_api::http::{self, Answer, Request};
use helix_api::json::{self, Value, obj, s};
use helix_api::{error_json, system};

fn ok(v: Value) -> Answer {
    Answer::json(200, v.text())
}

fn fail(status: u16, why: &str) -> Answer {
    Answer::json(status, error_json(why))
}

fn handle(r: &Request) -> Answer {
    let path = r.path.split('?').next().unwrap_or("");
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').skip(1).collect();
    let result = match (r.method.as_str(), parts.as_slice()) {
        ("GET", ["v1"]) => Ok(obj([
            ("api", s("helix-api")),
            ("version", s(env!("CARGO_PKG_VERSION"))),
            ("kernel", Value::Array(system::KINDS.iter().map(|k| s(format!("/v1/{k}"))).collect())),
            ("services", s("/v1/services")),
            ("logs", s("/v1/logs/NAME")),
            ("proposals", s("/v1/proposals")),
        ])),
        ("GET", ["v1", kind]) if system::KINDS.contains(kind) => system::kernel(kind),
        ("GET", ["v1", "services"]) => system::services(),
        ("GET", ["v1", "services", name]) => system::service_status(name),
        ("POST", ["v1", "services", name, verb @ ("start" | "stop")]) => {
            system::service_action(verb, name).map(|said| obj([("ok", s(said))]))
        }
        ("GET", ["v1", "logs", name]) => system::log(name),
        ("GET", ["v1", "proposals"]) => Ok(system::proposals()),
        ("POST", ["v1", "proposals"]) => {
            let body = String::from_utf8_lossy(&r.body);
            match json::parse(&body) {
                Ok(v) => {
                    let field = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    system::propose(&field("kind"), &field("text"), &field("why"), "helix-api")
                }
                Err(e) => return fail(400, &format!("the body is not JSON: {e}")),
            }
        }
        (_, ["v1", ..]) if !matches!(r.method.as_str(), "GET" | "POST") => return fail(405, "only GET and POST"),
        _ => return fail(404, "no such route (GET /v1 says them)"),
    };
    match result {
        Ok(v) => ok(v),
        Err(why) => fail(if why.starts_with("no such") { 404 } else { 500 }, &why),
    }
}

fn main() {
    if !http::serve("helix-api", handle) {
        std::process::exit(2);
    }
}
