//! `helix top`: a live view of a running `helix watch` in the terminal, from the files it
//! already writes (its status in the control folder, and the audit log). It only reads:
//! it changes nothing, and it opens no network connection (R9).

use std::path::Path;
use std::time::Duration;

use helix_audit::{Entry, verify};
use serde_json::Value;

use crate::auditlog::now_ms;

/// How many audit entries the view shows.
const LATEST: usize = 18;

/// A terminal colour (ANSI), or nothing when colours are off.
#[derive(Clone, Copy)]
enum Paint {
    Dim,
    Bold,
    Yellow,
    Magenta,
    Red,
    Green,
}

struct Frame {
    color: bool,
    width: usize,
    out: String,
}

impl Frame {
    fn paint(&self, p: Paint, text: &str) -> String {
        if !self.color {
            return text.to_string();
        }
        let code = match p {
            Paint::Dim => "2",
            Paint::Bold => "1",
            Paint::Yellow => "33",
            Paint::Magenta => "35",
            Paint::Red => "1;31",
            Paint::Green => "32",
        };
        format!("\x1b[{code}m{text}\x1b[0m")
    }

    /// A line cut to the width of the terminal (colours count as nothing).
    fn line(&mut self, plain: &str, painted: Option<String>) {
        let cut: String = plain.chars().take(self.width).collect();
        let shown = if cut.len() < plain.len() { cut } else { painted.unwrap_or(cut) };
        if self.color {
            self.out += "\x1b[K"; // clear the rest of the old line
        }
        self.out += &shown;
        self.out.push('\n');
    }
}

fn level_paint(level: &str) -> Paint {
    match level {
        "isolate" => Paint::Red,
        "limit" => Paint::Magenta,
        "watch" => Paint::Yellow,
        _ => Paint::Dim,
    }
}

fn ago(ms: u64, now: u64) -> String {
    let s = now.saturating_sub(ms) / 1000;
    match s {
        0..60 => format!("{s:>3} s"),
        60..3600 => format!("{:>3} m", s / 60),
        _ => format!("{:>3} h", s / 3600),
    }
}

/// Audit entries, read leniently: the watcher may be in the middle of writing the last one.
fn audit_entries(path: &Path) -> Vec<Entry> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// One entry as (what, level for its colour, text).
fn describe(e: &Entry) -> (String, &'static str, String) {
    if e.kind == "escalation" {
        if let Ok(d) = serde_json::from_str::<Value>(&e.detail) {
            let to = d["to"].as_str().unwrap_or("?");
            let level = match to {
                "isolate" => "isolate",
                "limit" => "limit",
                "watch" => "watch",
                _ => "log",
            };
            return (to.to_uppercase(), level, d["explanation"].as_str().unwrap_or("").to_string());
        }
    }
    let level = match e.kind.as_str() {
        "policy" if e.detail.contains("BLOCKED") => "isolate",
        "policy" | "measure" => "limit",
        "sensor" => "watch",
        _ => "log",
    };
    let what =
        if e.kind == "policy" && e.detail.contains("BLOCKED") { "BLOCKED".into() } else { e.kind.to_uppercase() };
    (what, level, e.detail.clone())
}

