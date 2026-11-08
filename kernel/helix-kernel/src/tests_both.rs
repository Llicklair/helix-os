//! The boot of kernel/both.sh (docs/ampliacion.md, the second batch): one order, the same that
//! kernel/both.sh's Linux runs, given in the boot file both.boot. The kernel starts the disk and
//! runs it with BusyBox's sh; what it writes goes to the serial port as it is, for kernel/both.sh
//! to compare its lines with Linux's. Here: that it ran and ended well.

use alloc::string::String;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::sh;
use crate::{files, immune, storage};

/// Whether this is the boot of kernel/both.sh.
pub fn boot() -> bool {
    files::get("both.boot").is_some()
}

pub fn run(r: &mut Report) {
    let command =
        files::get("both.boot").map(|(b, _)| String::from_utf8_lossy(b).trim().into()).unwrap_or(String::new());
    kprintln!("HELIX-KERNEL: BOTH: `{command}` on Hélix and on Linux (kernel/both.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("BOTH", 1, "it ran", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let ran = sh(&command);
    for line in String::from_utf8_lossy(&ran.stdout).lines() {
        kprintln!("{line}");
    }
    for line in String::from_utf8_lossy(&ran.stderr).lines() {
        kprintln!("HELIX-BOTH: stderr: {line}");
    }
    let code = ran.code();
    r.check("BOTH", 1, "it ran", code == 0, format_args!("`{command}` ended with {code}"));
}
