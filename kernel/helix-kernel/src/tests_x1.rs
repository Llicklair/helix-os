//! The boot test of X1 (docs/ampliacion.md): programs of X11. helix-display with N13's desktop,
//! and xterm and xeyes of Ubuntu opened by serve.py, each with its own Xwayland of Ubuntu
//! (`helix-display x11`), and xev, in the boot kernel/x1.sh makes (the boot file x1.boot), with
//! QEMU's virtio keyboard and tablet. The steps are /usr/share/helix/x1-steps.sh, the same
//! kernel/x1.sh's Linux runs: every line they print goes to the serial port as it is, and
//! kernel/x1.sh compares those that start with "X1 " with Linux's, and the screenshots it takes
//! when this says "X1 shot N", after it sent the input of each step (X1.1 to X1.4). Here: the steps
//! ran, the two programs were opened and went on the screen with an X server each, xterm wrote
//! the file, the window manager asked xeyes to close and its Xwayland went, and xev saw the keys.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, input, screen, storage};

const NAMES: [&str; 4] = [
    "xterm and xeyes, in their windows",
    "the keyboard and the mouse",
    "moved, focused and closed",
    "each its own server",
];

/// Whether this is the boot of kernel/x1.sh.
pub fn boot() -> bool {
    files::get("x1.boot").is_some()
}

/// One step of x1-steps.sh: what it printed, a line each, to the serial port too.
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/x1-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-X1: {name}: {line}");
    }
    (out, ran.code() as i64)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: X1: programs of X11 (docs/ampliacion.md, kernel/x1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        for n in 1..=4 {
            r.check("X1", n, NAMES[n as usize - 1], false, format_args!("the disk did not start: {why}"));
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
    kprintln!("HELIX-X1: the framebuffer {w}x{h}; {devices} virtio-input device(s)");
    let mut said = Vec::new();
    let mut codes = Vec::new();
    let plan = [
        (Some(1), "start"),
        (Some(2), "type"),
        (Some(3), "move"),
        (Some(4), "focus"),
        (Some(5), "close"),
        (Some(6), "xev"),
        (None, "events"),
        (None, "end"),
    ];
    for (shot, name) in plan {
        let (out, code) = step(name);
        said.push(out);
        codes.push(code);
        if code != 0 {
            kprintln!("HELIX-X1: the step {name} ended with {code}: the steps after it do not run");
            break;
        }
        if let Some(n) = shot {
            kprintln!("X1 shot {n}");
        }
    }
    let has = |s: &str| said.iter().any(|t| t.contains(s));
    let steps_ok = codes.len() == plan.len() && codes.iter().all(|&c| c == 0);
    let two = has("X1 helix-display: window XTerm at") && has("X1 helix-display: window XEyes at");
    let opened = said.first().is_some_and(|s| s.matches("\"ok\": true").count() >= 2);
    r.check("X1", 1, NAMES[0], two && opened && steps_ok, format_args!(
        "serve.py opened xterm and xeyes ({}), and helix-display put both on the screen ({}); the steps ended well ({}); kernel/x1.sh compares the screenshots and the frames",
        ok(opened), ok(two), ok(steps_ok)));
    let typed = has("X1 x1.txt: hola");
    let keys = has("(keysym 0x68, h)") && has("(keysym 0x61, a)") && has("X1 xev: ButtonPress event");
    r.check("X1", 2, NAMES[1], typed && keys && steps_ok, format_args!(
        "xterm's shell wrote ~/x1.txt ({}); xev saw the click and the keys ({}); kernel/x1.sh compares xev's events with Linux's",
        ok(typed), ok(keys)));
    let closed = has("x11: :2 asked XEyes to close (WM_DELETE_WINDOW)") && has("X1 Xwayland running: 1");
    r.check("X1", 3, NAMES[2], closed && steps_ok, format_args!(
        "the window manager asked xeyes to close with WM_DELETE_WINDOW, and its Xwayland went ({}); kernel/x1.sh compares the screenshots of the move, the focus and the close",
        ok(closed)));
    let own = has("X1 Xwayland running: 2") && has("X1 xwininfo :1: ") && has("X1 xwininfo :2: ");
    r.check(
        "X1",
        4,
        NAMES[3],
        own && steps_ok,
        format_args!(
            "two Xwayland ran, each with its own windows ({}); kernel/x1.sh looks at which windows each one has",
            ok(own)
        ),
    );
}
