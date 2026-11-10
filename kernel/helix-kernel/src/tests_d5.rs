//! The boot test of D5 (docs/ampliacion.md): USB, an xHCI controller with QEMU's keyboard, mouse
//! and tablet, in the boot kernel/d5.sh makes (the boot file d5.boot). The kernel starts the
//! disk and the xHCI driver, and runs `linux-check teclas`, the same program kernel/d5.sh's Linux
//! runs, in the background: every line it writes goes to the serial port as it comes (this
//! test reads its file as it grows), for kernel/d5.sh to send the input when it says "D5 ready",
//! and to compare its lines with Linux's. Here: the driver, in ring 3; a ROGUE one, stopped; the
//! devices it found; that the input came, and the keyboard plugged in and out.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// The most the input takes, in seconds: kernel/d5.sh sends it in a few minutes at most.
const LIMIT: u64 = 600;

fn now() -> u64 {
    crate::trap::TICKS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Whether this is the boot of kernel/d5.sh.
pub fn boot() -> bool {
    files::get("d5.boot").is_some()
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: D5: USB, keyboard and mouse (docs/ampliacion.md, kernel/d5.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("D5", 1, "the driver, outside", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    // A driver that touches the byte after its controller's registers, first.
    let rogue = input::rogue_usb().map(sched::wait).unwrap_or(None);
    let rogue_stopped = matches!(rogue, Some(Ending::Stopped { vector: 14, .. }));
    let started = input::start();
    let drivers = input::usb_drivers();
    let mut waited = 0;
    while input::usb_devices().len() < 3 && waited < 60 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let found = input::usb_devices();
    let names: Vec<String> =
        found.iter().map(|(n, name)| format!("event{n} {}", core::str::from_utf8(name).unwrap_or("?"))).collect();
    kprintln!("HELIX-D5: {started:?}; the xHCI driver(s), tasks {drivers:?}; USB devices: {}", names.join(", "));
    let ring3 = drivers.len() == 1 && drivers.iter().all(|&d| sched::in_ring3(d));
    r.check("D5", 1, "the driver, outside", ring3 && rogue_stopped, format_args!(
        "an xHCI driver, a task of ring 3 ({}); one that touched the byte after its controller's registers: {rogue:?} ({})",
        ok(ring3), ok(rogue_stopped)));
    let all3 = ["Keyboard", "Mouse", "Tablet"]
        .iter()
        .all(|k| found.iter().any(|(_, n)| core::str::from_utf8(n).is_ok_and(|n| n.contains(k))));
    r.check(
        "D5",
        2,
        "its devices",
        all3,
        format_args!(
            "{} USB device(s) after {} s: {} (a keyboard, a mouse and a tablet: {})",
            found.len(),
            waited / SECOND,
            names.join(", "),
            ok(all3)
        ),
    );

    // The reader, in the background; its lines to the serial port as they come.
    sh("/usr/bin/linux-check teclas 3 > /tmp/d5.log 2>&1 &");
    let mut said = String::new();
    let start = now();
    let mut told = start;
    loop {
        let more = sh(&format!("tail -c +{} /tmp/d5.log", said.len() + 1));
        // Not `text`, which trims the end: the last line would wait for the next one.
        let new = core::str::from_utf8(&more.stdout).unwrap_or("");
        if let Some(end) = new.rfind('\n') {
            for line in new[..end].lines() {
                kprintln!("{line}");
            }
            said.push_str(&new[..=end]);
        }
        if said.contains("D5 end") || said.contains("D5 timeout") || now() > start + LIMIT * SECOND {
            break;
        }
        if now() > told + 10 * SECOND {
            told = now();
            kprintln!("HELIX-D5: each device's events not read, and tasks waiting for them: {:?}", input::queued());
        }
        wait_ticks(SECOND / 4);
    }
    let lines = said.lines().filter(|l| l.starts_with("D5 ")).count();
    let keys = said.lines().filter(|l| l.contains(": 1 ")).count();
    let came = said.contains("D5 ready") && said.contains("D5 end") && keys > 0;
    r.check("D5", 3, "the input came", came, format_args!(
        "linux-check teclas said {lines} lines, {keys} of them keys or buttons, and ended at F12 ({}); kernel/d5.sh compares them with Linux's",
        ok(came)));
    let plugged = said.contains("D5 device d: ") && said.contains("D5 gone d");
    r.check(
        "D5",
        4,
        "plugged in and out",
        plugged,
        format_args!("a second keyboard, plugged in while it ran, appeared as device d and went ({})", ok(plugged)),
    );
}
