//! A boot for a person to look at and use, not a test (kernel/preview.sh): the boot file
//! preview.boot. The kernel starts the disk (and the data volume of V1, if there is one), the
//! keyboard and the mouse, and then either the system (helix-launch, with helix-term and its
//! login on the screen) or, if the file says "desktop", Hélix's desktop as hito N13 runs it
//! (/usr/share/helix/desktop.sh: helix-display, ui/serve.py and helix-kiosk). Then it stays, for
//! as long as the machine runs. Nothing here passes or fails.

use crate::sched::Personality;
use crate::tests::wait_ticks;
use crate::tests_m7::sh;
use crate::{files, immune, input, storage, system};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Whether this is the boot of kernel/preview.sh.
pub fn boot() -> bool {
    files::get("preview.boot").is_some()
}

pub fn run() -> ! {
    kprintln!("HELIX-KERNEL: preview: the system, for a person to use (kernel/preview.sh)");
    // As in the system's own boots: the immune engines learned the boot tests' cases, not this.
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    match storage::start() {
        Ok(()) => {
            for _ in 0..12_000 {
                if storage::report().is_some() {
                    break;
                }
                wait_ticks(10);
            }
        }
        Err(why) => kprintln!("HELIX-PREVIEW: the disk did not start: {why}"),
    }
    let keyboards = input::start();
    let mut waited = 0;
    while !input::exists(0) && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let desktop = files::get("preview.boot").is_some_and(|(t, _)| t.starts_with(b"desktop"));
    let data = if storage::data_volume() { "there" } else { "not there" };
    if desktop {
        kprintln!("HELIX-PREVIEW: ready: input {keyboards:?}, the data volume {data}; the desktop starts");
        let ran = sh("sh /usr/share/helix/desktop.sh");
        for line in core::str::from_utf8(&ran.stdout).unwrap_or("").lines() {
            kprintln!("HELIX-PREVIEW: {line}");
        }
        kprintln!("HELIX-PREVIEW: the desktop ended ({:?})", ran.ending);
    } else {
        let started = system::start();
        kprintln!("HELIX-PREVIEW: ready: input {keyboards:?}, the data volume {data}, the system {started:?}");
    }
    loop {
        wait_ticks(60 * SECOND);
    }
}
