//! The boot test of D7 (docs/ampliacion.md): the PS/2 keyboard of the PC's i8042 controller (q35's,
//! QEMU's only keyboard in this boot), in the boot kernel/d7.sh makes (the boot file d7.boot). The
//! kernel starts the disk and the i8042 driver, and runs `linux-check teclas 1 17`, the same
//! program kernel/d7.sh's Linux runs, in the background: every line it writes goes to the serial
//! port as it comes, for kernel/d7.sh to send the keys when it says "D7 ready", and to compare
//! its lines with Linux's. Here: the driver, in ring 3; a ROGUE one, stopped at its `in`; the
//! keyboard it found; that the keys came. That a port not its own gives NO_RIGHT, the driver says
//! in its first line, and kernel/d7.sh looks for it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::input::BUS_I8042;
use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// The most the keys take, in seconds: kernel/d7.sh sends them in a minute at most.
const LIMIT: u64 = 600;
/// What Linux's atkbd calls a translated keyboard.
const NAME: &str = "AT Translated Set 2 keyboard";

fn now() -> u64 {
    crate::trap::TICKS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Whether this is the boot of kernel/d7.sh.
pub fn boot() -> bool {
    files::get("d7.boot").is_some()
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: D7: the PS/2 keyboard (docs/ampliacion.md, kernel/d7.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("D7", 1, "the driver, outside", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    // A driver that runs an `in` of its own port, first: ring 3 may not (a #GP, vector 13).
    let rogue = input::rogue_ps2().map(sched::wait).unwrap_or(None);
    let rogue_stopped = matches!(rogue, Some(Ending::Stopped { vector: 13, .. }));
    let started = input::start();
    let driver = input::ps2_driver();
    let mut waited = 0;
    let keyboard =
        |found: &[(usize, Vec<u8>)]| found.iter().find(|(_, n)| n.as_slice() == NAME.as_bytes()).map(|f| f.0);
    while keyboard(&input::devices_of(BUS_I8042)).is_none() && waited < 60 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let found = input::devices_of(BUS_I8042);
    let names: Vec<String> =
        found.iter().map(|(n, name)| format!("event{n} {}", core::str::from_utf8(name).unwrap_or("?"))).collect();
    kprintln!("HELIX-D7: {started:?}; the i8042 driver, task {driver}; input devices: {}", names.join(", "));
    let ring3 = driver != 0 && sched::in_ring3(driver);
    r.check(
        "D7",
        1,
        "the driver, outside",
        ring3 && rogue_stopped,
        format_args!(
            "the i8042 driver, a task of ring 3 ({}); one that ran an `in` of its port itself: {rogue:?} ({})",
            ok(ring3),
            ok(rogue_stopped)
        ),
    );
    let id = keyboard(&found).and_then(input::identity).map(|(i, _)| (i.bus, i.vendor, i.product, i.version));
    let right = id == Some((BUS_I8042, 1, 1, 0xab41));
    r.check(
        "D7",
        2,
        "its keyboard",
        right,
        format_args!(
            "after {} s: {} (\"{NAME}\", 0011:0001:0001:ab41: {}, {id:x?})",
            waited / SECOND,
            names.join(", "),
            ok(right)
        ),
    );

    // The reader, in the background; its lines to the serial port as they come.
    sh(&format!("/usr/bin/linux-check teclas 1 {BUS_I8042} > /tmp/d7.log 2>&1 &"));
    let mut said = String::new();
    let start = now();
    let mut told = start;
    loop {
        let more = sh(&format!("tail -c +{} /tmp/d7.log", said.len() + 1));
        // Not `text`, which trims the end: the last line would wait for the next one.
        let new = core::str::from_utf8(&more.stdout).unwrap_or("");
        if let Some(end) = new.rfind('\n') {
            for line in new[..end].lines() {
                kprintln!("{line}");
            }
            said.push_str(&new[..=end]);
        }
        if said.contains("D7 end") || said.contains("D7 timeout") || now() > start + LIMIT * SECOND {
            break;
        }
        if now() > told + 10 * SECOND {
            told = now();
            kprintln!("HELIX-D7: each device's events not read, and tasks waiting for them: {:?}", input::queued());
        }
        wait_ticks(SECOND / 4);
    }
    let lines = said.lines().filter(|l| l.starts_with("D7 ")).count();
    let keys = said.lines().filter(|l| l.starts_with("D7 a: 1 ") && l.ends_with(" 1")).count();
    let came = said.contains("D7 ready") && said.contains("D7 end") && keys > 0;
    r.check("D7", 3, "the keys came", came, format_args!(
        "linux-check teclas said {lines} lines, {keys} of them keys pressed, and ended at F12 ({}); kernel/d7.sh compares them with Linux's",
        ok(came)));
}
