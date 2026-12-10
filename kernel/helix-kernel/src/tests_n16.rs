//! The boot test of hito N16 (docs/nucleo.md), in the boots kernel/n16.sh makes with the test file
//! n16.boot: a driver of Linux, untouched, as a task. The kernel reads from the sealed disk Ubuntu's
//! 8139too.ko (D1: its SHA-256, the one in the package) and linuxkpi, and starts linuxkpi with the
//! RTL8139 of QEMU in slot 0 and the module mapped read-only at KO_AT (kernel/linuxkpi/src/main.rs;
//! above OWNER_PAGE, where the pages a task is started with go).
//! What the driver says (its card, its address, its link) is on the serial port, for n16.sh; here,
//! that linuxkpi starts and goes on running.

use alloc::vec::Vec;

use crate::ipc::{Cap, DEVICE};
use crate::memory::{self, NO_EXECUTE, PAGE, SHARED, USER};
use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::ok;
use crate::{files, immune, pci, storage, task};

const SECOND: u64 = 1_907;
const MODULE: &[u8] = b"/usr/lib/helix/linux/8139too.ko";
const PROGRAM: &[u8] = b"/usr/lib/helix/linuxkpi";
/// Where linuxkpi finds the module (its main.rs): 128 GiB.
const KO_AT: u64 = 0x20_0000_0000;
/// Ubuntu's 8139too.ko, out of linux-modules-6.8.0-155-generic (kernel/run.sh checks the package's).
const MODULE_SHA256: &[u8; 64] = b"70b5a58a994f2cb0c961b19703f949b9d8f551e065abb48d1e674d9f44de478c";
/// In linuxkpi's first argument (its main.rs): D3's trespass.
const ROGUE: u64 = 1 << 63;
const REALTEK: u16 = 0x10ec;
const RTL8139: u16 = 0x8139;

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

/// linuxkpi started with only the RTL8139 (`device`, slot 0) and the module's frames mapped
/// read-only at KO_AT, held once more for it (they go when it ends); its task.
fn start(program: &[u8], module: &[u64], arg: u64, device: u16) -> Result<u64, &'static str> {
    let pages: Vec<(u64, u64, u64)> = module
        .iter()
        .enumerate()
        .map(|(i, &frame)| {
            memory::hold(frame);
            (KO_AT + i as u64 * PAGE, frame, USER | NO_EXECUTE | SHARED)
        })
        .collect();
    let spawned = task::spawn_with("linuxkpi", program, arg, false, &[Cap { channel: device, rights: DEVICE }], &pages);
    if spawned.is_err() {
        for &(_, frame, _) in &pages {
            memory::let_go(frame); // the hold that was for it
        }
    }
    spawned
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
    pci::init();
    let Some(device) = pci::find(REALTEK, RTL8139) else {
        r.check("N16", 1, "the driver, untouched", false, format_args!("no RTL8139 on the bus"));
        return;
    };
    let Some((module, module_frames)) = read(MODULE) else {
        r.check("N16", 1, "the driver, untouched", false, format_args!("no {} on the sealed disk", "8139too.ko"));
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
            "/usr/lib/helix/linux/8139too.ko, {} bytes, SHA-256 {}: Ubuntu's ({})",
            module.len(),
            core::str::from_utf8(&digest).unwrap_or("?"),
            ok(same)
        ),
    );
    let Some((program, program_frames)) = read(PROGRAM) else {
        r.check("N16", 3, "isolated", false, format_args!("no linuxkpi on the sealed disk"));
        return;
    };
    storage::drop_file(program_frames);
    // D3 first: started with ROGUE, once the driver has its registers it reads the byte after their
    // page, and the kernel must stop it there (a page fault), as R1 of N15.
    let rogue = start(&program, &module_frames, module.len() as u64 | ROGUE, device).map(sched::wait);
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
    let spawned = start(&program, &module_frames, module.len() as u64, device);
    storage::drop_file(module_frames);
    let id = match spawned {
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
