//! The system's API and its MCP server (docs/ampliacion.md, A2 and M1). Both read the same
//! things and change the same few, with this library: what Hélix's kernel knows (/proc/helix),
//! the services (helix-launch), their logs, and proposals for a person to approve.
//!
//! Nothing here relaxes the system's security: the law, the immune system and the profiles are
//! only read, and a change to them is a proposal that waits for a person (R3: relaxing takes a
//! person). The sockets are a path's and 127.0.0.1's, never another address (R9: nothing goes
//! out).

pub mod http;
pub mod json;
pub mod system;

/// An error, as both say it: `{"error": why}`.
pub fn error_json(why: &str) -> String {
    json::obj([("error", json::s(why))]).text()
}
