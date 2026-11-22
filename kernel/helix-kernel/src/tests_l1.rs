//! The boot test of L1 (docs/ampliacion.md): entering from the desktop, in the system boot
//! (startup.rs) kernel/l1.sh makes, with `system.boot`, the test file l1.boot, a data volume with
//! /home/ana, QEMU's virtio keyboard and its QMP, which plays the person (kernel/l1.py). The kernel
//! boots the system as a person's machine does; this test reads the logs (helix-session's, and
//! each session's own, /tmp/run-<uid>/session.log) and the processes, and says on the serial port
//! what the person is to do next ("HELIX-L1: <step>"), as R1's boots do.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::tests::Report;
use crate::tests_b1::{SESSIONS_LOG, kernel_text, out, processes_of, relay, until};
use crate::tests_m7::ok;
use crate::{files, startup};

const ANA: u32 = 1001;
const HELIX: u32 = 1000;
const ANA_LOG: &str = "/tmp/run-1001/session.log";
const HELIX_LOG: &str = "/tmp/run-1000/session.log";
/// How long the desktop may take to load, under QEMU with no KVM (N13).
const LOADS: u64 = 2400;

/// Whether this is the boot of kernel/l1.sh.
pub fn boot() -> bool {
    files::get("l1.boot").is_some()
}

/// Whether the log at `path` has `needle` at least `times` times; its new lines go to the serial
/// port meanwhile.
fn seen(path: &str, said: &mut usize, prefix: &str, needle: &str, times: usize) -> bool {
    relay(path, said, prefix).matches(needle).count() >= times
}

/// The programs of `uid`'s processes, for the serial port.
fn programs(uid: u32) -> String {
    let p: Vec<String> = processes_of(uid).iter().map(|(pid, exe)| format!("{pid} {exe}")).collect();
    if p.is_empty() { String::from("none") } else { p.join(", ") }
}

