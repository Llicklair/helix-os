//! The boot test of mejora 9 (docs/nucleo.md): services that start when called, as macOS's
//! launchd. In the normal boots, with the sealed disk: the kernel starts helix-launch, which
//! keeps the services of kernel/services.txt (/etc/helix/services), and BusyBox's sh is the
//! client with `linux-check pide`. Two whole rounds: the second, for health (L5 c).

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{heap, immune, memory, storage, task, tests9};

/// About a second, in timer ticks (linux.rs: 524 288 ns each).
const SECOND: u64 = 1_907;

const NAMES: [&str; 6] = [
    "on demand",
    "it leaves, and comes back when called",
    "always alive",
    "no storms",
    "no extra rights, and it stops whole",
    "measured",
];

/// One service in the manager's state (/tmp/servicios/estado).
#[derive(Clone, Default, Debug)]
struct Svc {
    running: bool,
    pid: Option<u64>,
    starts: u64,
    last: Option<i64>,
    /// When it last started, in ms since the manager did.
    since: Option<u64>,
}

/// The manager's state: its time in ms, and each service by name.
fn state() -> (u64, Vec<(String, Svc)>) {
    let ran = sh("cat /tmp/servicios/estado");
    let text = core::str::from_utf8(&ran.stdout).unwrap_or("");
    let mut lines = text.lines();
    let ms = lines.next().and_then(|l| l.split_whitespace().nth(1)).and_then(|n| n.parse().ok()).unwrap_or(0);
    let mut out = Vec::new();
    for l in lines {
        let w: Vec<&str> = l.split_whitespace().collect();
        if w.len() < 6 {
            continue;
        }
        out.push((
            String::from(w[0]),
            Svc {
                running: w[1] == "corre",
                pid: w[2].parse().ok(),
                starts: w[3].parse().unwrap_or(0),
                last: w[4].parse().ok(),
                since: w[5].parse().ok(),
            },
        ));
    }
    (ms, out)
}

fn svc(all: &[(String, Svc)], name: &str) -> Svc {
    all.iter().find(|(n, _)| n == name).map(|(_, s)| s.clone()).unwrap_or_default()
}

/// `linux-check pide SOCKET TEXT`: the answer, and what it took in cycles.
fn pide(socket: &str, text: &str) -> (String, u64) {
    let ran = sh(&alloc::format!("/usr/bin/linux-check pide {socket} {text}"));
    let out = String::from(core::str::from_utf8(&ran.stdout).unwrap_or("").trim_end());
    let cycles =
        out.rsplit_once(" (").and_then(|(_, c)| c.strip_suffix(" cycles)")).and_then(|c| c.parse().ok()).unwrap_or(0);
    let answer = out.rsplit_once(" (").map_or(out.clone(), |(a, _)| String::from(a));
    (answer, cycles)
}

/// The process number in an answer of `eco` ("eco PID ...").
fn pid_of(answer: &str) -> Option<u64> {
    answer.split_whitespace().nth(1)?.trim_end_matches(':').parse().ok()
}

/// What one whole round found: each criterion's verdict and what was said of it, and the
/// two measures (the first connection, and one with `eco` running, in cycles).
struct Round {
    verdicts: [(bool, String); 5],
    first: u64,
    warm: u64,
}

