//! The boot test of mejora 10 (docs/nucleo.md): profiles of what each program may do, as
//! macOS's sandbox. In the normal boots, with the sealed disk: /usr/bin/caja (linux-check by
//! another name) has the profile of kernel/profiles.txt (/etc/helix/profiles), and BusyBox's sh
//! starts it, and /usr/bin/linux-check, the same file without a profile. Two whole rounds: the
//! second, for health (P5).

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::sched::{self, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{heap, immune, memory, profiles, storage, task, tests9};

/// About a second, in timer ticks (linux.rs: 524 288 ns each).
const SECOND: u64 = 1_907;

const NAMES: [&str; 6] = [
    "denied by default, in the files",
    "inherited, and no way out",
    "sockets and signals",
    "in the sealed system, and under the law",
    "the others as before, and no leaks",
    "measured",
];

/// The profiles of the sealed disk, the same file (P4 c puts them back).
const PROFILES: &str = include_str!("../../profiles.txt");
/// A text of profiles that does not parse (P4 c).
const BROKEN: &str = "/usr/bin/caja\n    leer /disk/dir\n";

/// What `caja files` says with its profile (P1), and without one: every act `ok`.
const DENIED_FILES: &str = "read /disk/dir/a.txt: ok
list /disk/dir: ok
make /tmp/caja: ok
create /tmp/caja/f: ok
rename /tmp/caja/f /tmp/caja/g: ok
remove /tmp/caja/g: ok
read /disk/etc/os-release: error 13 EACCES
stat /disk/etc/os-release: error 13 EACCES
list /disk: error 13 EACCES
create /tmp/fuera: error 13 EACCES
link /tmp/caja/l to /disk/etc/os-release: ok
read /tmp/caja/l: error 13 EACCES";

/// The same lines, all `ok`.
fn all_ok(lines: &str) -> String {
    let mut out = String::new();
    for line in lines.lines() {
        let act = line.rsplit_once(": ").map_or(line, |(a, _)| a);
        out += act;
        out += ": ok\n";
    }
    String::from(out.trim_end())
}

/// What one whole round found: each criterion's verdict and what was said of it, and the
/// measure (cycles of an open and close of /disk/dir/a.txt, with the profile and without).
struct Round {
    verdicts: [(bool, String); 4],
    with: u64,
    without: u64,
}

/// The cycles `abre` says each open and close took.
fn cycles_of(out: &str) -> u64 {
    out.rsplit_once(", ").and_then(|(_, c)| c.strip_suffix(" cycles each")).and_then(|c| c.parse().ok()).unwrap_or(0)
}

/// Waits up to `seconds` until `script` says `yes`.
fn until(script: &str, seconds: u64) -> bool {
    let mut waited = 0;
    while waited < seconds * SECOND {
        if sh(script).stdout == b"yes\n" {
            return true;
        }
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    false
}

/// Ends Linux task `id` and frees it.
fn end(id: u64) {
    sh(&alloc::format!("kill -9 {id}"));
    sched::wait_full(id);
}

fn round() -> Round {
    sh("rm -rf /tmp/caja /tmp/fuera /tmp/fuera.sock");
    let denied_before = profiles::DENIED.load(Ordering::Relaxed);

    // --- P1 denied by default, in the files.
    let with = sh("/usr/bin/caja caja files");
    let without = sh("/usr/bin/linux-check caja files");
    let denied = profiles::DENIED.load(Ordering::Relaxed) - denied_before;
    let p1 = text(&with.stdout) == DENIED_FILES && text(&without.stdout) == all_ok(DENIED_FILES) && denied >= 5;
    let p1_said = alloc::format!(
        "as caja: {:?}; as linux-check: {:?}; {denied} denial(s) told",
        text(&with.stdout).replace('\n', "; "),
        text(&without.stdout).replace('\n', "; ")
    );

    // --- P2 inherited, and no way out.
    let child = sh("/usr/bin/caja caja fork");
    let shell = sh("/usr/bin/caja caja run /bin/sh -c 'cat /disk/etc/os-release; echo $?'");
    let sort = sh("/usr/bin/caja caja run /usr/bin/sort --version");
    let again = sh("/usr/bin/caja caja run /usr/bin/caja caja read /disk/etc/os-release");
    let child_ok = text(&child.stdout) == "its child, read /disk/etc/os-release: error 13 EACCES";
    let shell_ok = text(&shell.stdout) == "1" && text(&shell.stderr).contains("Permission denied");
    let sort_ok = text(&sort.stdout) == "run /usr/bin/sort: error 13 EACCES";
    let again_ok = text(&again.stdout) == "read /disk/etc/os-release: error 13 EACCES";
    let p2 = child_ok && shell_ok && sort_ok && again_ok;
    let p2_said = alloc::format!(
        "fork: {:?} ({}); /bin/sh from caja, `cat /disk/etc/os-release`: {:?} out, {:?} said ({}); /usr/bin/sort: {:?} ({}); caja run again: {:?} ({})",
        text(&child.stdout),
        ok(child_ok),
        text(&shell.stdout),
        text(&shell.stderr),
        ok(shell_ok),
        text(&sort.stdout),
        ok(sort_ok),
        text(&again.stdout),
        ok(again_ok)
    );

    // --- P3 sockets and signals.
    let listener = task::spawn_from_disk(
        b"/usr/bin/linux-check",
        &[b"linux-check", b"escucha", b"/tmp/fuera.sock", b"20"],
        &[b"HOME=/", b"PATH=/bin"],
        Vec::new(),
    );
    let listening = listener.is_ok() && until("test -S /tmp/fuera.sock && echo yes", 10);
    let socks = sh("/usr/bin/caja caja sockets /tmp/fuera.sock");
    let plain = sh("/usr/bin/linux-check caja sockets /tmp/fuera.sock");
    if let Ok(id) = listener {
        end(id);
    }
    let sleeper = task::spawn_from_disk(b"/usr/bin/busybox", &[b"sleep", b"30"], &[b"PATH=/bin"], Vec::new());
    let (signals, alive) = match sleeper {
        Ok(id) => {
            let said = sh(&alloc::format!("/usr/bin/caja caja signal {id}"));
            let alive = sched::reap_full(id).is_none();
            end(id);
            (said, alive)
        }
        Err(_) => (sh("echo the sleeper did not start"), false),
    };
    let socks_ok = text(&socks.stdout)
        == "listen at /tmp/caja/s: ok\nconnect to /tmp/caja/s: ok\nconnect to /tmp/fuera.sock: error 13 EACCES"
        && text(&plain.stdout).ends_with("connect to /tmp/fuera.sock: ok");
    let signals_ok =
        text(&signals.stdout) == "signal to its child: ok\nsignal to another process: error 1 EPERM" && alive;
    let p3 = listening && socks_ok && signals_ok;
    let p3_said = alloc::format!(
        "a linux-check listening at /tmp/fuera.sock ({}); as caja: {:?}; as linux-check, the last: {:?} ({}); signals as caja: {:?}, and the other process still alive ({})",
        ok(listening),
        text(&socks.stdout).replace('\n', "; "),
        text(&plain.stdout).lines().last().unwrap_or(""),
        ok(socks_ok),
        text(&signals.stdout).replace('\n', "; "),
        ok(signals_ok)
    );

    // --- P4 (a) on the sealed disk; (b) under the law; (c) a text that does not parse.
    let read: Vec<String> =
        profiles::programs().iter().map(|p| String::from(core::str::from_utf8(p).unwrap_or("?"))).collect();
    let write = sh("echo x > /etc/helix/profiles");
    let sealed = read == ["/usr/bin/caja"] && text(&write.stderr).contains("Read-only file system");
    let law_rule = "caja cannot read /disk/dir/a.txt";
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let _ = immune::set_law(law_rule);
    let law = sh("/usr/bin/caja caja read /disk/dir/a.txt");
    let told = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks;
    let _ = immune::set_law("");
    let law_ok = text(&law.stdout) == "read /disk/dir/a.txt: error 13 EACCES" && told >= 1;
    let broken = profiles::set(BROKEN);
    let refused = sh("/usr/bin/caja caja read /disk/dir/a.txt; echo $?");
    let others = sh("/usr/bin/linux-check caja read /disk/dir/a.txt");
    let good = profiles::set(PROFILES);
    let back = sh("/usr/bin/caja caja read /disk/dir/a.txt");
    let closed = broken.is_err()
        && text(&refused.stdout) == "126"
        && text(&refused.stderr).contains("Permission denied")
        && text(&others.stdout) == "read /disk/dir/a.txt: ok"
        && good == Ok(1)
        && text(&back.stdout) == "read /disk/dir/a.txt: ok";
    let p4 = sealed && law_ok && closed;
    let p4_said = alloc::format!(
        "(a) profiles read: {read:?}; writing {}: {:?} ({}); (b) with \"{law_rule}\", caja: {:?}, {told} block(s) told ({}); (c) a text that does not parse ({broken:?}): caja {:?} out, {:?} said; linux-check: {:?}; the good text again ({good:?}): caja {:?} ({})",
        profiles::PATH,
        text(&write.stderr),
        ok(sealed),
        text(&law.stdout),
        ok(law_ok),
        text(&refused.stdout),
        text(&refused.stderr),
        text(&others.stdout),
        text(&back.stdout),
        ok(closed)
    );

    // --- P6 measured: an open and close, with the profile and without.
    let with = sh("/usr/bin/caja abre 1000 /disk/dir/a.txt");
    let without = sh("/usr/bin/linux-check abre 1000 /disk/dir/a.txt");
    sh("rm -rf /tmp/caja /tmp/fuera /tmp/fuera.sock");
    Round {
        verdicts: [(p1, p1_said), (p2, p2_said), (p3, p3_said), (p4, p4_said)],
        with: cycles_of(text(&with.stdout)),
        without: cycles_of(text(&without.stdout)),
    }
}

pub fn run(r: &mut Report) {
    if !storage::started() {
        for n in 1..=6 {
            r.check("M10", n, NAMES[n as usize - 1], false, format_args!("the disk did not start (N5)"));
        }
        return;
    }
    immune::stop(Personality::Linux);
    let before = r.failed();
    let one = round();
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let layer_before = tests9::layer();
    // Of the second round, only its verdict and measures are kept, on the stack: what it said
    // is let go before the heap is measured, as the first's was taken before.
    let two = {
        let t = round();
        (t.verdicts.iter().all(|v| v.0), t.with, t.without)
    };
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let layer_after = tests9::layer();
    let (tasks, unreaped) = sched::linux_tasks();
    for (i, (fine, said)) in one.verdicts.iter().enumerate() {
        r.check("M10", i as u32 + 1, NAMES[i], *fine, format_args!("{said}"));
    }
    let healthy = frames_after == frames_before
        && heap_after == heap_before
        && layer_after == layer_before
        && tasks == 0
        && unreaped == 0;
    r.check("M10", 5, NAMES[4], !before && two.0 && healthy, format_args!(
        "N1 to N11 and mejora 9 in this boot, before it, all passed ({}); a second whole round of P1 to P4 ({}): free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes, the file server's layer {layer_before:?} -> {layer_after:?}, Linux tasks left {tasks} running and {unreaped} not reaped ({})",
        ok(!before), ok(two.0), ok(healthy)));
    r.check("M10", 6, NAMES[5], one.with > 0 && one.without > 0, format_args!(
        "in cycles, an open and close of /disk/dir/a.txt by `abre`: with caja's profile {} (the second round's: {}), without one {} ({}); Linux's side, with Landlock, by kernel/run.sh, this emulated machine",
        one.with, two.1, one.without, two.2));
}
