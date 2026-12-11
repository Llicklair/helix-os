//! Hito N21 (docs/nucleo.md): the rescue. The loader starts the kernel it carries as the rescue
//! when no slot has a try left, or a kernel it could start (BootInfo::rescue, slots.rs). It runs
//! from memory and mounts no slot nor the data volume: the disk's driver serves only the kernel
//! (partitions.rs), which reads the slots' state, both slots and their kernels for the rescue
//! (slots.rs, disks.rs), and the free disks, for an update.
//!
//! What it finds and does is ring 3's: `helix-install --rescue`, from the boot partition, run only
//! if it is the one this kernel was built with (its SHA-256, HELIX_RESCUE_SHA256: the kernel is
//! signed, the boot partition is not). Each line it writes goes to the screen and the serial port
//! (`HELIX-RESCUE:`). To write a slot, the person approves it as any update (`update N`,
//! Ctrl+Alt+H); then the machine restarts, and the loader boots the slot it wrote.

use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::{self, Ending, Personality};
use crate::{files, immune, input, power, slots, storage, task};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// The program, on the boot partition (\HELIX\PROGRAMS), and the SHA-256 this kernel takes it by.
const PROGRAM: &str = "helix-install";
const PROGRAM_SHA256: Option<&str> = option_env!("HELIX_RESCUE_SHA256");

pub fn run() -> ! {
    kprintln!("HELIX-RESCUE: no slot has a try left, or a kernel the loader could start: this is the rescue");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        stay(&alloc::format!("the disk did not start: {why}"));
    }
    // The slots, once the driver said where they are and gave the kernel its window.
    let mut waited = 0;
    while !(slots::present() && !slots::window().is_empty()) && waited < 30 * SECOND {
        sched::sleep(SECOND / 10);
        waited += SECOND / 10;
    }
    if !slots::present() {
        stay("the disk has no two slots of Hélix's system: nothing to rescue");
    }
    // The keyboard, for the person's console: only the person approves writing a slot.
    match input::start() {
        Ok(n) => kprintln!("HELIX-RESCUE: {n} keyboards and mice, for the person's console (Ctrl+Alt+H)"),
        Err(why) => kprintln!("HELIX-RESCUE: no keyboard ({why}): the person cannot approve writing a slot"),
    }
    let Some((program, file)) = files::get(PROGRAM) else {
        stay("helix-install is not on the boot partition: the rescue cannot look at the slots");
    };
    let digest = crate::sha256::hex(&crate::sha256::hash(program));
    match PROGRAM_SHA256 {
        Some(want) if want.as_bytes() != digest => {
            stay("helix-install on the boot partition is not the one this kernel was built with: not run")
        }
        Some(_) => {}
        None => kprintln!("HELIX-RESCUE: this kernel was built without helix-install's SHA-256: run unchecked"),
    }
    let id = match task::spawn_linux(
        PROGRAM,
        program,
        Some(file),
        None,
        &[b"helix-install", b"--rescue"],
        &[b"PATH=/usr/bin"],
        Vec::new(),
    ) {
        Ok(id) => id,
        Err(why) => stay(&alloc::format!("helix-install did not start: {why}")),
    };
    slots::set_rescuer(sched::linux_of(id).map_or(0, |t| t.pid));
    // Its lines, as it writes them.
    let mut pending = Vec::new();
    while sched::running(id) {
        if let Some(t) = sched::linux_of(id) {
            pending.extend(t.take_stdout_so_far());
        }
        say_lines(&mut pending);
        sched::sleep(SECOND / 4);
    }
    if let Some(t) = sched::linux_of(id) {
        pending.extend(t.take_stdout_so_far());
    }
    let ending = sched::wait_full(id);
    if let Some((_, Some(output))) = &ending {
        pending.extend_from_slice(&output.stdout);
    }
    pending.push(b'\n');
    say_lines(&mut pending);
    match ending {
        Some((Ending::Exited(0), _)) if slots::read_state().is_some_and(|s| s.rescued <= 1) => {
            kprintln!("HELIX-RESCUE: a slot was written: restarting into it");
            sched::sleep(5 * SECOND);
            power::reboot();
        }
        _ => stay("the rescue ended without writing a slot"),
    }
}

/// Each whole line of `pending`, said (and taken out).
fn say_lines(pending: &mut Vec<u8>) {
    while let Some(end) = pending.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = pending.drain(..=end).collect();
        let text = String::from_utf8_lossy(&line[..line.len() - 1]);
        if !text.trim().is_empty() {
            kprintln!("HELIX-RESCUE: {}", text.trim_end());
        }
    }
}

/// Says why, and stays: the machine is off with its button, and nothing restarts by itself.
fn stay(why: &str) -> ! {
    kprintln!("HELIX-RESCUE: {why}. The machine stays here: turn it off with its button");
    loop {
        sched::sleep(3600 * SECOND);
    }
}
