//! The boot test of hito N13 (docs/nucleo.md): Hélix's desktop, ui/ and its server in Ubuntu's
//! WebKit and Python on helix-display, in the boot kernel/n13.sh makes (the boot file n13.boot).
//! The steps are /usr/share/helix/n13-steps.sh, the same kernel/n13.sh's Linux runs: every line
//! they print goes to the serial port as it is, and kernel/n13.sh compares those that start with
//! "N13 " with Linux's, and the screenshots it takes when this says "N13 shot N" (E1, E2, E5).
//! Here: E4, what the kernel refused while the desktop ran (nothing writable and executable at
//! once, no code that is not of a file of the sealed disk), and the probe; E5, the kiosk loaded
//! the desktop again; and what the steps say of themselves.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, input, linux, memory, screen, storage};

const NAMES: [&str; 8] = [
    "the desktop, the same",
    "used the same",
    "Ubuntu's programs, untouched",
    "Hélix's rules, no exceptions",
    "isolated",
    "the machine's time",
    "the rest, the same",
    "measured",
];

/// Whether this is the boot of kernel/n13.sh.
pub fn boot() -> bool {
    files::get("n13.boot").is_some()
}

/// One step of n13-steps.sh: what it printed, a line each, to the serial port too.
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/n13-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-N13: {name}: {line}");
    }
    (out, ran.code() as i64)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: N13: Hélix's desktop on its own kernel (hito N13, kernel/n13.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        for n in [4, 5] {
            r.check("N13", n, NAMES[n as usize - 1], false, format_args!("the disk did not start: {why}"));
        }
        return;
    }
    // The driver's self-test reads the whole disk first.
    for _ in 0..24_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let devices = input::start().unwrap_or(0);
    let (w, h) = screen::framebuffer().map_or((0, 0), |fb| (fb.width, fb.height));
    let (free, total) = memory::frame_counts();
    kprintln!("HELIX-N13: the framebuffer {w}x{h}; {devices} virtio-input device(s); frames free {free} of {total}");
    let refused_before = linux::refused();
    let mut said = Vec::new();
    let mut codes = Vec::new();
    for (shot, name) in [(Some(1), "start"), (Some(2), "kill"), (Some(3), "input"), (None, "end")] {
        let (out, code) = step(name);
        said.push(out);
        codes.push(code);
        if code != 0 {
            kprintln!("HELIX-N13: the step {name} ended with {code}: the steps after it do not run");
            break;
        }
        if let Some(n) = shot {
            kprintln!("N13 shot {n}");
        }
    }
    let refused = linux::refused().since(&refused_before);
    let has = |s: &str| said.iter().any(|t| t.contains(s));
    let steps_ok = codes.len() == 4 && codes.iter().all(|&c| c == 0);
    let probe = has("refused by the page's CSP") && has("refused to leave the machine");
    r.check("N13", 4, NAMES[3], refused.none() && probe && steps_ok, format_args!(
        "while the desktop ran, the kernel refused {} writable and executable page(s) and {} executable mapping(s) not of a file of the sealed disk (none: {}); the page did not leave the machine, by its CSP and by the kiosk ({}); the steps ended well ({})",
        refused.writable_executable, refused.unsealed_code, ok(refused.none()), ok(probe), ok(steps_ok)));
    // linux-check says the name as comm keeps it: its first 15 bytes, as on Linux.
    let again = has("the web process ended") && has("kill-named WebKitWebProces: 1 killed");
    r.check("N13", 5, NAMES[4], again && steps_ok, format_args!(
        "the web process killed (SIGKILL), the kiosk loaded the desktop again and it settled ({}); kernel/n13.sh compares the screenshot with E1's",
        ok(again)));
}
