//! The boot test of hito N8 (docs/nucleo.md): Linux threads and local sockets. BusyBox's sh
//! (a boot file) runs Ubuntu's sort with glibc's threads, and linux-check (from the disk) with
//! musl's threads and AF_UNIX sockets. Each case writes one line that kernel/run.sh compares
//! with Linux.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::sched::{self, Ending};
use crate::tests::{Report, wait_ticks};
use crate::{arch, files, futex, heap, immune, memory, processes, storage, task};

mod cases {
    include!("../../thread-cases.rs");
}

/// How a program ended and what it wrote, as in tests7.rs.
struct Ran {
    ending: Option<Ending>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Ran {
    fn code(&self) -> u64 {
        match self.ending {
            Some(Ending::Exited(code)) => code,
            Some(Ending::Signaled(sig)) => 256 + sig as u64,
            Some(Ending::Stopped { vector, .. }) => 256 + vector,
            Some(Ending::Ended) => 300,
            None => 999,
        }
    }
}

fn finish(started: Result<u64, &'static str>, what: &str) -> Ran {
    let id = match started {
        Ok(id) => id,
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `{what}`: {why}");
            return Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() };
        }
    };
    match sched::wait_full(id) {
        Some((ending, Some(p))) => Ran { ending: Some(ending), stdout: p.stdout, stderr: p.stderr },
        Some((ending, None)) => Ran { ending: Some(ending), stdout: Vec::new(), stderr: Vec::new() },
        None => Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() },
    }
}

