//! The boot test of hito N12 (docs/nucleo.md): screen, keyboard and mouse, and Hélix's own
//! Wayland server, in the boot kernel/n12.sh makes (the boot file n12.boot), with QEMU's virtio
//! keyboard and tablet. The steps are /usr/share/helix/n12-steps.sh, the same kernel/n12.sh's
//! Linux runs: every line they print goes to the serial port as it is, and kernel/n12.sh
//! compares those that start with "N12 " with Linux's (Q1, Q2), and sends the input when this
//! says "N12 ready". Here: Q2's drivers, tasks of ring 3; Q3, both programs drew; Q4, the
//! server went on after one was killed.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::{self, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, input, screen, storage};

const NAMES: [&str; 4] =
    ["the screen, the server's", "keyboard and mouse, out of the kernel", "Wayland programs of Ubuntu", "isolated"];

/// Q3: the frames weston-simple-shm has to draw, at least.
const FRAMES: u64 = 10;

/// Whether this is the boot of kernel/n12.sh.
pub fn boot() -> bool {
    files::get("n12.boot").is_some()
}

/// One step of n12-steps.sh: what it printed, a line each, to the serial port too.
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/n12-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-N12: {name}: {line}");
    }
    (out, ran.code() as i64)
}

/// The number in "...: K frames in ..." of the server's line about weston-simple-shm.
fn frames(said: &str) -> u64 {
    said.lines()
        .filter(|l| l.starts_with("N12-MEASURED ") && l.contains("simple-shm: "))
        .find_map(|l| l.split("simple-shm: ").nth(1)?.split(' ').next()?.parse().ok())
        .unwrap_or(0)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: N12: screen, keyboard and mouse, and a Wayland server (hito N12, kernel/n12.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        for n in 2..=4 {
            r.check("N12", n, NAMES[n as usize - 1], false, format_args!("the disk did not start: {why}"));
        }
        return;
    }
    // The driver's self-test reads the whole disk first.
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let devices = input::start().unwrap_or(0);
    let drivers = input::drivers();
    let (w, h) = screen::framebuffer().map_or((0, 0), |fb| (fb.width, fb.height));
    kprintln!("HELIX-N12: the framebuffer {w}x{h}; {devices} virtio-input device(s), their drivers tasks {drivers:?}");
    let (start, c0) = step("start");
    kprintln!("N12 ready");
    let (input, c1) = step("input");
    let (shm, c2) = step("shm");
    let (end, c3) = step("end");
    let all: Vec<&str> = [start.as_str(), input.as_str(), shm.as_str(), end.as_str()].into_iter().collect();
    let has = |s: &str| all.iter().any(|t| t.contains(s));
    let steps_ok = [c0, c1, c2, c3] == [0; 4];
    let ring3 = drivers.len() == 2 && drivers.iter().all(|&d| sched::in_ring3(d));
    let came = has("key 88 up") && has("button 272 down");
    r.check("N12", 2, NAMES[1], ring3 && came && steps_ok, format_args!(
        "{} virtio-input drivers, tasks of ring 3 ({}); the host's input came to the server, its keys, the click and F12 ({}); the steps of n12-steps.sh ended well ({}); kernel/n12.sh compares what wev said with Linux",
        drivers.len(), ok(ring3), ok(came), ok(steps_ok)));
    let n = frames(&shm);
    let drew = has("window wev at 32,32, 640x480") && n >= FRAMES;
    r.check(
        "N12",
        3,
        NAMES[2],
        drew,
        format_args!(
            "wev's window on the screen (ok: {}); weston-simple-shm drew {n} frames, at least {FRAMES} ({})",
            ok(has("window wev at 32,32, 640x480")),
            ok(n >= FRAMES)
        ),
    );
    let went_on = has("weston.simple-shm: frames")
        && has("window wev at 128,128, 640x480")
        && has("N12 wev2: [10:    xdg_toplevel] configure")
        && has("helix-display: ended");
    r.check("N12", 4, NAMES[3], went_on, format_args!(
        "weston-simple-shm killed (SIGKILL): the server said it went, put a second wev on the screen, which got its configure, and ended well at SIGTERM ({})",
        ok(went_on)));
}
