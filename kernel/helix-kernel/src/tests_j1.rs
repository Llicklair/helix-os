//! The boot test of J1 (docs/ampliacion.md): Hélix's browser, `helix-web`, in the boot kernel/j1.sh
//! makes (the boot file j1.boot), with QEMU's user network on a virtio-net card, its virtio
//! keyboard and tablet and QMP, which plays the person (kernel/j1.py inject). The kernel starts the
//! disk, the input and the network as the system's service, off (R1); the steps are
//! /usr/share/helix/j1-steps.sh, the same kernel/j1.sh's Linux runs: every line they print goes to
//! the serial port as it is, and kernel/j1.sh compares those that start with "J1 " with Linux's,
//! and the screenshots it takes when this says "J1 shot N" (J1.1 to J1.3). Here: the steps ran;
//! the browser said «Sin conexión» while the card had not sent a frame (J1.4); the person turned
//! the network on, and with it the browser loaded the page, went and came back, downloaded, and
//! showed its warning for both bad certificates. The host judges the capture and the servers.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, input, net, person, screen, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Whether this is the boot of kernel/j1.sh.
pub fn boot() -> bool {
    files::get("j1.boot").is_some()
}

/// Waits at most `seconds` until `test` says yes: whether it did.
fn until(seconds: u64, test: impl Fn() -> bool) -> bool {
    for _ in 0..seconds * 4 {
        if test() {
            return true;
        }
        wait_ticks(SECOND / 4);
    }
    test()
}

/// One step of j1-steps.sh: what it printed, a line each, to the serial port too.
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/j1-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-J1: {name}: {line}");
    }
    (out, ran.code() as i64)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: J1: Hélix's browser (docs/ampliacion.md, kernel/j1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        for n in 1..=4 {
            r.check("J1", n, "the browser", false, format_args!("the disk did not start: {why}"));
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
    // R1: the network as the system's service, off until the person turns it on.
    net::service();
    let told = until(60, || net::state().is_some());
    let (w, h) = screen::framebuffer().map_or((0, 0), |fb| (fb.width, fb.height));
    kprintln!(
        "HELIX-J1: the framebuffer {w}x{h}; {devices} virtio-input device(s); the network's stack told its state: {}",
        ok(told)
    );
    let mut said: Vec<String> = Vec::new();
    let mut bad = None;
    let mut sent_before = u64::MAX;
    let mut approved = false;
    let mut address = [0u8; 4];
    let plan: [(&str, Option<u32>); 12] = [
        ("start", Some(1)),
        ("offline", Some(2)),
        ("close", None),
        ("blank", Some(3)),
        ("page", Some(4)),
        ("link", Some(5)),
        ("back", Some(6)),
        ("forward", Some(7)),
        ("download", Some(8)),
        ("wrongname", Some(9)),
        ("expired", Some(10)),
        ("end", None),
    ];
    for (name, shot) in plan {
        if name == "close" {
            // J1.4: nothing went out while the network was not approved; then the person turns
            // it on, at her console.
            let s = net::state().unwrap_or_default();
            sent_before = s.tx_frames;
            kprintln!("HELIX-J1: before the network was on, the card sent {} frames (on: {})", s.tx_frames, s.on);
            let proposed =
                sh("printf 'network on\\nto try J1, the browser\\n' > /dev/helix/proposals && echo proposed");
            kprintln!("HELIX-J1: approve 1");
            approved = text(&proposed.stdout).contains("proposed")
                && until(180, || String::from_utf8_lossy(&person::listing()).contains("network on approved"));
            let got = until(120, || net::state().is_some_and(|s| s.address != [0; 4]));
            address = net::state().map_or([0; 4], |s| s.address);
            kprintln!("HELIX-J1: the network on: approved {}, address {address:?} ({})", ok(approved), ok(got));
        }
        if name == "blank" {
            kprintln!("J1 mark quiet from");
        }
        let (out, code) = step(name);
        said.push(out);
        if name == "blank" {
            kprintln!("J1 mark quiet to");
        }
        if code != 0 {
            kprintln!("HELIX-J1: the step {name} ended with {code}: the steps after it do not run");
            bad = Some(name);
            break;
        }
        if let Some(n) = shot {
            kprintln!("J1 shot {n}");
        }
    }
    let has = |s: &str| said.iter().any(|t| t.contains(s));
    let steps_ok = bad.is_none();
    let page = has("helix-web: loaded: https://helix-prueba.lan/ | Hélix: página de prueba")
        && has("helix-web Hélix:%20página%20de%20prueba");
    r.check("J1", 1, "a page", page && steps_ok, format_args!(
        "helix-web loaded https://helix-prueba.lan/, and helix-display's window says its title ({}); the steps ended well ({}); kernel/j1.sh compares the screenshots",
        ok(page), ok(steps_ok)));
    let went = has("loaded: https://helix-prueba.lan/segunda | Hélix: segunda página")
        && said.iter().filter(|t| t.contains("loaded: https://helix-prueba.lan/ | Hélix: página de prueba")).count()
            >= 2;
    let downloaded = has("J1 download: ") && has("~/Descargas/helix-prueba.bin");
    r.check("J1", 2, "browsing", went && downloaded && steps_ok, format_args!(
        "the link, back and forward ({}), and the file in ~/Descargas ({}); kernel/j1.sh checks its SHA-256 and compares the titles with Linux",
        ok(went), ok(downloaded)));
    let warned = has("tls error: https://helix-prueba.lan:8443/: ")
        && has("tls error: https://helix-prueba.lan:9443/: ")
        && has("loaded: https://helix-prueba.lan:9443/ | Conexión no segura");
    r.check("J1", 3, "a bad certificate", warned && steps_ok, format_args!(
        "the warning page for another name and for an expired one ({}); kernel/j1.sh checks the servers got no HTTP request",
        ok(warned)));
    let offline = has("loaded: https://helix-prueba.lan/ | Sin conexión");
    let quiet = offline && sent_before == 0 && approved && address != [0; 4];
    r.check("J1", 4, "no network, nothing", quiet && steps_ok, format_args!(
        "«Sin conexión» with the network not approved ({}), the card sent {sent_before} frames until then; the person turned it on ({}), address {address:?}; kernel/j1.sh reads the capture",
        ok(offline), ok(approved)));
}
