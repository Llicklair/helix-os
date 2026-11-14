//! The boot test of A1 (docs/ampliacion.md): installed programs, which run when the person
//! approves them, in the two boots kernel/a1.sh makes of one data volume (the boot file a1.boot
//! says which; a1.sha the SHA-256 the host worked out of /tmp/lc, a copy of linux-check with a
//! byte more). QEMU's virtio keyboard and QMP play the person (kernel/a1.py), when the boot says
//! "HELIX-A1: approve N".

use alloc::format;
use alloc::string::{String, ToString};

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, person, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Which boot of kernel/a1.sh this is, if it is one.
pub fn boot() -> Option<u32> {
    let (text, _) = files::get("a1.boot")?;
    core::str::from_utf8(text).ok()?.trim().parse().ok()
}

/// What `command` writes, out and error, as `sh -c` in a process the kernel starts (helix's),
/// to the serial port too.
fn out(command: &str) -> String {
    let ran = sh(command);
    let mut text = String::from_utf8_lossy(&ran.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&ran.stderr));
    for line in text.lines() {
        kprintln!("HELIX-A1: {line}");
    }
    text
}

/// Asks the person to approve proposal `id` (kernel/a1.py presses Ctrl+Alt+H, A and Esc), and
/// waits until they did: whether it is approved.
fn approve(id: u32) -> bool {
    kprintln!("HELIX-A1: approve {id}");
    let wanted = format!("proposal {id} program approved");
    for _ in 0..240 {
        if String::from_utf8_lossy(&person::listing()).contains(&wanted) {
            return true;
        }
        wait_ticks(SECOND / 2);
    }
    false
}

pub fn run(r: &mut Report, boot: u32) {
    kprintln!("HELIX-KERNEL: A1: programs the person approves, boot {boot} (docs/ampliacion.md, kernel/a1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("A1", 1, "not approved, not run", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let keyboards = input::start();
    let mut waited = 0;
    while !input::exists(0) && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    kprintln!("HELIX-A1: input {keyboards:?}, the data volume: {}", ok(storage::data_volume()));
    let ana = "/usr/bin/linux-check entra ana puerta-ana";
    if boot == 2 {
        // What ana copied in boot 1, approved then; and something nobody approved.
        let kept = out(&format!("{ana} /home/ana/lc now"));
        let other = out("cp /usr/bin/linux-check /tmp/lc2 && echo z >> /tmp/lc2 && /tmp/lc2 now; echo exit $?");
        let refused = other.contains("Permission denied") && other.contains("exit 126");
        r.check(
            "A1",
            1,
            "not approved, not run",
            refused,
            format_args!(
                "/tmp/lc2, a copy of linux-check with another byte, which nobody approved: refused ({})",
                ok(refused)
            ),
        );
        let runs = kept.contains("/home/ana/lc now says") && !kept.contains("errno");
        r.check(
            "A1",
            5,
            "kept across boots",
            runs,
            format_args!("ana's copy, approved in boot 1, runs in boot 2 without approving it again ({})", ok(runs)),
        );
        kprintln!("HELIX-A1: done");
        return;
    }

    // 1. Not on the sealed disk, and nobody approved it.
    let first = out("cp /usr/bin/linux-check /tmp/lc && echo x >> /tmp/lc && /tmp/lc now; echo exit $?");
    let refused = first.contains("Permission denied") && first.contains("exit 126");
    r.check(
        "A1",
        1,
        "not approved, not run",
        refused,
        format_args!("/tmp/lc, a copy of linux-check with a byte more: refused ({})", ok(refused)),
    );

    // 2. Proposed: the kernel reads it as helix may, and says its SHA-256.
    let expected = files::get("a1.sha").map(|(t, _)| String::from_utf8_lossy(t).trim().to_string()).unwrap_or_default();
    let proposed = out("printf 'program /tmp/lc\\nto try A1\\n' > /dev/helix/proposals && echo proposed");
    let listed = String::from_utf8_lossy(&person::listing()).into_owned();
    for line in listed.lines() {
        kprintln!("HELIX-A1: {line}");
    }
    let said = !expected.is_empty() && listed.contains(&format!("text sha256 {expected}"));
    let unreadable = out(&format!(
        "{ana} /usr/bin/busybox sh -c 'mkdir -p /home/ana && cp /tmp/lc /home/ana/lc && sync && ls -l /home/ana/lc'; \
         printf 'program /home/ana/lc\\nnot mine\\n' > /dev/helix/proposals; echo exit $?"
    ));
    // BusyBox's printf says nothing of a failed write: its status, and no such proposal.
    let not_mine = unreadable.contains("exit 1")
        && !String::from_utf8_lossy(&person::listing()).contains("text path /home/ana/lc");
    r.check("A1", 2, "proposed, as the kernel read it", proposed.contains("proposed") && said && not_mine, format_args!(
        "helix's proposal of /tmp/lc says the SHA-256 the host worked out, {expected} ({}); one of a file of ana's, which helix may not read, refused ({})",
        ok(said), ok(not_mine)));

    // 3. Approved, it runs; ana's copy too. A library, approved, loads.
    let approved = approve(1);
    let runs = out("/tmp/lc now; echo exit $?");
    let anas = out(&format!("{ana} /home/ana/lc now"));
    let lib = "mkdir -p /tmp/lib && cp /lib/x86_64-linux-gnu/libc.so.6 /tmp/lib/ && echo x >> /tmp/lib/libc.so.6";
    let before = out(&format!("{lib} && LD_LIBRARY_PATH=/tmp/lib /usr/bin/true; echo exit $?"));
    out("printf 'program /tmp/lib/libc.so.6\\nits library\\n' > /dev/helix/proposals");
    let lib_approved = approve(2);
    let after = out("LD_LIBRARY_PATH=/tmp/lib /usr/bin/true; echo exit $?");
    let ran = approved && runs.contains("exit 0") && anas.contains("/home/ana/lc now says") && !anas.contains("errno");
    let loaded = !before.contains("exit 0") && lib_approved && after.contains("exit 0");
    r.check("A1", 3, "approved, it runs", ran && loaded, format_args!(
        "approved by the person ({}), /tmp/lc runs, and ana's copy of it too ({}); a copy of libc with a byte more, refused before and loaded once approved ({})",
        ok(approved), ok(ran), ok(loaded)));

    // 4. A byte more: another content, not approved.
    let changed = out("echo y >> /tmp/lc && /tmp/lc now; echo exit $?");
    let refused = changed.contains("Permission denied") && changed.contains("exit 126");
    r.check(
        "A1",
        4,
        "changed, it does not run",
        refused,
        format_args!("/tmp/lc with another byte: refused ({})", ok(refused)),
    );
    kprintln!("HELIX-A1: done");
}
