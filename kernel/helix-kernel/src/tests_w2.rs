//! The boot test of W2 (docs/ampliacion.md): programs of Windows with windows. Wine 9.0's Wayland
//! driver on helix-display, the Notepad and our own window of Win32 (windows-check window) opened
//! by serve.py as Inicio opens them, in the boot kernel/w2.sh makes (the boot file w2.boot), with
//! QEMU's virtio keyboard and tablet. The steps are /usr/share/helix/w2-steps.sh, the same
//! kernel/w2.sh's Linux runs: every line they print goes to the serial port as it is, and
//! kernel/w2.sh compares those that start with "W2 " with Linux's, and the window of the test
//! program in the screenshot it takes when this says "W2 shot 4" (W2.1 to W2.3). Here: the steps
//! ran, the Notepad saved "hola", the program said the click and the key, and it ended with 0 on
//! WM_CLOSE with nothing of Wine left.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, input, screen, storage};

const NAMES: [&str; 3] = ["the Notepad", "a program of Win32 of our own", "closing"];

/// Whether this is the boot of kernel/w2.sh.
pub fn boot() -> bool {
    files::get("w2.boot").is_some()
}

/// One step of w2-steps.sh: what it printed, a line each, to the serial port too.
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/w2-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-W2: {name}: {line}");
    }
    (out, ran.code() as i64)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: W2: programs of Windows with windows (docs/ampliacion.md, kernel/w2.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        for n in 1..=3 {
            r.check("W2", n, NAMES[n as usize - 1], false, format_args!("the disk did not start: {why}"));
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
    kprintln!("HELIX-W2: the framebuffer {w}x{h}; {devices} virtio-input device(s)");
    let mut said = Vec::new();
    let mut codes = Vec::new();
    let steps = [
        (Some(1), "start"),
        (Some(2), "dialog"),
        (Some(3), "saved"),
        (Some(4), "program"),
        (Some(5), "input"),
        (Some(6), "close"),
        (None, "end"),
    ];
    for (shot, name) in steps {
        let (out, code) = step(name);
        said.push(out);
        codes.push(code);
        if code != 0 {
            kprintln!("HELIX-W2: the step {name} ended with {code}: the steps after it do not run");
            break;
        }
        if let Some(n) = shot {
            kprintln!("W2 shot {n}");
        }
    }
    let has = |s: &str| said.iter().any(|t| t.contains(s));
    let steps_ok = codes.len() == steps.len() && codes.iter().all(|&c| c == 0);
    let listed = has("\"name\": \"Bloc de notas\"") && has("\"name\": \"Prueba de Windows\"");
    let notepad = has("W2 launch helix-notepad: {\"ok\": true") && has("W2 helix-display: window helix-notepad at");
    let saved = has("W2 hola.txt: 4 bytes: hola");
    r.check("W2", 1, NAMES[0], listed && notepad && saved && steps_ok, format_args!(
        "Inicio listed the two ({}); serve.py opened the Notepad, and its window was on the screen ({}); ~/Documentos/hola.txt says \"hola\" ({}); the steps ended well ({})",
        ok(listed), ok(notepad), ok(saved), ok(steps_ok)));
    let window = has("W2 helix-display: window helix-windows-check at") && has("W2 program: window: 420x300");
    let events = has("W2 program: WM_LBUTTONDOWN 50,50")
        && has("W2 program: WM_KEYDOWN 0x48")
        && has("W2 program: WM_CHAR 'h' U+0068");
    r.check("W2", 2, NAMES[1], window && events && steps_ok, format_args!(
        "its window was on the screen ({}); it said the click and the key ({}); kernel/w2.sh compares the lines and the screenshot of its window with Linux",
        ok(window), ok(events)));
    let closed = has("W2 program: WM_CLOSE") && has("W2 program: helix-wine: windows-check ended with 0");
    let nothing = has("W2 W2.3: only wineserver was left, and it went by itself") && !has("W2 display socket left:");
    r.check("W2", 3, NAMES[2], closed && nothing && steps_ok, format_args!(
        "its title bar's close button came as WM_CLOSE, and it ended with 0 ({}); of Wine only wineserver was left, and it went by itself, and so did its display socket ({})",
        ok(closed), ok(nothing)));
}