/// A boot file, a Linux program, started with `argv`, N4's environment and no input.
fn start(name: &'static str, argv: &[&[u8]]) -> Result<u64, &'static str> {
    let (elf, phys) = files::get(name).ok_or("no such boot file")?;
    task::spawn_linux(name, elf, Some(phys), None, argv, cases::ENV, Vec::new())
}

fn boot_file(name: &'static str, argv: &[&[u8]]) -> Ran {
    finish(start(name, argv), name)
}

/// Case `n` of thread-cases.rs, run; with `tell`, its line on the serial port.
fn case(n: usize, tell: bool) -> Ran {
    let ran = boot_file("busybox", &[b"sh", b"-c", cases::SCRIPTS[n - 1].as_bytes()]);
    if tell {
        let mut line = String::new();
        let _ = cases::line(n, ran.code(), &ran.stdout, &ran.stderr, &mut line);
        kprintln!("{line}");
    }
    ran
}

fn text(bytes: &[u8]) -> &str {
    core::str::from_utf8(bytes).unwrap_or("?").trim_end()
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

pub fn run(r: &mut Report) {
    if !storage::started() {
        for n in 1..=6 {
            r.check("N8", n, "Linux threads and local sockets", false, format_args!("the disk did not start (N5)"));
        }
        return;
    }

    // --- N8.1 and N8.2: the cases, with the threads each made, and none left after it.
    let mut ran = Vec::new();
    let mut made = Vec::new();
    let mut left = Vec::new();
    for n in 1..=cases::SCRIPTS.len() {
        let before = processes::THREADS_MADE.load(Ordering::Relaxed);
        ran.push(case(n, true));
        made.push(processes::THREADS_MADE.load(Ordering::Relaxed) - before);
        let (running, unreaped) = sched::linux_tasks();
        left.push(running + unreaped);
    }
    let threads = made[..4].iter().all(|&m| m >= 1) && left.iter().all(|&l| l == 0);
    r.check("N8", 1, "threads", threads, format_args!(
        "threads the kernel counted in each case: {made:?} (cases 1 to 3, Ubuntu's sort with glibc's threads; 4, linux-check with musl's); Linux tasks left after each: {left:?}"));
    let exited = ran.iter().filter(|r| matches!(r.ending, Some(Ending::Exited(_)))).count();
    r.check("N8", 2, "the same as Linux", exited == cases::SCRIPTS.len(), format_args!(
        "{exited} of {} cases of `sh -c` ran and exited; their lines (HELIX-MT 1-{}) are compared byte for byte with Linux 6.8, with the same tree as its root, by kernel/run.sh",
        cases::SCRIPTS.len(), cases::SCRIPTS.len()));

    // --- N8.3 local sockets.
    let sockets = &ran[4];
    let lines = text(&sockets.stdout).lines().count();
    let all_yes = lines > 0 && text(&sockets.stdout).lines().all(|l| l.ends_with("(yes)"));
    r.check(
        "N8",
        3,
        "local sockets",
        sockets.code() == 0 && all_yes,
        format_args!(
            "`linux-check sockets`: {lines} tests, every one (yes) ({}), exit {}",
            ok(all_yes),
            sockets.code()
        ),
    );

    // --- N8.4 no extra rights: (a) freezing a process stops all its threads.
    let frozen = match start("linux-check", &[b"linux-check", b"spin", b"4"]) {
        Ok(pid) => {
            let mut threads = Vec::new();
            for _ in 0..200 {
                threads = processes::threads(pid);
                if threads.len() == 5 {
                    break;
                }
                wait_ticks(2);
            }
            wait_ticks(10);
            sched::freeze(pid);
            let before: Vec<u64> = threads.iter().map(|&t| sched::syscalls(t)).collect();
            wait_ticks(50);
            let after: Vec<u64> = threads.iter().map(|&t| sched::syscalls(t)).collect();
            let still = threads.iter().all(|&t| sched::frozen(t));
            processes::end_group(pid, Ending::Ended);
            sched::wait(pid);
            Some((threads.len(), before, after, still))
        }
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `linux-check spin`: {why}");
            None
        }
    };
    let freeze_ok = frozen.as_ref().is_some_and(|(n, before, after, still)| *n == 5 && before == after && *still);
    // (b) the law, in a thread that is not the first.
    let rule = "linux-check cannot read /disk/etc/os-release";
    immune::set_law(rule).expect("the law parses");
    let blocks_before = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let law = boot_file("linux-check", &[b"linux-check", b"law-thread"]);
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks_before;
    immune::set_law("").expect("an empty law parses");
    let law_ok = law.code() == 0 && blocks >= 1;
    // (c) AF_INET opens (hito N15 R7, docs/nucleo.md: it used to be EAFNOSUPPORT here because
    // there was no network); AF_INET6 still does not, and AF_NETLINK, since R1 (docs/ampliacion.md),
    // only for NETLINK_ROUTE's datagrams, as on Linux. `linux-check inet` exits 0
    // when all three match, and prints a line each (seen on the serial port).
    let inet = boot_file("linux-check", &[b"linux-check", b"inet"]);
    let rights = freeze_ok && law_ok && inet.code() == 0;
    let (count, before, after) = frozen.map_or((0, Vec::new(), Vec::new()), |(n, b, a, _)| (n, b, a));
    r.check("N8", 4, "no extra rights", rights, format_args!(
        "(a) a process of {count} threads making calls without end, frozen: their calls {before:?} -> {after:?} in 50 ticks ({}); (b) with \"{rule}\", `linux-check law-thread`: {} (exit {}), {blocks} block(s) told ({}); (c) `linux-check inet` (N15 R7: AF_INET opens, AF_INET6 does not; R1: NETLINK_ROUTE's datagrams open, its streams do not): {} (exit {})",
        ok(freeze_ok), text(&law.stdout), law.code(), ok(law_ok), text(&inet.stdout).replace('\n', "; "), inet.code()));

    // --- N8.5 health: a hundred runs of case 4.
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let mut right = 0;
    for _ in 0..100 {
        let again = case(4, false);
        right += (again.code() == 0 && again.stdout == ran[3].stdout) as u32;
    }
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let (running, unreaped) = sched::linux_tasks();
    let waiting = futex::waiting();
    let health = right == 100
        && frames_after == frames_before
        && heap_after == heap_before
        && running + unreaped == 0
        && waiting == 0;
    r.check("N8", 5, "health", health, format_args!(
        "{right} of 100 runs of case 4 gave the same; free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes; Linux tasks left: {running} running, {unreaped} not reaped; threads waiting on futexes: {waiting}"));

    // --- N8.6 measured.
    let measure = boot_file("linux-check", &[b"linux-check", b"measure"]);
    let t0 = arch::cycles();
    let sorted = case(1, false);
    let sort_cycles = arch::cycles() - t0;
    r.check("N8", 6, "measured", measure.code() == 0 && sorted.stdout == ran[0].stdout, format_args!(
        "`linux-check measure`: {}; case 1 (sort --parallel=4 of 400 000 lines, and its SHA-256), the whole sh: {sort_cycles} cycles; Linux's side by kernel/run.sh, this emulated machine",
        text(&measure.stdout)));
}
