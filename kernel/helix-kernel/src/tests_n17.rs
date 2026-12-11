//! The boot test of hito N17 (docs/nucleo.md), in the boots kernel/n17.sh makes with the test file
//! n17.boot: a driver of Windows, untouched, as a task. The kernel reads from the sealed disk
//! virtio-win's netkvm.sys (W1: its SHA-256, the one in the ISO), and starts ndiskpi as net.rs
//! starts the virtio-net's driver when the boot asks for NetKVM (net::spawn_driver_with: ndiskpi
//! and the driver from the sealed disk, the card in slot 1), with a channel of its own where net
//! would be.
//! What the driver does (DriverEntry, its card, its address, its link) is on the serial port, for
//! n17.sh; here, that ndiskpi starts and goes on running.

use alloc::vec::Vec;

use crate::memory::{self, PAGE};
use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::ok;
use crate::{files, immune, net, storage};

const SECOND: u64 = 1_907;
const DRIVER: &[u8] = b"/usr/lib/helix/windows/netkvm.sys";
/// W2: the same driver with the name of one function it imports changed (NdisMSleep, NdisMSleeq:
/// kernel/run.sh).
const CHANGED: &[u8] = b"/usr/lib/helix/windows/netkvm-changed.sys";
/// NetKVM/w10/amd64/netkvm.sys of virtio-win-0.1.302.iso (kernel/run.sh checks the ISO's).
const DRIVER_SHA256: &[u8; 64] = b"d97f7017244cb73017dabfbd1a9648ecc8dc539da7312a31469a299ad6c39316";
/// In ndiskpi's first argument, as in every network driver's (net-protocol.rs): W3's trespass.
const ROGUE: u64 = 1 << 61;

pub fn boot() -> bool {
    files::get("n17.boot").is_some()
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

fn ended(ending: &Result<Option<Ending>, &str>) -> alloc::string::String {
    match ending {
        Ok(Some(Ending::Exited(code))) => alloc::format!("ndiskpi exited with {code}"),
        Ok(Some(Ending::Stopped { vector, .. })) => alloc::format!("stopped by vector {vector}"),
        Ok(Some(_)) => alloc::format!("ndiskpi ended otherwise"),
        Ok(None) => alloc::format!("did not end"),
        Err(why) => alloc::format!("not started: {why}"),
    }
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: N17: a driver of Windows, untouched, as a task (kernel/n17.sh)");
    // As the other boots of one piece: the immune engines learned the normal boots' cases, not this.
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("N17", 1, "the driver, untouched", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let Some(device) = net::virtio_net() else {
        r.check("N17", 1, "the driver, untouched", false, format_args!("no virtio-net on the bus"));
        return;
    };
    let Some((driver, frames)) = read(DRIVER) else {
        r.check("N17", 1, "the driver, untouched", false, format_args!("no netkvm.sys on the sealed disk"));
        return;
    };
    let digest = crate::sha256::hex(&crate::sha256::hash(&driver));
    let same = &digest == DRIVER_SHA256;
    r.check(
        "N17",
        1,
        "the driver, untouched",
        same,
        format_args!(
            "/usr/lib/helix/windows/netkvm.sys, {} bytes, SHA-256 {}: virtio-win's ({})",
            driver.len(),
            core::str::from_utf8(&digest).unwrap_or("?"),
            ok(same)
        ),
    );
    storage::drop_file(frames);
    // As net.rs starts it (net::spawn_driver_with), with a channel of its own where net would be:
    // nobody takes what it says there.
    let Some(scratch) = crate::ipc::create() else {
        r.check("N17", 3, "isolated", false, format_args!("no room for a channel"));
        return;
    };
    let start = |arg: u64| net::spawn_driver_with(scratch, device, scratch, arg);
    // W2: the driver with a name changed does not load: ndiskpi says what it does not give, and
    // ends by itself (exit 1), the driver never run.
    match read(CHANGED) {
        Some((_, frames)) => {
            let ending =
                net::spawn_foreign_with(net::Foreign::Windows, &frames, scratch, device, scratch, 0).map(sched::wait);
            storage::drop_file(frames);
            let refused = matches!(ending, Ok(Some(Ending::Exited(1))));
            r.check(
                "N17",
                2,
                "it asks only for what it is given",
                refused,
                format_args!("netkvm.sys with NdisMSleep named NdisMSleeq: {} ({})", ended(&ending), ok(refused)),
            );
        }
        None => r.check(
            "N17",
            2,
            "it asks only for what it is given",
            false,
            format_args!("no netkvm-changed.sys on the disk"),
        ),
    }
    // W3 first: started with ROGUE, once the driver has its registers it reads the byte after their
    // page, and the kernel must stop it there (a page fault), as R1 of N15.
    let rogue = start(ROGUE).map(sched::wait);
    let stopped = matches!(rogue, Ok(Some(Ending::Stopped { vector: 14, .. })));
    r.check(
        "N17",
        3,
        "isolated: what is not its card's",
        stopped,
        format_args!("ndiskpi with ROGUE, reading after its card's registers: {} ({})", ended(&rogue), ok(stopped)),
    );
    // W5: the engine of Hélix's own tasks learns while ndiskpi starts and runs the card, as it
    // learns any task.
    immune::learn_within(Personality::Helix, 8_192, 1 << 19);
    let id = match start(0) {
        Ok(id) => id,
        Err(why) => {
            r.check("N17", 3, "isolated", false, format_args!("ndiskpi did not start: {why}"));
            return;
        }
    };
    kprintln!("HELIX-KERNEL: N17: ndiskpi is task {id}, with the virtio-net (device {device}) and NetKVM");
    // A minute for the driver to start, take its card and see its link.
    for _ in 0..60 {
        if !sched::running(id) {
            break;
        }
        wait_ticks(SECOND);
    }
    // W5, the rest: trained on what it saw, the engine knows ndiskpi by its own model, and judges
    // it: half a minute more, and nothing above log.
    let learned = immune::watch_from(Personality::Helix, &crate::learning::settings(), 200).is_ok();
    let known = immune::knows(Personality::Helix, "ndiskpi");
    for _ in 0..30 {
        wait_ticks(SECOND);
    }
    let level = immune::level(id);
    let calm = level <= helix_immune::Level::Log;
    r.check(
        "N17",
        5,
        "the immune system learns it and judges it",
        learned && known && calm,
        format_args!(
            "trained ({}); ndiskpi judged by its own model ({}); its level after 30 s of watching: {} ({})",
            ok(learned),
            ok(known),
            level.name(),
            ok(calm)
        ),
    );
    let running = sched::running(id);
    r.check(
        "N17",
        3,
        "isolated",
        running,
        format_args!(
            "ndiskpi, a task of ring 3 with only the virtio-net, still running after a minute ({})",
            ok(running)
        ),
    );
}
