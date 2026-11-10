//! The boot test of V1 (docs/ampliacion.md): the sealed system and a data volume, /home, on a
//! second virtio-blk, in the three boots kernel/v1.sh makes of one data volume (the boot file
//! v1.boot says which). The kernel starts both volumes; `linux-check casa <n>` says what
//! /home/ana has, changes it and keeps it, and its lines go to the serial port, for kernel/v1.sh
//! to compare each boot with the one before, with what the host finds in the image, and with
//! Linux. Here: both volumes there, the data volume written by a commit, and the system's not.

use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use crate::sched::{Ending, Personality};
use crate::storage::protocol::{DiskInfo, Request, op};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, storage};

/// Which boot of kernel/v1.sh's three this is, if it is one.
pub fn boot() -> Option<u32> {
    let (text, _) = files::get("v1.boot")?;
    core::str::from_utf8(text).ok()?.trim().parse().ok()
}

/// What volume `v`'s server says of its disk (DISK).
fn disk_info(v: usize) -> DiskInfo {
    let request =
        Request { op: op::DISK, slot: 0, tag: 0, handle: 0, position: 0, length: 0, path: 0, confined: 0, cred: 0 };
    match storage::call_on(v, request, None, &[]) {
        Ok((n, slot)) => {
            let mut data = vec![0u8; DiskInfo::SIZE];
            storage::data(slot, 0, &mut data);
            storage::free(slot);
            if n == DiskInfo::SIZE as i64 { DiskInfo::decode(&data) } else { DiskInfo::default() }
        }
        Err(_) => DiskInfo::default(),
    }
}

pub fn run(r: &mut Report, boot: u32) {
    kprintln!("HELIX-KERNEL: V1: the data volume, /home, boot {boot} of 3 (docs/ampliacion.md, kernel/v1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("V1", 1, "two volumes", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let (system, data) = (disk_info(storage::SYSTEM), disk_info(storage::DATA));
    let (driver, fs) = storage::data_tasks();
    let two = storage::data_volume() && data.version == 3 && data.writable == 1 && system.writable == 0;
    r.check("V1", 1, "two volumes", two, format_args!(
        "the system's, sealed (helixfs version {}, writable {}); the data volume, /home (driver task {driver}, file server task {fs}): helixfs version {}, writable {}, generation {}, {} of {} inodes in use ({})",
        system.version, system.writable, data.version, data.writable, data.generation, data.in_use, data.inodes, ok(two)));

    // The person's files, as a Linux program keeps them; its lines to the serial port.
    let ran = sh(&format!("/usr/bin/linux-check casa {boot}"));
    let out = core::str::from_utf8(&ran.stdout).unwrap_or("");
    for line in out.lines() {
        kprintln!("{line}");
    }
    let lines: Vec<&str> = out.lines().filter(|l| l.starts_with("V1 ")).collect();
    let exited = matches!(ran.ending, Some(Ending::Exited(0)));
    let kept = lines.iter().any(|l| l.starts_with("V1 the changes of boot") && l.ends_with(": done"));
    let after = disk_info(storage::DATA);
    let committed = after.generation > data.generation;
    let files_ok = exited && kept && committed;
    r.check("V1", 2, "the person's files, kept", files_ok, format_args!(
        "`linux-check casa {boot}` ended {:?} and said {} lines, its changes kept ({}); the data volume's generation {} -> {} ({}); kernel/v1.sh compares them with the boot before, the host and Linux",
        ran.ending, lines.len(), ok(kept), data.generation, after.generation, ok(committed)));
    let system_after = disk_info(storage::SYSTEM);
    let untouched = system_after.generation == system.generation && system_after.writable == 0 && storage::serving();
    r.check(
        "V1",
        3,
        "the system's volume, untouched",
        untouched,
        format_args!(
            "the sealed system: generation {} -> {}, not writable, its server serving ({})",
            system.generation,
            system_after.generation,
            ok(untouched)
        ),
    );
}
