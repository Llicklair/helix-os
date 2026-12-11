//! B1 (docs/ampliacion.md): the system boot, the one a person uses. A boot with no boot file is
//! still the boot test of N1 to N11 (kernel/run.sh); the system boot is the one whose boot
//! partition has `\HELIX\PROGRAMS\system.boot`, the file an installed system carries (I1 writes
//! it), not a test's. The kernel shows its boot screen (bootscreen.rs), starts the disk, the
//! input and the accounts (U2), turns the consoles on (consoles.rs: the screen and the input are
//! the system's account's), and starts the system: helix-launch with its desktop, as the system's
//! account (`system::start_desktop`), which starts helix-display and helix-session (L1); and
//! helix-term stays behind. Then it stays, for as long as the machine runs.

use crate::sched::Personality;
use crate::tests::wait_ticks;
use crate::{accounts, bootscreen, consoles, files, immune, input, learning, storage, system};

/// `helix-system` (kernel/accounts.py): the system's own account, whose the services of the
/// system boot are. Not a person, and nobody enters as it.
pub const SYSTEM_ACCOUNT: u32 = 999;
/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Whether this is the system boot.
pub fn boot() -> bool {
    files::get("system.boot").is_some()
}

/// What the system boot does (the same in the tests of B1, L1 and U2): false, and the boot
/// screen saying why, if the kernel could not.
pub fn bring_up() -> bool {
    bring_up_with(false)
}

/// `bring_up`; with `immune`, as in the boot a person uses (N14.3): the immune system watches
/// with what this machine learned, or learns it, from before the first service starts, so that
/// the services' start is part of the self. The tests of B1, L1 and U2 keep their engines off.
fn bring_up_with(immune: bool) -> bool {
    bootscreen::show();
    // As in the system's other boots: the immune engines learned the boot tests' cases, not this.
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        bootscreen::failed(&alloc::format!("The disk did not start: {why}"));
        return false;
    }
    let mut ready = false;
    for _ in 0..12_000 {
        if storage::report().is_some() {
            ready = true;
            break;
        }
        wait_ticks(10);
    }
    if !ready {
        bootscreen::failed("The disk did not answer");
        return false;
    }
    let data = if storage::data_volume() { "with its data volume" } else { "with no data volume" };
    bootscreen::step(1, &alloc::format!("the disk, {data}"));
    let keyboards = input::start();
    let mut waited = 0;
    while !input::exists(0) && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    bootscreen::step(2, &alloc::format!("the input, {keyboards:?}"));
    accounts::start();
    if immune {
        law();
        learning::start();
    }
    consoles::enable(SYSTEM_ACCOUNT);
    match system::start_desktop() {
        Ok(id) => bootscreen::step(3, &alloc::format!("the system, helix-launch is process {id}")),
        Err(why) => {
            bootscreen::failed(&alloc::format!("The system did not start: {why}"));
            return false;
        }
    }
    true
}

/// N14: the law of the boot a person uses, /etc/helix/law of the sealed disk, from before the first
/// service. It needs no learning: it holds from the first moment. A law that does not parse is
/// said, and none is set: the law does not fail silently (helix-policy).
fn law() {
    let Ok((frames, attributes, _)) = storage::read_file(b"/etc/helix/law") else {
        kprintln!("HELIX-KERNEL: law: the sealed disk has no /etc/helix/law");
        return;
    };
    let mut text = alloc::vec::Vec::with_capacity(attributes.size as usize);
    for (i, &frame) in frames.iter().enumerate() {
        let n = (attributes.size as usize).saturating_sub(i * 4096).min(4096);
        text.extend_from_slice(unsafe { core::slice::from_raw_parts(crate::memory::virt(frame), n) });
    }
    storage::drop_file(frames);
    match core::str::from_utf8(&text).map_err(|_| "it is not UTF-8").and_then(immune::set_law) {
        Ok(rules) => kprintln!("HELIX-KERNEL: law: /etc/helix/law, {rules} rules, from the first service on"),
        Err(why) => kprintln!("HELIX-KERNEL: law: /etc/helix/law: {why}; no law is set"),
    }
}

pub fn run() -> ! {
    kprintln!("HELIX-KERNEL: the system boot (docs/ampliacion.md, B1)");
    bring_up_with(true);
    // N19: on a disk with two slots, a version on trial is marked good once it came up well; if it
    // does not (also if its system could not even start), the machine restarts, and the loader
    // counts the try.
    crate::slots::watch_boot();
    loop {
        wait_ticks(60 * SECOND);
    }
}
