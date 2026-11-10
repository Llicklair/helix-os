//! The boot test of E1 (docs/ampliacion.md): powering off and rebooting, in the boots
//! kernel/e1.sh makes (the boot file e1.boot says which: `poweroff` or `reboot`). The kernel
//! starts the disk and the system (helix-launch); `linux-check apaga` asks reboot(2) with and
//! without a terminal; then `helix-launchctl poweroff` (or `reboot`) stops every service and
//! the machine goes. kernel/e1.sh sees it go, by QEMU's exit and QMP's event. If it is still on
//! a minute later, the check fails.

use alloc::string::String;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, storage, system};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Whether this is a boot of kernel/e1.sh.
pub fn boot() -> bool {
    files::get("e1.boot").is_some()
}

pub fn run(r: &mut Report) {
    let order = files::get("e1.boot").map(|(b, _)| String::from_utf8_lossy(b).trim().into()).unwrap_or(String::new());
    let order = if order == "reboot" { "reboot" } else { "poweroff" };
    kprintln!("HELIX-KERNEL: E1: powering off and rebooting (docs/ampliacion.md, kernel/e1.sh): {order}");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("E1", 1, "who may", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let started = system::start();
    for _ in 0..120 {
        if String::from_utf8_lossy(&sh("test -S /tmp/helix/launch.sock && echo yes").stdout).contains("yes") {
            break;
        }
        wait_ticks(SECOND / 2);
    }
    let said = String::from_utf8_lossy(&sh("/usr/bin/linux-check apaga").stdout).into_owned();
    for line in said.lines() {
        kprintln!("HELIX-E1: {line}");
    }
    let who = said.contains("without a terminal, reboot(CAD_OFF): -1")
        && said.contains("leading a session with a terminal (true), reboot(CAD_OFF): 0")
        && said.contains("no magic numbers: -22");
    r.check("E1", 1, "who may", who, format_args!(
        "the system {started:?}; without a terminal EPERM, a session's leader with one 0, no magic numbers EINVAL ({})",
        ok(who)));

    kprintln!("HELIX-E1: helix-launchctl {order}");
    let asked = sh(&alloc::format!("/usr/bin/helix-launchctl {order}"));
    kprintln!("HELIX-E1: it said: {}", String::from_utf8_lossy(&asked.stdout).trim());
    wait_ticks(60 * SECOND);
    r.check(
        "E1",
        2,
        "the machine goes",
        false,
        format_args!("a minute after `helix-launchctl {order}`, it is still on"),
    );
}
