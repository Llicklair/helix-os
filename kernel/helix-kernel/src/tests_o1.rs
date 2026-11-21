//! The boot test of O1 (docs/ampliacion.md): GNOME's calculator and text editor, of Ubuntu, with
//! GTK 4 and libadwaita, on helix-display with N13's desktop, the person's session bus
//! (helix-session --bus) and the clipboard, in the boot kernel/o1.sh makes (the boot file
//! o1.boot), with QEMU's virtio keyboard and tablet. The steps are
//! /usr/share/helix/o1-steps.sh, the same kernel/o1.sh's Linux runs: every line they print goes to
//! the serial port as it is, and kernel/o1.sh compares those that start with "O1 " with Linux's,
//! and the screenshots it takes when this says "O1 shot N". When this says "O1 ready N", the host
//! sends that step's input. Here: what the steps saw (the calculator's copy, ~/o1.txt, the quick
//! note, the bus and who is on it), and another account (ana, through /dev/helix/login, U1) that
//! cannot connect to the bus.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, input, screen, storage};

const NAMES: [&str; 4] = ["the calculator", "the editor saves in the home", "the clipboard", "the bus is the person's"];

/// Whether this is the boot of kernel/o1.sh.
pub fn boot() -> bool {
    files::get("o1.boot").is_some()
}

/// What a run of the steps printed, a line each, to the serial port too.
fn said(name: &str, out: &str, err: &str) {
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in err.lines() {
        kprintln!("HELIX-O1: {name}: {line}");
    }
}

/// One step of o1-steps.sh, as the user the kernel starts programs as (helix, 1000).
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/o1-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    said(name, &out, text(&ran.stderr));
    (out, ran.code() as i64)
}

/// The step `other` as ana (U1's account 1001, its test password): linux-check enters as her and
/// runs it; what it printed comes back quoted in linux-check's line, and is said as it is.
fn as_ana() -> String {
    let ran = sh("/usr/bin/linux-check entra ana puerta-ana /bin/sh /usr/share/helix/o1-steps.sh other");
    let out = text(&ran.stdout);
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-O1: other: {line}");
    }
    let mut lines = String::new();
    for line in out.lines() {
        if let Some(rest) = line.split_once(" says \"").map(|x| x.1)
            && let Some(inner) = rest.split_once("\", and").map(|x| x.0)
        {
            kprintln!("{inner}");
            lines.push_str(inner);
            lines.push('\n');
        } else {
            kprintln!("HELIX-O1: other: {line}");
        }
    }
    lines
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: O1: GNOME's applications (docs/ampliacion.md, kernel/o1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        for n in 1..=4 {
            r.check("O1", n, NAMES[n as usize - 1], false, format_args!("the disk did not start: {why}"));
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
    kprintln!("HELIX-O1: the framebuffer {w}x{h}; {devices} virtio-input device(s)");
    let mut all = Vec::new();
    let mut good = true;
    let steps = [
        ("start", "ready 1"),
        ("calc", "shot 1"),
        ("editor", "ready 2"),
        ("dialog", "ready 3"),
        ("saved", "shot 2"),
        ("pasted", "shot 3"),
        ("note", "shot 4"),
    ];
    for (name, then) in steps {
        let (out, code) = step(name);
        all.push(out);
        if code != 0 {
            kprintln!("HELIX-O1: the step {name} ended with {code}: the steps after it do not run");
            good = false;
            break;
        }
        kprintln!("O1 {then}");
    }
    let mut other = String::new();
    if good {
        let (out, code) = step("bus");
        all.push(out);
        good = code == 0;
        other = as_ana();
    }
    let (out, _) = step("end");
    all.push(out);
    let has = |s: &str| all.iter().any(|t| t.contains(s));
    let calc = has("O1 launch org.gnome.Calculator: {\"ok\": true") && has("O1 the calculator copied: selection 408");
    r.check("O1", 1, NAMES[0], calc && good, format_args!(
        "serve.py opened the calculator, and what it copied of its display is 408 ({}); the steps ended well ({}); kernel/o1.sh compares the screenshots",
        ok(calc), ok(good)));
    let saved =
        has("O1 launch org.gnome.TextEditor: {\"ok\": true") && has("O1 ~/o1.txt: helix ") && has("it says \"hola\"");
    r.check(
        "O1",
        2,
        NAMES[1],
        saved && good,
        format_args!("the editor saved ~/o1.txt, the person's, and it says hola ({})", ok(saved)),
    );
    let pasted = has("it says \"408\"") && has("O1 note: 408");
    r.check("O1", 3, NAMES[2], pasted && good, format_args!(
        "the calculator's 408, pasted in the editor and saved, and from there in the quick note, which keeps it ({})",
        ok(pasted)));
    let folder = has("O1 bus folder: helix 700 directory");
    let socket = has("O1 bus socket: helix 700 socket");
    let both = has("O1 on the bus: gnome-calculator, user 1000") && has("O1 on the bus: gnome-text-editor, user 1000");
    let refused = other.contains("O1 another account connects to the bus: no, EACCES");
    r.check("O1", 4, NAMES[3], folder && socket && both && refused && good, format_args!(
        "/tmp/run-1000 and its socket are helix's and 0700 ({}, {}); both programs are on the bus, as 1000 ({}); ana cannot connect: EACCES ({})",
        ok(folder), ok(socket), ok(both), ok(refused)));
}