fn round() -> Option<Round> {
    sh("rm -rf /tmp/servicios");
    let manager =
        task::spawn_from_disk(b"/usr/bin/helix-launch", &[b"helix-launch"], &[b"HOME=/", b"PATH=/bin"], Vec::new())
            .ok()?;
    // Until the manager has written its state, with latido running.
    let mut waited = 0;
    while !svc(&state().1, "latido").running && waited < 10 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }

    // --- L1 on demand.
    let (_, before) = state();
    let socket = sh("test -S /tmp/servicios/eco.sock && echo socket").stdout == b"socket\n";
    let idle = !svc(&before, "eco").running && svc(&before, "eco").starts == 0;
    let (a, first) = pide("/tmp/servicios/eco.sock", "hola");
    let (b, warm) = pide("/tmp/servicios/eco.sock", "otra");
    let (pa, pb) = (pid_of(&a), pid_of(&b));
    let systemd = pa.is_some_and(|p| a.ends_with(&alloc::format!("socket: LISTEN_FDS=1, LISTEN_PID={p} (ok), fd 3")));
    let l1 = socket
        && idle
        && pa.is_some()
        && pa == pb
        && a.starts_with(&alloc::format!("eco {} hola;", pa.unwrap_or(0)))
        && systemd;
    let l1_said = alloc::format!(
        "before any connection, its socket there ({}) and `eco` not started ({}); the first: {a:?}; the second, while it runs: {b:?} ({})",
        ok(socket),
        ok(idle),
        ok(l1)
    );

    // --- L2 it leaves after 2 s with no connection, and comes back.
    wait_ticks(3 * SECOND);
    let (_, gone) = state();
    let left = !svc(&gone, "eco").running && svc(&gone, "eco").last == Some(0);
    let (c, _) = pide("/tmp/servicios/eco.sock", "vuelve");
    let pc = pid_of(&c);
    let l2 = left && pc.is_some() && pc != pa && c.starts_with(&alloc::format!("eco {} vuelve;", pc.unwrap_or(0)));
    let l2_said = alloc::format!(
        "3 s later, `eco` ended by itself with {:?} and waits ({}); the next connection: {c:?}, another process ({})",
        svc(&gone, "eco").last,
        ok(left),
        ok(l2)
    );

    // --- L3 always alive: killed twice in a row, started again, never twice within 1 s.
    let (_, s0) = state();
    let l0 = svc(&s0, "latido");
    let mut restarts = Vec::new();
    let mut fine = l0.running;
    for _ in 0..2 {
        let (_, now) = state();
        let Some(pid) = svc(&now, "latido").pid else {
            fine = false;
            break;
        };
        sh(&alloc::format!("kill -9 {pid}"));
        let mut waited = 0;
        let mut again = svc(&now, "latido");
        while (again.pid == Some(pid) || !again.running) && waited < 5 * SECOND {
            wait_ticks(SECOND / 20);
            waited += SECOND / 20;
            again = svc(&state().1, "latido");
        }
        restarts.push((pid, again.pid, again.since, again.last));
        fine &= again.running && again.pid != Some(pid) && again.last == Some(128 + 9);
    }
    let since: Vec<u64> = core::iter::once(l0.since).chain(restarts.iter().map(|r| r.2)).flatten().collect();
    let spaced = since.len() == 3 && since.windows(2).all(|w| w[1] >= w[0] + 1000);
    // The manager writes its state before the new process runs: a moment for its first line.
    wait_ticks(SECOND / 2);
    let log = sh("cat /tmp/servicios/latido.log");
    let last_pid = restarts.last().and_then(|r| r.1);
    let grows = last_pid.is_some_and(|p| {
        core::str::from_utf8(&log.stdout).unwrap_or("").lines().any(|l| l.starts_with(&alloc::format!("{p} ")))
    });
    let l3 = fine && spaced && grows;
    let l3_said = alloc::format!(
        "`latido` running from the start (process {:?}); killed twice: {restarts:?} (process, the new one, when it started, the code); its starts at {since:?} ms, each at least 1000 ms after the one before ({}); its file goes on with the new process ({})",
        l0.pid,
        ok(spaced),
        ok(grows)
    );

    // --- L4 no storms.
    let (ms, now) = state();
    let cae = svc(&now, "cae");
    let l4 = cae.starts >= 2 && cae.starts <= ms / 1000 + 1 && cae.last == Some(1);
    let l4_said = alloc::format!(
        "`cae`, after {ms} ms of the manager: {} starts (at most {}), its last code {:?}",
        cae.starts,
        ms / 1000 + 1,
        cae.last
    );

    // --- L5 (a) the law, for a service as for any program; (b) stopped whole.
    immune::set_law("linux-check cannot read /disk/etc/os-release").ok()?;
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let (m, _) = pide("/tmp/servicios/mira.sock", "mira");
    let told = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks;
    immune::set_law("").ok()?;
    let law_ok = m.contains("Permission denied") && told >= 1;
    sh(&alloc::format!("kill -TERM {manager}"));
    // Up to 5 s for it to end; then SIGKILL, so that a manager that does not stop fails the
    // round rather than hold the boot.
    let mut gone = sched::reap_full(manager);
    let mut waited = 0;
    while gone.is_none() && waited < 5 * SECOND {
        wait_ticks(SECOND / 20);
        waited += SECOND / 20;
        gone = sched::reap_full(manager);
    }
    if gone.is_none() {
        sh(&alloc::format!("kill -9 {manager}"));
        gone = sched::wait_full(manager);
    }
    let ended = gone.as_ref().map(|(e, _)| *e);
    let said = gone.and_then(|(_, o)| o).unwrap_or(crate::linux::Output { stdout: Vec::new(), stderr: Vec::new() });
    let clean = sh("ls /tmp/servicios").stdout;
    let no_sockets = !clean.windows(5).any(|w| w == b".sock");
    let (tasks, unreaped) = sched::linux_tasks();
    let stopped = matches!(ended, Some(Ending::Exited(0))) && no_sockets && tasks == 0 && unreaped == 0;
    let l5_said = alloc::format!(
        "(a) with \"linux-check cannot read /disk/etc/os-release\", `mira`: {m:?}, {told} block(s) told ({}); (b) after SIGTERM the manager ended {ended:?}, its sockets gone ({}), Linux tasks left {tasks} running and {unreaped} not reaped ({})",
        ok(law_ok),
        ok(no_sockets),
        ok(stopped)
    );
    sh("rm -rf /tmp/servicios");
    let verdicts = [(l1, l1_said), (l2, l2_said), (l3, l3_said), (l4, l4_said), (law_ok && stopped, l5_said)];
    // A round that failed: what the manager wrote, to see why.
    if verdicts.iter().any(|v| !v.0) {
        for (what, text) in [("out", &said.stdout), ("err", &said.stderr)] {
            for line in core::str::from_utf8(text).unwrap_or("(not UTF-8)").lines() {
                kprintln!("HELIX-KERNEL: m9: helix-launch std{what}: {line}");
            }
        }
    }
    Some(Round { verdicts, first, warm })
}

