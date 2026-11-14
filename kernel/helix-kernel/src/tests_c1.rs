//! The boot test of C1 (docs/ampliacion.md): windows of programs. helix-display with N13's
//! desktop, and two programs of Ubuntu (wev and weston-simple-touch) opened by serve.py, in the
//! boot kernel/c1.sh makes (the boot file c1.boot), with QEMU's virtio keyboard and tablet. The
//! steps are /usr/share/helix/c1-steps.sh, the same kernel/c1.sh's Linux runs: every line they
//! print goes to the serial port as it is, and kernel/c1.sh compares those that start with "C1 "
//! with Linux's, and the screenshots it takes when this says "C1 shot N", after it sent the
//! input of each step (C1.1 to C1.3). Here: the steps ran, the two programs were opened and
//! went on the screen, the window manager asked one to close, and serve.py listed them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, input, screen, storage};

const NAMES: [&str; 3] = ["two programs, two windows", "moved, focused and closed", "the taskbar lists them"];

/// Whether this is the boot of kernel/c1.sh.
pub fn boot() -> bool {
    files::get("c1.boot").is_some()
}

/// One step of c1-steps.sh: what it printed, a line each, to the serial port too.
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/c1-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-C1: {name}: {line}");
    }
    (out, ran.code() as i64)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: C1: windows of programs (docs/ampliacion.md, kernel/c1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        for n in 1..=3 {
            r.check("C1", n, NAMES[n as usize - 1], false, format_args!("the disk did not start: {why}"));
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
    kprintln!("HELIX-C1: the framebuffer {w}x{h}; {devices} virtio-input device(s)");
    let mut said = Vec::new();
    let mut codes = Vec::new();
    for (shot, name) in [(Some(1), "start"), (Some(2), "move"), (Some(3), "focus"), (Some(4), "close"), (None, "end")] {
        let (out, code) = step(name);
        said.push(out);
        codes.push(code);
        if code != 0 {
            kprintln!("HELIX-C1: the step {name} ended with {code}: the steps after it do not run");
            break;
        }
        if let Some(n) = shot {
            kprintln!("C1 shot {n}");
        }
    }
    let has = |s: &str| said.iter().any(|t| t.contains(s));
    let steps_ok = codes.len() == 5 && codes.iter().all(|&c| c == 0);
    let two = has("C1 helix-display: window wev at") && has("C1 helix-display: window simple-touch at");
    let opened = said.first().is_some_and(|s| s.matches("\"ok\": true").count() >= 2);
    r.check("C1", 1, NAMES[0], two && opened && steps_ok, format_args!(
        "serve.py opened wev and weston-simple-touch ({}), and helix-display put both on the screen ({}); the steps ended well ({}); kernel/c1.sh compares the screenshots and the frames",
        ok(opened), ok(two), ok(steps_ok)));
    let closed = has("asked to close") && has("simple-touch: frames");
    r.check("C1", 2, NAMES[1], closed && steps_ok, format_args!(
        "the window manager asked weston-simple-touch to close, and it went ({}); kernel/c1.sh compares the screenshots of the move, the focus and the close",
        ok(closed)));
    let listed = has("\"name\": \"Eventos de Wayland\"") && has("\"name\": \"Prueba de toque\"") && has("; taskbar: ");
    r.check("C1", 3, NAMES[2], listed && steps_ok, format_args!(
        "serve.py's GET /windows named both, and the kiosk saw them in the taskbar ({}); kernel/c1.sh compares it with Linux",
        ok(listed)));
}
