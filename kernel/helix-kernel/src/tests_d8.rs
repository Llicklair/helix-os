//! The boot test of D8 (docs/ampliacion.md): USB sticks, in the boot kernel/d8.sh makes (the boot
//! file d8.boot), with QEMU's qemu-xhci and usb-storage: the FAT32 stick plugged in from the start,
//! then (kernel/d8.py, the person, by QMP) the exFAT one in its place, pulled out while a program
//! reads it, and plugged in again. The kernel starts the disk and the xHCI driver, and runs the
//! steps of kernel/d8-steps.sh (the same as Linux's), whose lines "D8 ..." go to the serial port for
//! kernel/d8.py to compare. The markers for the person are "D8-swap", "D8-pull" and "D8-again".
//!
//! Here: D8.1 both sticks mounted and read (the lines are compared by the host); D8.2 the writes
//! and the eject (the host checks the image after); D8.3 another account (ana) gets EACCES; D8.4
//! the program that reads it gets EIO when it is pulled out, the system goes on, and it is mounted
//! again; D8.5 the 64 MiB read (its line, measured). The driver and the file server in ring 3.

use alloc::string::String;

use crate::sched::{self, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, media, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

fn now() -> u64 {
    crate::trap::TICKS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Whether this is the boot of kernel/d8.sh.
pub fn boot() -> bool {
    files::get("d8.boot").is_some()
}

/// What `command` writes (its output and its errors), each line to the serial port too.
fn run(command: &str) -> String {
    let ran = sh(command);
    let mut text = String::from_utf8_lossy(&ran.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&ran.stderr));
    for line in text.lines() {
        kprintln!("{line}");
    }
    text
}

/// Waits up to `seconds` for the stick mounted to be `name` (or for none, with `None`).
fn wait_for(name: Option<&str>, seconds: u64) -> bool {
    let end = now() + seconds * SECOND;
    loop {
        let here = media::state().filter(|s| !s.2).map(|s| s.0);
        if here.as_deref() == name {
            return true;
        }
        if now() > end {
            return false;
        }
        wait_ticks(SECOND / 4);
    }
}

pub fn run_d8(r: &mut Report) {
    kprintln!("HELIX-KERNEL: D8: USB sticks (docs/ampliacion.md, kernel/d8.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("D8", 1, "it reads", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let started = input::start();
    let fat32 = wait_for(Some("HELIXFAT"), 120);
    let drivers = input::usb_drivers();
    let (_, server) = storage::media_tasks();
    let ring3 = drivers.len() == 1 && sched::in_ring3(drivers[0]) && server != 0 && sched::in_ring3(server);
    kprintln!(
        "HELIX-D8: {started:?}; the xHCI driver {drivers:?}, the stick's file server {server}, in ring 3: {}",
        ok(ring3)
    );

    // D8.1, FAT32; D8.5; D8.2.
    let listed = if fat32 { run("sh /usr/share/helix/d8-steps.sh list /media/HELIXFAT fat32") } else { String::new() };
    let dd = if fat32 { run("sh /usr/share/helix/d8-steps.sh read64 /media/HELIXFAT helix") } else { String::new() };
    let wrote = if fat32 { run("sh /usr/share/helix/d8-steps.sh write /media/HELIXFAT") } else { String::new() };
    let ejected = wait_for(None, 30);
    let gone_dir = run("ls /media; echo end");

    // The person swaps the sticks: the exFAT one.
    kprintln!("D8-swap"); // bare: d8.py waits for a line that starts so
    let exfat = wait_for(Some("Memoria"), 180);
    let listed_ex =
        if exfat { run("sh /usr/share/helix/d8-steps.sh list /media/Memoria exfat") } else { String::new() };
    let lines = listed.lines().filter(|l| l.starts_with("D8 fat32 ")).count();
    let lines_ex = listed_ex.lines().filter(|l| l.starts_with("D8 exfat ")).count();
    let accents = listed.contains("Canción de cuna.txt") && listed_ex.contains("Ñandú y pingüino");
    r.check("D8", 1, "it reads", fat32 && exfat && lines > 20 && lines_ex > 20 && accents && ring3, format_args!(
        "FAT32 at /media/HELIXFAT ({}), {lines} lines; exFAT at /media/Memoria ({}), {lines_ex} lines; long names with accents ({}); the driver and the server in ring 3 ({}); kernel/d8.py compares them with Linux's",
        ok(fat32), ok(exfat), ok(accents), ok(ring3)));
    let steps = wrote.lines().filter(|l| l.starts_with("D8 write ") && l.ends_with(": ok")).count();
    let wrote_ok = steps == 7 && ejected && !gone_dir.contains("HELIXFAT");
    r.check("D8", 2, "it writes", wrote_ok, format_args!(
        "{steps} of 7 steps (mkdir, cp of 5 MiB, two mv, two rm, umount) ok; ejected, and /media without it ({}); kernel/d8.sh checks the image with fsck.fat -n and mtools",
        ok(ejected && !gone_dir.contains("HELIXFAT"))));

    // D8.3: ana may not read it.
    let ana = run(
        "/usr/bin/linux-check entra ana puerta-ana /usr/bin/busybox ls /media/Memoria; /usr/bin/linux-check entra ana puerta-ana /usr/bin/busybox cat /media/Memoria/Léeme.txt",
    );
    let helix_reads = run("cat /media/Memoria/Léeme.txt");
    let denied = ana.matches("Permission denied").count() >= 2
        && !ana.contains("Memoria de prueba")
        && helix_reads.contains("Memoria de prueba");
    r.check("D8", 3, "it is the person's", denied, format_args!(
        "the stick is helix's, the person in front ({:?}); ana gets EACCES listing it and reading a file of it, helix reads it ({})",
        media::state().map(|s| s.3), ok(denied)));

    // D8.4: pulled out while a program reads it.
    run("/usr/bin/linux-check memoria /media/Memoria/grande.bin > /tmp/d8-memoria.log 2>&1 &");
    let start = now();
    let mut said = String::new();
    while !said.contains("D8 memoria reading") && now() < start + 120 * SECOND {
        wait_ticks(SECOND / 2);
        said = String::from_utf8_lossy(&sh("cat /tmp/d8-memoria.log").stdout).into_owned();
    }
    kprintln!("D8-pull");
    while !said.contains("errno") && !said.contains("three minutes") && now() < start + 300 * SECOND {
        wait_ticks(SECOND / 2);
        said = String::from_utf8_lossy(&sh("cat /tmp/d8-memoria.log").stdout).into_owned();
    }
    for line in said.lines() {
        kprintln!("HELIX-D8: {line}");
    }
    let eio = said.contains("D8 memoria: read: errno 5");
    let alive = run("ls /disk/dir; echo still here");
    let after = run("ls /media/Memoria; echo end");
    let goes_on = alive.contains("a.txt") && alive.contains("still here");
    kprintln!("D8-again");
    let back = wait_for(Some("Memoria"), 180);
    let again = if back { run("sha256sum /media/Memoria/grande.bin; ls /media") } else { String::new() };
    let same = again.contains("grande.bin")
        && listed_ex.lines().any(|l| {
            l.starts_with("D8 exfat sha ")
                && l.ends_with("./grande.bin")
                && again.contains(&l["D8 exfat sha ".len().."D8 exfat sha ".len() + 64])
        });
    r.check("D8", 4, "pulled out without ejecting", eio && goes_on && back && same, format_args!(
        "the program reading it got EIO ({}); /media/Memoria said {:?} after; the system went on ({}); plugged in again, it is mounted again and reads the same ({})",
        ok(eio), after.lines().find(|l| l.contains("Memoria")).unwrap_or(""), ok(goes_on), ok(back && same)));

    // D8.5: measured, not judged.
    let line = dd.lines().find(|l| l.starts_with("D8 helix read ")).unwrap_or("");
    r.check("D8", 5, "measured", !line.is_empty(), format_args!("64 MiB read from the FAT32 stick: {line}"));
}