pub fn run(r: &mut Report) {
    if !storage::started() {
        for n in 1..=6 {
            r.check("M9", n, NAMES[n as usize - 1], false, format_args!("the disk did not start (N5)"));
        }
        return;
    }
    immune::stop(Personality::Linux);
    let Some(one) = round() else {
        for n in 1..=6 {
            r.check("M9", n, NAMES[n as usize - 1], false, format_args!("helix-launch did not start"));
        }
        return;
    };
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let layer_before = tests9::layer();
    // Of the second round, only its verdict and measures are kept, on the stack: what it said
    // is let go before the heap is measured, as the first's was taken before.
    let two = round().map(|t| (t.verdicts.iter().all(|v| v.0), t.first, t.warm));
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let layer_after = tests9::layer();
    let healthy = frames_after == frames_before && heap_after == heap_before && layer_after == layer_before;
    for (i, (fine, said)) in one.verdicts.iter().enumerate() {
        let n = i as u32 + 1;
        if n == 5 {
            let again = two.is_some_and(|t| t.0);
            r.check("M9", 5, NAMES[4], *fine && healthy && again, format_args!(
                "{said}; (c) a second whole round ({}): free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes, the file server's layer {layer_before:?} -> {layer_after:?} ({})",
                ok(again), ok(healthy)));
        } else {
            r.check("M9", n, NAMES[i], *fine, format_args!("{said}"));
        }
    }
    let second = two.map_or((0, 0), |t| (t.1, t.2));
    r.check("M9", 6, NAMES[5], one.first > 0 && one.warm > 0, format_args!(
        "in cycles, `linux-check pide` from connect to answer: the first connection, which starts `eco`, {} (the second round's: {}); one with `eco` running, {} ({}); Linux's side by kernel/run.sh, this emulated machine",
        one.first, second.0, one.warm, second.1));
}