/// Whether `uid` has a process running `program` (its path ends so).
fn runs(uid: u32, program: &str) -> bool {
    processes_of(uid).iter().any(|(_, exe)| exe.ends_with(program))
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: L1: entering from the desktop (docs/ampliacion.md, kernel/l1.sh)");
    let up = startup::bring_up();
    let (mut s, mut a, mut h) = (0, 0, 0);
    let sessions = |s: &mut usize, needle: &str, times: usize, secs: u64| {
        until(secs, || seen(SESSIONS_LOG, s, "HELIX-L1: sesiones: ", needle, times))
    };

    // L1.1: the people.
    let shown = up && sessions(&mut s, "greeter shown", 1, LOADS);
    // The greeter's page asks for the people once it is shown: their line comes a moment after.
    until(60, || kernel_text(SESSIONS_LOG).contains("greeter: people"));
    let log = kernel_text(SESSIONS_LOG);
    let people = log.lines().rev().find(|l| l.contains("greeter: people")).unwrap_or("").to_string();
    let both = people.contains("helix (Hélix)") && people.contains("ana (Ana)") && !people.contains("helix-system");
    r.check("L1", 1, "the people", shown && both, format_args!(
        "the system up ({}), the greeter shown ({}); {people:?}: helix and ana with their names, and not the system's account ({})",
        ok(up), ok(shown), ok(both)));
    if !shown {
        return;
    }

    // L1.2: a wrong password.
    kprintln!("HELIX-L1: wrong");
    let answered = sessions(&mut s, "login ana: wrong", 1, 120);
    let log = kernel_text(SESSIONS_LOG);
    let line = log.lines().find(|l| l.contains("login ana: wrong")).unwrap_or("");
    let ms: u64 = line.split(" in ").nth(1).and_then(|t| t.split(' ').next()?.parse().ok()).unwrap_or(0);
    let nothing = processes_of(ANA).is_empty() && !log.contains("session ana started");
    r.check(
        "L1",
        2,
        "a wrong password",
        answered && ms >= 2000 && nothing,
        format_args!(
            "{line:?}: wrong ({}), after {ms} ms ({}); no process of ana's, and no session ({})",
            ok(answered),
            ok(ms >= 2000),
            ok(nothing)
        ),
    );

    // L1.3: ana enters.
    kprintln!("HELIX-L1: right");
    let started = sessions(&mut s, "session ana started", 1, 300);
    let loaded =
        started && until(LOADS, || seen(ANA_LOG, &mut a, "HELIX-L1: ana: ", "shell loaded: http://127.0.0.1:8090/", 1));
    // Z1.2 (docs/ampliacion.md): from «shell loaded» to the assistant's GET /setup, by the kernel's
    // clock, each seen within half a second.
    let loaded_ms = crate::wakes::ms();
    let hers = runs(ANA, "python3.12") && runs(ANA, "helix-kiosk");
    let none_else =
        !processes_of(HELIX).iter().any(|(_, exe)| exe.ends_with("helix-kiosk") || exe.ends_with("python3.12"));
    kprintln!("HELIX-L1: ana's processes: {}", programs(ANA));
    let asked = loaded && until(LOADS, || seen(ANA_LOG, &mut a, "HELIX-L1: ana: ", "GET /setup ", 1));
    if asked {
        kprintln!(
            "HELIX-L1: Z1.2: {} ms from «shell loaded» to GET /setup (at most 60000)",
            crate::wakes::ms() - loaded_ms
        );
    }
    // It is drawn a moment after it was asked for.
    until(20, || false);
    kprintln!("HELIX-L1: the assistant asked for (ok: {asked})");
    kprintln!("HELIX-L1: desktop");
    let settings = "/home/ana/.config/helix-desktop/setup.local.json";
    let kept = loaded && until(300, || !kernel_text(settings).is_empty());
    let listing =
        out("/usr/bin/linux-check entra ana puerta-ana /usr/bin/busybox ls -ln /home/ana/.config/helix-desktop");
    // linux-check prints what the program said as a Rust string ({:?}): its lines are joined by
    // «\n», two characters.
    let lines: Vec<&str> = listing.split("\\n").flat_map(str::lines).collect();
    for line in &lines {
        kprintln!("HELIX-L1: {line}");
    }
    let theirs = lines.iter().any(|l| l.contains("setup.local.json") && l.split_whitespace().nth(2) == Some("1001"));
    r.check("L1", 3, "ana enters", started && loaded && hers && none_else && kept && theirs, format_args!(
        "her session started ({}) and her desktop loaded ({}); serve.py and helix-kiosk are uid 1001 ({}), none of them helix's ({}); her settings in {settings} ({}), hers ({})",
        ok(started), ok(loaded), ok(hers), ok(none_else), ok(kept), ok(theirs)));

    // L1.4: locking, with her account's password and no other. How many times her page had loaded
    // before (for L1.5).
    let loads_before = kernel_text(ANA_LOG).matches("shell loaded: ").count();
    kprintln!("HELIX-L1: lock");
    let locked = until(300, || seen(ANA_LOG, &mut a, "HELIX-L1: ana: ", "session: locked", 1));
    let refused = locked && until(300, || seen(ANA_LOG, &mut a, "HELIX-L1: ana: ", "session: unlock refused", 1));
    let unlocked = refused && until(300, || seen(ANA_LOG, &mut a, "HELIX-L1: ana: ", "session: unlocked", 1));
    let still_hers = runs(ANA, "python3.12") && !runs(HELIX, "python3.12");
    r.check(
        "L1",
        4,
        "locking",
        locked && refused && unlocked && still_hers,
        format_args!(
            "locked ({}); helix's password refused ({}); hers unlocked it ({}); serve.py still hers ({})",
            ok(locked),
            ok(refused),
            ok(unlocked),
            ok(still_hers)
        ),
    );

    // L1.5: logging out, and helix after her. Once unlocked, her page loads again (ui/session.js):
    // the person waits for her desktop to be back, and a moment more. In the final pass of
    // 2026-11-21 Super came while it was still loading. Back is: the page loaded, and then
    // helix-kiosk said its immune widget shows something (empty, " | ", until shell.js has drawn
    // the desktop; the kiosk says it every 15 s). Not serve.py's requests: it logs only its first
    // 80 and the slow ones (the second pass of 2026-11-21 waited for a GET /apps that was never
    // logged, and her screen locked itself, idle, meanwhile).
    let back = unlocked
        && until(LOADS, || seen(ANA_LOG, &mut a, "HELIX-L1: ana: ", "shell loaded: ", loads_before + 1))
        && until(LOADS, || {
            let text = relay(ANA_LOG, &mut a, "HELIX-L1: ana: ");
            let after = text.rsplit("shell loaded: ").next().unwrap_or("");
            after.lines().any(|l| l.split_once("shows: ").map_or(false, |(_, said)| said.trim() != "|"))
        });
    until(20, || false);
    kprintln!("HELIX-L1: her desktop back after unlocking (ok: {back})");
    kprintln!("HELIX-L1: logout");
    let ended = sessions(&mut s, "session ana ended", 1, 300);
    let gone = until(30, || processes_of(ANA).is_empty());
    kprintln!("HELIX-L1: ana's processes now: {}", programs(ANA));
    let again = ended && sessions(&mut s, "greeter shown", 2, LOADS);
    kprintln!("HELIX-L1: helix");
    let entered = again && sessions(&mut s, "session helix started", 1, 300);
    let his = entered
        && until(LOADS, || runs(HELIX, "python3.12") && seen(HELIX_LOG, &mut h, "HELIX-L1: helix: ", "Hélix shell", 1));
    let tried = out("/usr/bin/linux-check entra helix puerta-helix /usr/bin/busybox ls /home/ana");
    for line in tried.lines() {
        kprintln!("HELIX-L1: {line}");
    }
    let denied = tried.contains("Permission denied") && tried.contains("U1 entra helix: done");
    r.check("L1", 5, "logging out", ended && gone && again && entered && his && denied, format_args!(
        "her session ended ({}), no process of hers left ({}), the greeter again ({}); helix entered ({}) and his serve.py is his ({}); helix may not read /home/ana ({})",
        ok(ended), ok(gone), ok(again), ok(entered), ok(his), ok(denied)));
    kprintln!("HELIX-L1: done");
}