/// Renders one view of the watcher: `status` is its status.json, `entries` its audit log.
fn render(status: Option<&Value>, entries: &[Entry], now: u64, color: bool, width: usize) -> String {
    let mut f = Frame { color, width, out: String::new() };
    let title = "helix top · Hélix OS immune system, live (read-only)";
    let bold = f.paint(Paint::Bold, title);
    f.line(title, Some(bold));

    let Some(st) = status else {
        let msg = "  no status yet: is `helix watch --control DIR` running?";
        let red = f.paint(Paint::Red, msg);
        f.line(msg, Some(red));
        return f.out;
    };
    let age = now.saturating_sub(st["time_ms"].as_u64().unwrap_or(0));
    let c = &st["counters"];
    let n = |k: &str| c[k].as_u64().unwrap_or(0);
    let state = if age > 3000 {
        format!("NOT RUNNING (last status {} ago)", ago(now - age, now).trim())
    } else {
        "running".into()
    };
    let line = format!(
        "  watcher {state} · {} syscalls · {} kernel blocks · {} policy breaks · {} sensor warnings",
        n("syscalls"),
        n("policy_blocks"),
        n("policy_breaks"),
        n("sensor_warnings")
    );
    let painted = f.paint(if age > 3000 || n("sensor_warnings") > 0 { Paint::Red } else { Paint::Green }, &line);
    f.line(&line, Some(painted));
    let by_level: Vec<String> = ["log", "watch", "limit", "isolate"]
        .iter()
        .map(|l| format!("{l} {}", c["escalations"][l].as_u64().unwrap_or(0)))
        .collect();
    let chain = match verify(entries) {
        Ok(_) => format!("sound ({} entries)", entries.len()),
        Err(b) => format!("BROKEN at entry {}: {}", b.at, b.why),
    };
    f.line(&format!("  escalations: {} · audit chain {chain}", by_level.join(" · ")), None);
    f.line("", None);

    let head = "  ESCALATED NOW   pid      program           level";
    let dim = f.paint(Paint::Bold, head);
    f.line(head, Some(dim));
    let escalated = st["escalated"].as_array().cloned().unwrap_or_default();
    if escalated.is_empty() {
        f.line("                  (none: every watched process is normal)", None);
    }
    for e in &escalated {
        let (pid, program, level) =
            (e[0].as_u64().unwrap_or(0), e[1].as_str().unwrap_or("?"), e[2].as_str().unwrap_or("?"));
        let plain = format!("                  {pid:<8} {program:<17} {level}");
        let painted = format!("                  {pid:<8} {program:<17} {}", f.paint(level_paint(level), level));
        f.line(&plain, Some(painted));
    }
    f.line("", None);

    let head = "  LATEST DECISIONS (audit log, newest last)";
    let bold = f.paint(Paint::Bold, head);
    f.line(head, Some(bold));
    for e in entries.iter().skip(entries.len().saturating_sub(LATEST)) {
        let (what, level, text) = describe(e);
        let plain = format!("  {} ago  {what:<10} {text}", ago(e.time_ms, now));
        let painted =
            format!("  {} ago  {} {text}", ago(e.time_ms, now), f.paint(level_paint(level), &format!("{what:<10}")));
        f.line(&plain, Some(painted));
    }
    f.out
}

#[cfg(windows)]
fn enable_ansi() {
    // Windows consoles only interpret colour codes once asked to.
    type Handle = *mut core::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> Handle;
        fn GetConsoleMode(console: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: Handle, mode: u32) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    // SAFETY: plain Win32 calls on this process's own standard output handle.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(out, &mut mode) != 0 {
            SetConsoleMode(out, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
        }
    }
}

#[cfg(not(windows))]
fn enable_ansi() {}

/// Shows the view every `every` until interrupted, or once.
pub fn run(control: &Path, audit: &Path, once: bool, color: bool, width: usize, every: Duration) {
    if color {
        enable_ansi();
        print!("\x1b[2J");
    }
    loop {
        let status: Option<Value> =
            std::fs::read_to_string(control.join("status.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        let frame = render(status.as_ref(), &audit_entries(audit), now_ms(), color, width);
        if color {
            print!("\x1b[H{frame}\x1b[J");
        } else {
            print!("{frame}");
        }
        if once {
            return;
        }
        std::thread::sleep(every);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_audit::Chain;

    #[test]
    fn the_view_shows_levels_blocks_and_the_chain() {
        let mut chain = Chain::default();
        let mut entries = Vec::new();
        let detail = serde_json::json!({"pid": 7, "program": "bash", "from": "limit", "to": "isolate",
            "syscalls": 90, "explanation": "pid 7 (`bash`) limit → isolate: strays from self"})
        .to_string();
        entries.push(chain.append(1_000, "escalation", &detail));
        entries.push(chain.append(2_000, "policy", "`python3` tried to read /etc/shadow — BLOCKED in the kernel"));
        let status = serde_json::json!({"time_ms": 9_500, "counters": {"syscalls": 1234, "policy_blocks": 1,
            "policy_breaks": 0, "sensor_warnings": 0, "escalations": {"isolate": 1}},
            "escalated": [[7, "bash", "isolate"]]});
        let view = render(Some(&status), &entries, 10_000, false, 200);
        assert!(view.contains("watcher running · 1234 syscalls · 1 kernel blocks"), "{view}");
        assert!(view.contains("audit chain sound (2 entries)"), "{view}");
        assert!(view.contains("7        bash              isolate"), "{view}");
        assert!(view.contains("ISOLATE    pid 7 (`bash`) limit → isolate"), "{view}");
        assert!(view.contains("BLOCKED    `python3` tried to read /etc/shadow"), "{view}");
        entries[0].detail = "tampered".into();
        assert!(render(Some(&status), &entries, 10_000, false, 200).contains("audit chain BROKEN at entry 0"));
        let stale = render(Some(&status), &entries, 20_000, false, 200);
        assert!(stale.contains("NOT RUNNING"), "{stale}");
    }
}
