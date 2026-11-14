//! The system boot test (docs/ampliacion.md: S1, and later A1, A2 and M1): Hélix as a system,
//! not a test bench. The kernel starts the disk and then the system (system.rs): helix-launch,
//! with the services of /etc/helix/services and /etc/helix/services.d. BusyBox's sh is the one
//! who asks, as a person at a console would. A boot of development (ONLY=SYS): it never counts.

use alloc::string::String;

use crate::system;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Waits up to `seconds` until `script` says `yes`.
fn until(script: &str, seconds: u64) -> bool {
    let mut waited = 0;
    while waited < seconds * SECOND {
        if sh(script).stdout == b"yes\n" {
            return true;
        }
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    false
}

fn ctl(args: &str) -> (u64, String) {
    let ran = sh(&alloc::format!("/usr/bin/helix-launchctl {args}"));
    (ran.code(), String::from(text(&ran.stdout)))
}

/// S1: the manager, started by the kernel, and helix-launchctl.
fn s1(r: &mut Report) {
    let started = system::start();
    let up = started.is_ok() && until("test -S /tmp/helix/launch.sock && echo yes", 20);
    let (code, list) = ctl("list");
    let names: alloc::vec::Vec<&str> = list.lines().filter_map(|l| l.split_whitespace().next()).collect();
    let all = ["eco", "mira", "latido", "cae", "saludo"].iter().all(|n| names.contains(n));
    r.check(
        "SYS",
        1,
        "the kernel starts the service manager",
        up && code == 0 && all,
        format_args!(
            "system::start {started:?}; its control socket there ({}); `helix-launchctl list` (exit {code}): {:?} ({})",
            ok(up),
            list.replace('\n', "; "),
            ok(all)
        ),
    );

    // start, and the log of what it said.
    let (code, said) = ctl("start saludo");
    let logged = until("grep -q 'saludo: hola' /tmp/helix/log/saludo.log && echo yes", 10);
    let (_, status) = ctl("status saludo");
    let started_ok = code == 0 && said.starts_with("ok: saludo started") && logged && status.contains(" running ");
    r.check(
        "SYS",
        2,
        "start, and its log",
        started_ok,
        format_args!(
            "`start saludo` (exit {code}): {said:?}; its log has its line ({}); `status saludo`: {status:?}",
            ok(logged)
        ),
    );

    // stop holds a keep-alive one; start lets it go again.
    let (code, said) = ctl("stop latido");
    wait_ticks(2 * SECOND);
    let (_, held) = ctl("status latido");
    let (code2, again) = ctl("start latido");
    wait_ticks(SECOND / 2);
    let (_, back) = ctl("status latido");
    let (code3, none) = ctl("status nada");
    let stop_ok = code == 0
        && said.starts_with("ok: latido stopped")
        && held.contains(" stopped ")
        && code2 == 0
        && back.contains(" running ")
        && code3 == 1
        && none.starts_with("error:");
    r.check("SYS", 3, "stop and start", stop_ok, format_args!(
        "`stop latido` (exit {code}): {said:?}; 2 s later: {held:?}; `start latido` (exit {code2}): {again:?}; then {back:?}; `status nada` (exit {code3}): {none:?}"));

    // The kernel keeps the manager: killed, it is started again.
    let (before, starts) = system::manager();
    sh(&alloc::format!("kill -9 {before}"));
    let mut waited = 0;
    while system::manager().1 == starts && waited < 10 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let again =
        until("test -S /tmp/helix/launch.sock && /usr/bin/helix-launchctl status eco > /dev/null && echo yes", 10);
    let (after, starts_after) = system::manager();
    let kept = starts_after == starts + 1 && after != before && again;
    r.check("SYS", 4, "the kernel keeps the manager", kept, format_args!(
        "helix-launch {before} killed (SIGKILL): the kernel started it again as {after} (start {starts_after}), and it answers ({})",
        ok(again)));
}

/// A1: /proc/helix, read with BusyBox's cat, says what the kernel knows.
fn a1(r: &mut Report) {
    let (manager, _) = system::manager();
    let ls = sh("ls /proc/helix");
    let files = text(&ls.stdout).split_whitespace().count();
    let read = |f: &str| String::from(text(&sh(&alloc::format!("cat /proc/helix/{f}")).stdout));
    let (sys, tasks, disk, seal) = (read("system"), read("tasks"), read("disk"), read("seal"));
    let (profiles, law, immune, net) = (read("profiles"), read("law"), read("immune"), read("net"));
    let checks = [
        ("system", sys.contains(&alloc::format!("manager {manager}\n"))),
        ("tasks", tasks.lines().any(|l| l.starts_with(&alloc::format!("{manager} helix-launch linux user running ")))),
        ("disk", disk.contains("driver virtio-blk") || disk.contains("driver nvme") || disk.contains("driver ahci")),
        ("seal", seal.starts_with("sealed yes")),
        ("profiles", profiles.contains("profile /usr/bin/caja")),
        ("law", law.starts_with("blocks ")),
        ("immune", immune.starts_with("linux off")),
        // R1: the system starts the network with a card, off until the person turns it on.
        ("net", net.starts_with("started no") || net.contains("\non no\n")),
    ];
    let fine = files == 8 && checks.iter().all(|c| c.1);
    let said: alloc::vec::Vec<String> = checks.iter().map(|(f, good)| alloc::format!("{f} {}", ok(*good))).collect();
    r.check(
        "SYS",
        5,
        "/proc/helix",
        fine,
        format_args!(
            "`ls /proc/helix`: {files} files; {}; system: {:?}; disk: {:?}",
            said.join(", "),
            sys.replace('\n', "; "),
            disk.replace('\n', "; ")
        ),
    );
}

/// `wget` of BusyBox, to helix-api at 127.0.0.1:7070: the body, and the exit code.
fn api(args: &str) -> (u64, String) {
    let ran = sh(&alloc::format!("wget -q -O - {args} 2>&1"));
    (ran.code(), String::from(text(&ran.stdout)))
}

/// A2: helix-api, started by its first connection, in JSON.
fn a2(r: &mut Report) {
    let base = "http://127.0.0.1:7070";
    let (c1, system) = api(&alloc::format!("{base}/v1/system"));
    let (c2, tasks) = api(&alloc::format!("{base}/v1/tasks"));
    let (c3, services) = api(&alloc::format!("{base}/v1/services"));
    let (c4, started) = api(&alloc::format!("--post-data '' {base}/v1/services/saludo/start"));
    wait_ticks(SECOND / 2);
    let (c5, log) = api(&alloc::format!("{base}/v1/logs/saludo"));
    let (c6, missing) = api(&alloc::format!("{base}/v1/nada"));
    let reads = c1 == 0
        && system.starts_with('{')
        && system.contains("\"manager\":")
        && c2 == 0
        && tasks.starts_with('[')
        && tasks.contains("\"name\":\"helix-launch\"")
        && c3 == 0
        && services.contains("\"name\":\"eco\"")
        && services.contains("tcp:127.0.0.1:7070");
    let acts = c4 == 0 && (started.contains("saludo started") || started.contains("runs already"));
    let logs = c5 == 0 && log.contains("saludo: hola");
    let missing_ok = c6 != 0;
    r.check("SYS", 6, "helix-api", reads && acts && logs && missing_ok, format_args!(
        "/v1/system (exit {c1}): {}; /v1/tasks ({c2}) and /v1/services ({c3}) in JSON ({}); POST start saludo ({c4}): {started:?} ({}); /v1/logs/saludo ({c5}) ({}); /v1/nada: exit {c6}, {missing:?} ({})",
        &system[..system.len().min(160)], ok(reads), ok(acts), ok(logs), ok(missing_ok)));
}

/// M1: helix-mcp, by its standard input and output, and by HTTP; a proposal changes nothing.
fn m1(r: &mut Report) {
    let law_before = String::from(text(&sh("cat /proc/helix/law").stdout));
    let script = r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"prueba","version":"1"}}}' '{"jsonrpc":"2.0","method":"notifications/initialized"}' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_services","arguments":{}}}' '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"propose_change","arguments":{"kind":"law","text":"no process can read /disk/dir/a.txt","why":"una prueba"}}}' '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nada","arguments":{}}}' | /usr/bin/helix-mcp"#;
    let ran = sh(script);
    let out = String::from(text(&ran.stdout));
    let lines: alloc::vec::Vec<&str> = out.lines().collect();
    let line = |id: u32| lines.iter().find(|l| l.contains(&alloc::format!("\"id\":{id},"))).copied().unwrap_or("");
    let init = line(1).contains("\"protocolVersion\":\"2025-06-18\"") && line(1).contains("\"name\":\"helix-mcp\"");
    let tools = line(2).matches("\"inputSchema\"").count();
    let listed = line(3).contains("\\\"name\\\":\\\"eco\\\"") && line(3).contains("\"isError\":false");
    let proposed = line(4).contains("pending") && line(4).contains("\"isError\":false");
    let refused = line(5).contains("\"error\"") && line(5).contains("-32602");
    let law_after = String::from(text(&sh("cat /proc/helix/law").stdout));
    let unchanged = law_after == law_before;
    let http = sh(
        r#"wget -q -O - --post-data '{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"system_status","arguments":{}}}' http://127.0.0.1:7071/mcp 2>&1"#,
    );
    let http_ok =
        http.code() == 0 && text(&http.stdout).contains("\"id\":9") && text(&http.stdout).contains("uptime_ms");
    let fine = lines.len() == 5 && init && tools == 15 && listed && proposed && refused && unchanged && http_ok;
    r.check("SYS", 7, "helix-mcp", fine, format_args!(
        "by stdio: {} answers to 6 messages (the notification has none); initialize ({}), {tools} tools, list_services ({}), propose_change pending ({}), an unknown tool refused ({}); the law the same after the proposal ({}); by HTTP at 127.0.0.1:7071, system_status ({})",
        lines.len(), ok(init), ok(listed), ok(proposed), ok(refused), ok(unchanged), ok(http_ok)));
}

pub fn run(r: &mut Report) {
    if !crate::storage::started() {
        r.check("SYS", 1, "the kernel starts the service manager", false, format_args!("the disk did not start"));
        return;
    }
    crate::immune::stop(crate::sched::Personality::Linux);
    s1(r);
    a1(r);
    a2(r);
    m1(r);
    system::stop();
}
