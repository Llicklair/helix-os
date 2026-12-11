//! The boot test of hito N16 (docs/nucleo.md), in the boots kernel/n16.sh makes with the test file
//! n16.boot: a driver of Linux, untouched, as a task. The kernel reads from the sealed disk Ubuntu's
//! 8139cp.ko (D1: its SHA-256, the one in the package), and starts linuxkpi as net.rs starts the
//! RTL8139's driver (net::spawn_driver_with: linuxkpi and the module from the sealed disk, the card
//! in slot 1), with a channel of its own where net would be.
//! What the driver says (its card, its address, its link) is on the serial port, for n16.sh; here,
//! that linuxkpi starts and goes on running.

use alloc::vec::Vec;

use crate::memory::{self, PAGE};
use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::ok;
use crate::{files, immune, net, storage};

const SECOND: u64 = 1_907;
const MODULE: &[u8] = b"/usr/lib/helix/linux/8139cp.ko";
/// D2: the same module with one name it asks for changed (jiffies, jiffiez: kernel/run.sh).
const CHANGED: &[u8] = b"/usr/lib/helix/linux/8139cp-changed.ko";
/// Ubuntu's 8139cp.ko, out of linux-modules-6.8.0-155-generic (kernel/run.sh checks the package's).
const MODULE_SHA256: &[u8; 64] = b"401769e31a6ae9a9d4aadfeafefb620cb3be3d33bc2e737db8efd45565e6e489";
/// In linuxkpi's first argument, as in every network driver's (net-protocol.rs): D3's trespass.
const ROGUE: u64 = 1 << 61;

pub fn boot() -> bool {
    files::get("n16.boot").is_some()
}

/// The whole of a file of the sealed disk, and its frames (to map, or to let go).
fn read(path: &[u8]) -> Option<(Vec<u8>, Vec<u64>)> {
    let (frames, attributes, _) = storage::read_file(path).ok()?;
    let mut bytes = Vec::with_capacity(attributes.size as usize);
    for (i, &frame) in frames.iter().enumerate() {
        let n = (attributes.size as usize).saturating_sub(i * PAGE as usize).min(PAGE as usize);
        bytes.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
    }
    Some((bytes, frames))
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: N16: a driver of Linux, untouched, as a task (kernel/n16.sh)");
    // As the other boots of one piece: the immune engines learned the normal boots' cases, not this.
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("N16", 1, "the driver, untouched", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let Some(device) = net::rtl8139() else {
        r.check("N16", 1, "the driver, untouched", false, format_args!("no RTL8139 on the bus"));
        return;
    };
    let Some((module, module_frames)) = read(MODULE) else {
        r.check("N16", 1, "the driver, untouched", false, format_args!("no {} on the sealed disk", "8139cp.ko"));
        return;
    };
    let digest = crate::sha256::hex(&crate::sha256::hash(&module));
    let same = &digest == MODULE_SHA256;
    r.check(
        "N16",
        1,
        "the driver, untouched",
        same,
        format_args!(
            "/usr/lib/helix/linux/8139cp.ko, {} bytes, SHA-256 {}: Ubuntu's ({})",
            module.len(),
            core::str::from_utf8(&digest).unwrap_or("?"),
            ok(same)
        ),
    );
    storage::drop_file(module_frames);
    // As net.rs starts it (net::spawn_driver_with), with a channel of its own where net would be:
    // nobody takes what it says there.
    let Some(scratch) = crate::ipc::create() else {
        r.check("N16", 3, "isolated", false, format_args!("no room for a channel"));
        return;
    };
    let start = |arg: u64| net::spawn_driver_with(scratch, device, scratch, arg);
    // D2: the module with a name changed does not load: linuxkpi says what it does not give, and
    // ends by itself (exit 1), the driver never run.
    match read(CHANGED) {
        Some((_, frames)) => {
            let ending =
                net::spawn_foreign_with(net::Foreign::Linux, &frames, scratch, device, scratch, 0).map(sched::wait);
            storage::drop_file(frames);
            let refused = matches!(ending, Ok(Some(Ending::Exited(1))));
            r.check(
                "N16",
                2,
                "it asks only for what it is given",
                refused,
                format_args!(
                    "8139cp.ko with jiffies named jiffiez: {} ({})",
                    match &ending {
                        Ok(Some(Ending::Exited(code))) => alloc::format!("linuxkpi exited with {code}"),
                        Ok(Some(_)) => alloc::format!("linuxkpi ended otherwise"),
                        Ok(None) => alloc::format!("did not end"),
                        Err(why) => alloc::format!("not started: {why}"),
                    },
                    ok(refused)
                ),
            );
        }
        None => r.check(
            "N16",
            2,
            "it asks only for what it is given",
            false,
            format_args!("no 8139cp-changed.ko on the disk"),
        ),
    }
    // D3 first: started with ROGUE, once the driver has its registers it reads the byte after their
    // page, and the kernel must stop it there (a page fault), as R1 of N15.
    let rogue = start(ROGUE).map(sched::wait);
    let stopped = matches!(rogue, Ok(Some(Ending::Stopped { vector: 14, .. })));
    r.check(
        "N16",
        3,
        "isolated: what is not its card's",
        stopped,
        format_args!(
            "linuxkpi with ROGUE, reading after its card's registers: {} ({})",
            match &rogue {
                Ok(Some(Ending::Stopped { vector, .. })) => alloc::format!("stopped by vector {vector}"),
                Ok(Some(_)) => alloc::format!("ended otherwise"),
                Ok(None) => alloc::format!("did not end"),
                Err(why) => alloc::format!("not started: {why}"),
            },
            ok(stopped)
        ),
    );
    // D5: the engine of Hélix's own tasks learns while linuxkpi starts and runs the card, as it
    // learns any task.
    immune::learn_within(Personality::Helix, 8_192, 1 << 19);
    let id = match start(0) {
        Ok(id) => id,
        Err(why) => {
            r.check("N16", 3, "isolated", false, format_args!("linuxkpi did not start: {why}"));
            return;
        }
    };
    kprintln!("HELIX-KERNEL: N16: linuxkpi is task {id}, with the RTL8139 (device {device}) and the module");
    // A minute for the driver to find its card, open it and see its link.
    for _ in 0..60 {
        if !sched::running(id) {
            break;
        }
        wait_ticks(SECOND);
    }
    // D5, the rest: trained on what it saw, the engine knows linuxkpi by its own model, and judges
    // it: half a minute more, and nothing above log.
    let learned = immune::watch_from(Personality::Helix, &crate::learning::settings(), 200).is_ok();
    let known = immune::knows(Personality::Helix, "linuxkpi");
    for _ in 0..30 {
        wait_ticks(SECOND);
    }
    let level = immune::level(id);
    let calm = level <= helix_immune::Level::Log;
    r.check(
        "N16",
        5,
        "the immune system learns it and judges it",
        learned && known && calm,
        format_args!(
            "trained ({}); linuxkpi judged by its own model ({}); its level after 30 s of watching: {} ({})",
            ok(learned),
            ok(known),
            level.name(),
            ok(calm)
        ),
    );
    let running = sched::running(id);
    r.check(
        "N16",
        3,
        "isolated",
        running,
        format_args!(
            "linuxkpi, a task of ring 3 with only the RTL8139, still running after a minute ({})",
            ok(running)
        ),
    );
}
