//! The boot test of R1 (docs/ampliacion.md): the network as a service, in the two boots
//! kernel/r1.sh makes of one data volume (the boot file r1.boot says which), with QEMU's user
//! network on a virtio-net card (net0), its virtio keyboard and QMP, which plays the person and
//! pulls the cable (kernel/r1.py). The kernel starts the disk, the keyboard and the system, which
//! starts the network, off. Boot 1: nothing goes out before it is on; the person turns it on;
//! `linux-check red` with the cable, without it and with it again (kernel/r1.sh compares those
//! lines with Linux's). Boot 2: on by itself, as the person left it.

use alloc::format;
use alloc::string::String;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, net, person, storage, system};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Which boot of kernel/r1.sh this is, if it is one.
pub fn boot() -> Option<u32> {
    let (text, _) = files::get("r1.boot")?;
    core::str::from_utf8(text).ok()?.trim().parse().ok()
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

/// `linux-check red <phase>`, its lines to the serial port.
fn red(phase: &str) -> String {
    let ran = sh(&format!("/usr/bin/linux-check red {phase}"));
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();
    for line in out.lines() {
        kprintln!("{line}");
    }
    out
}

pub fn run(r: &mut Report, boot: u32) {
    kprintln!("HELIX-KERNEL: R1: the network as a service, boot {boot} (docs/ampliacion.md, kernel/r1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("R1", 1, "nothing out before it is on", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let keyboards = input::start();
    until(30, || input::exists(0));
    let started = system::start();
    let told = until(60, || net::state().is_some());
    kprintln!("HELIX-R1: input {keyboards:?}, the system {started:?}, the stack told its state: {}", ok(told));
    let address = || net::state().is_some_and(|s| s.address != [0; 4]);
    if boot == 2 {
        let on = until(90, address);
        let asked = String::from_utf8_lossy(&person::listing()).contains("proposal");
        let s = net::state().unwrap_or_default();
        r.check(
            "R1",
            4,
            "remembered",
            on && !asked,
            format_args!(
                "on by itself, as the person left it, with no proposal ({}): {:?}, the cable {}",
                ok(on && !asked),
                s.address,
                s.link
            ),
        );
        red("boot2");
        kprintln!("HELIX-R1: done");
        return;
    }
    // Nothing out before it is on: a few seconds with the stack and the driver running.
    wait_ticks(5 * SECOND);
    let before = net::state().unwrap_or_default();
    let quiet = told && !before.on && before.tx_frames == 0;
    r.check(
        "R1",
        1,
        "nothing out before it is on",
        quiet,
        format_args!("the network off, the cable {}, frames sent {} ({})", before.link, before.tx_frames, ok(quiet)),
    );
    // The person turns it on.
    let proposed = sh("printf 'network on\\nto try R1\\n' > /dev/helix/proposals && echo proposed");
    kprintln!("HELIX-R1: approve 1");
    let approved =
        until(120, || String::from_utf8_lossy(&person::listing()).contains("proposal 1 network on approved"));
    let got = until(90, address);
    let s = net::state().unwrap_or_default();
    let on = String::from_utf8_lossy(&proposed.stdout).contains("proposed") && approved && got && s.on;
    r.check(
        "R1",
        2,
        "on, by the person",
        on,
        format_args!(
            "proposed, approved at the console ({}), and DHCP gave {:?}, gateway {:?}, DNS {:?} ({})",
            ok(approved),
            s.address,
            s.gateway,
            s.dns,
            ok(got)
        ),
    );
    let with = red("with");
    // The cable out, and in again.
    kprintln!("HELIX-R1: unplug");
    let out = until(60, || net::state().is_some_and(|s| !s.link));
    wait_ticks(2 * SECOND);
    let without = red("without");
    kprintln!("HELIX-R1: plug");
    let back = until(60, || net::state().is_some_and(|s| s.link));
    wait_ticks(8 * SECOND);
    let again = red("again");
    let seen =
        out && back && with.contains("R1 with") && without.contains("carrier: 0") && again.contains("carrier: 1");
    r.check(
        "R1",
        3,
        "the cable",
        seen,
        format_args!(
            "out (seen: {}), and in again (seen: {}); kernel/r1.sh compares the lines with Linux's",
            ok(out),
            ok(back)
        ),
    );
    kprintln!("HELIX-R1: done");
}
