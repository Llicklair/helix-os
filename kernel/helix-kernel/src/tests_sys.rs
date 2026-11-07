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

pub fn run(r: &mut Report) {
    if !crate::storage::started() {
        r.check("SYS", 1, "the kernel starts the service manager", false, format_args!("the disk did not start"));
        return;
    }
    crate::immune::stop(crate::sched::Personality::Linux);
    s1(r);
    system::stop();
}
