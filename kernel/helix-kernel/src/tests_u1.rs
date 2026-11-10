//! The boot test of U1 (docs/ampliacion.md): users, in the boots kernel/u1.sh makes (the boot
//! file u1.boot says which), with the sealed system, the data volume of V1 (with /ana, ana's and
//! 0700), QEMU's virtio keyboard, the screen and its QMP, which plays the person at helix-term.
//! The kernel starts the disk, the keyboard and the system (helix-launch, which keeps helix-term
//! alive). Here, before the person: entering by /dev/helix/login with a wrong password and with
//! the right one (`linux-check entra`), and that each one's files are theirs. Then the boot says
//! "HELIX-U1: ready", kernel/u1.py logs in on the screen, and says it is done with /tmp/u1.done.

use alloc::format;
use alloc::string::String;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, storage, system};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Which boot of kernel/u1.sh this is, if it is one.
pub fn boot() -> Option<u32> {
    let (text, _) = files::get("u1.boot")?;
    core::str::from_utf8(text).ok()?.trim().parse().ok()
}

/// What `command` writes, as `sh -c` in a process the kernel starts (helix's).
fn out(command: &str) -> String {
    let ran = sh(command);
    let mut text = String::from_utf8_lossy(&ran.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&ran.stderr));
    text
}

pub fn run(r: &mut Report, boot: u32) {
    kprintln!("HELIX-KERNEL: U1: users, boot {boot} (docs/ampliacion.md, kernel/u1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("U1", 1, "entering", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    // Entering: a wrong password, and the right one.
    let wrong = out("/usr/bin/linux-check entra ana mal");
    let right = out("/usr/bin/linux-check entra ana puerta-ana");
    for line in wrong.lines().chain(right.lines()) {
        kprintln!("HELIX-U1: {line}");
    }
    let refused =
        wrong.contains("U1 entra ana: errno 13") && wrong.contains("now (1000, 1000, 1000) (1000, 1000, 1000)");
    let entered = right.contains("U1 entra ana: done")
        && right.contains("now (1001, 1001, 1001) (1001, 1001, 1001), groups [1001]");
    r.check(
        "U1",
        1,
        "entering",
        refused && entered,
        format_args!(
            "with a wrong password, EACCES and still helix ({}); with ana's, ana's ids and group ({})",
            ok(refused),
            ok(entered)
        ),
    );

    // Each one's files: helix's 0600, which ana may not read; ana's home, which helix may not list.
    let made = out("echo secreto > /tmp/de-helix && chmod 600 /tmp/de-helix && ls -l /tmp/de-helix");
    let ana_reads = out("/usr/bin/linux-check entra ana puerta-ana /usr/bin/busybox cat /tmp/de-helix");
    let helix_lists = out("ls /home/ana; echo end");
    for line in made.lines().chain(ana_reads.lines()).chain(helix_lists.lines()) {
        kprintln!("HELIX-U1: {line}");
    }
    let theirs = made.contains("-rw-------")
        && ana_reads.contains("Permission denied")
        && !ana_reads.contains("secreto")
        && helix_lists.contains("Permission denied");
    r.check(
        "U1",
        2,
        "each one's files",
        theirs,
        format_args!(
            "helix's /tmp/de-helix, 0600: ana may not read it; ana's /home/ana, 0700: helix may not list it ({})",
            ok(theirs)
        ),
    );

    // The person, on the screen.
    let keyboards = input::start();
    let mut waited = 0;
    while !input::exists(0) && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let started = system::start();
    let mut log = String::new();
    for _ in 0..360 {
        log = out("cat /tmp/helix/log/consola.log");
        if log.contains("helix-term: ready") {
            break;
        }
        wait_ticks(SECOND / 2);
    }
    kprintln!(
        "HELIX-U1: input {keyboards:?}, the system {started:?}, helix-term ready: {}",
        ok(log.contains("helix-term: ready"))
    );
    kprintln!("HELIX-U1: ready");
    let mut done = false;
    for _ in 0..1200 {
        if out("test -f /tmp/u1.done && echo yes").contains("yes") {
            done = true;
            break;
        }
        wait_ticks(SECOND / 2);
    }
    let said = format!("the person ended at the screen: {}; kernel/u1.sh says what it saw", ok(done));
    r.check("U1", 3, "on the screen", done, format_args!("{said}"));
}
