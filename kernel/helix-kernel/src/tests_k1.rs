//! The boot test of K1 (docs/ampliacion.md): helix-term, in the boot kernel/k1.sh makes (the
//! boot file k1.boot), with QEMU's virtio keyboard, the screen and its QMP, which plays the
//! person. The kernel starts the disk, the keyboard and the system (helix-launch, which keeps
//! helix-term alive); once helix-term says it is ready, the boot says "HELIX-K1: ready", and
//! kernel/k1.py types on it and reads the screen. Here: helix-term runs, and its shell leads a
//! session with the terminal as its own; after the person's `exit`, another shell does.

use alloc::string::String;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, sched, storage, system, tty};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Whether this is the boot of kernel/k1.sh.
pub fn boot() -> bool {
    files::get("k1.boot").is_some()
}

fn log() -> String {
    String::from_utf8_lossy(&sh("cat /tmp/helix/log/consola.log").stdout).into_owned()
}

/// The number after `after` in the last line of the log that has it.
fn number_after(log: &str, after: &str) -> u64 {
    log.lines()
        .rev()
        .find_map(|l| l.split(after).nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()))
        .unwrap_or(0)
}

/// Whether process `pid` leads its session, with a terminal of control.
fn leads(pid: u64) -> bool {
    pid != 0 && sched::linux_of(pid).is_some_and(|t| t.pid == pid && t.sid == pid) && tty::has_control(pid)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: K1: helix-term, a terminal on the screen (docs/ampliacion.md, kernel/k1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("K1", 1, "a terminal on the screen", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let keyboards = input::start();
    let mut waited = 0;
    while !input::exists(0) && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let started = system::start();
    let mut said = String::new();
    for _ in 0..360 {
        said = log();
        if said.contains("helix-term: ready") {
            break;
        }
        wait_ticks(SECOND / 2);
    }
    for line in said.lines() {
        kprintln!("HELIX-K1: consola: {line}");
    }
    let shell = number_after(&said, "the shell is process ");
    let ready = said.contains("helix-term: ready") && leads(shell);
    r.check("K1", 1, "a terminal on the screen", ready, format_args!(
        "input {keyboards:?}, the system {started:?}; helix-term ready, and its shell, process {shell}, leads its session with the terminal as its own ({})",
        ok(ready)));

    // The person types (kernel/k1.py), and says it is done with /tmp/k1.done.
    kprintln!("HELIX-K1: ready");
    let mut done = false;
    for _ in 0..1200 {
        if String::from_utf8_lossy(&sh("test -f /tmp/k1.done && echo yes").stdout).contains("yes") {
            done = true;
            break;
        }
        wait_ticks(SECOND / 2);
    }
    let said = log();
    for line in said.lines().skip(1) {
        kprintln!("HELIX-K1: consola: {line}");
    }
    let again = number_after(&said, "the new one is process ");
    let another = done && again != 0 && again != shell && leads(again);
    r.check("K1", 2, "another shell after exit", another, format_args!(
        "the person ended ({}); after its exit, the shell is process {again}, which leads its session with the terminal ({})",
        ok(done), ok(another)));
}
