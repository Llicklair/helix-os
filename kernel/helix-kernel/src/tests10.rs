//! The boot test of hito N10 (docs/nucleo.md): Windows programs that are not ours, unmodified,
//! on Wine (Ubuntu's 9.0), which runs as Linux programs from the disk. A session of Wine: the
//! server kept up, the warm-up, the cases of windows-cases.rs (one line each, that kernel/run.sh
//! compares with Windows 10's and Linux's), and the server stopped. Then what may not be done,
//! the health of a second session, and what it all costs.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::{arch, heap, immune, linux, memory, processes, storage, task};

mod cases {
    include!("../../windows-cases.rs");
}

/// How a program ended and what it wrote, as in tests9.rs.
struct Ran {
    ending: Option<Ending>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Ran {
    fn none() -> Ran {
        Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() }
    }

    fn code(&self) -> u64 {
        match self.ending {
            Some(Ending::Exited(code)) => code,
            Some(Ending::Signaled(sig)) => 256 + sig as u64,
            Some(Ending::Stopped { vector, .. }) => 256 + vector,
            Some(Ending::Ended) => 300,
            None => 999,
        }
    }

    fn out(&self) -> &str {
        core::str::from_utf8(&self.stdout).unwrap_or("?").trim_end()
    }

    fn err(&self) -> &str {
        core::str::from_utf8(&self.stderr).unwrap_or("?").trim_end()
    }
}

/// The program at `path` on the disk, with `args` after it (argv[0] is the path), Wine's
/// environment and `stdin`, in the cases' folder; started.
fn start(path: &str, args: &[&str], stdin: Vec<u8>) -> Result<u64, &'static str> {
    let mut argv: Vec<&[u8]> = alloc::vec![path.as_bytes()];
    argv.extend(args.iter().map(|a| a.as_bytes()));
    task::spawn_from_disk_in(cases::DIR.as_bytes(), path.as_bytes(), &argv, cases::ENV, stdin)
}

fn wait(started: Result<u64, &'static str>, what: &str) -> Ran {
    let id = match started {
        Ok(id) => id,
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `{what}`: {why}");
            return Ran::none();
        }
    };
    match sched::wait_full(id) {
        Some((ending, Some(p))) => Ran { ending: Some(ending), stdout: p.stdout, stderr: p.stderr },
        Some((ending, None)) => Ran { ending: Some(ending), stdout: Vec::new(), stderr: Vec::new() },
        None => Ran::none(),
    }
}

/// A Windows program with `args`, on Wine, to its end.
fn wine(args: &[&str], stdin: Vec<u8>) -> Ran {
    wait(start(cases::WINE, args, stdin), args[0])
}

/// A session starts: the server, kept up (it goes to the background when it is ready, and the
/// process that started it ends), and the warm-up, which starts the session's services. What it
/// cost, and how the warm-up ended.
fn start_session() -> (u64, Ran, Ran) {
    let t0 = arch::cycles();
    let server = wait(start(cases::SERVER, &["-p"], Vec::new()), "wineserver -p");
    let warm = wine(cases::WARM_UP, Vec::new());
    (arch::cycles() - t0, server, warm)
}

/// The session ends: the server stopped, and with it every process of the session. Whether
/// they all ended (within about a minute), and how many Linux tasks were left.
fn stop_session() -> (Ran, usize) {
    let stopped = wait(start(cases::SERVER, &["-k"], Vec::new()), "wineserver -k");
    let mut left = 0;
    for _ in 0..600 {
        let (running, unreaped) = sched::linux_tasks();
        left = running + unreaped;
        if left == 0 {
            break;
        }
        wait_ticks(100);
    }
    (stopped, left)
}

/// Case `n`, and what it cost; with `tell`, its line on the serial port.
fn case(n: usize, tell: bool) -> (Ran, u64) {
    let stdin = if n == 1 { cases::INPUT.to_vec() } else { Vec::new() };
    let t0 = arch::cycles();
    let ran = wine(cases::CASES[n - 1], stdin);
    let cycles = arch::cycles() - t0;
    if tell {
        let mut line = String::new();
        let _ = cases::line(n, ran.code(), &ran.stdout, &ran.stderr, &mut line);
        kprintln!("{line}");
    }
    (ran, cycles)
}

/// The names of the Linux tasks running now, each with how many.
fn running() -> Vec<(&'static str, usize)> {
    let mut names: Vec<(&'static str, usize)> = Vec::new();
    arch::without_interrupts(|| {
        sched::each_linux(|id, ended, _| {
            if ended {
                return;
            }
            let name = sched::name_of(id).unwrap_or("?");
            match names.iter_mut().find(|(n, _)| *n == name) {
                Some((_, count)) => *count += 1,
                None => names.push((name, 1)),
            }
        })
    });
    names
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

fn millions(cycles: u64) -> u64 {
    cycles / 1_000_000
}

pub fn run(r: &mut Report) {
    if !storage::started() {
        for n in 1..=5 {
            r.check("N10", n, "Windows programs on Wine", false, format_args!("the disk did not start (N5)"));
        }
        return;
    }
    immune::stop(Personality::Linux);

    // --- The first session: N10.1, and what runs.
    let (flips, both) = (linux::ALTERNATIONS.load(Ordering::Relaxed), linux::BOTH_AT_ONCE.load(Ordering::Relaxed));
    let asked = linux::BOTH_ASKED.load(Ordering::Relaxed);
    let (cold_start, server, warm) = start_session();
    kprintln!(
        "HELIX-KERNEL: Wine: `wineserver -p` exit {}, the warm-up exit {} ({:?}, {:?}): {} million cycles",
        server.code(),
        warm.code(),
        warm.out(),
        warm.err(),
        millions(cold_start)
    );
    let session = running();
    let mut cold = Vec::new();
    let mut exited = 0;
    for n in 1..=cases::CASES.len() {
        let (ran, cycles) = case(n, true);
        exited += matches!(ran.ending, Some(Ending::Exited(_))) as usize;
        cold.push(millions(cycles));
    }
    r.check("N10", 1, "the same as Windows", exited == cases::CASES.len(), format_args!(
        "{exited} of {} Windows programs ran on Wine and exited; their lines (HELIX-WIN 1-{}) are compared byte for byte with Windows 10's (kernel/windows10.txt) and with Wine on Linux 6.8, with the same tree, by kernel/run.sh",
        cases::CASES.len(), cases::CASES.len()));

    // --- N10.2: Wine runs in ring 3, as Linux programs.
    let processes = session.iter().map(|(_, n)| n).sum::<usize>();
    r.check("N10", 2, "Windows outside the kernel, unmodified", processes > 0 && warm.code() == 5, format_args!(
        "the session's Linux tasks in ring 3, after the warm-up: {session:?} ({processes}); Wine's files are its packages', SHA-256 checked by kernel/run.sh; no Windows or Wine code in ring 0 (N1.6, kernel/run.sh)"));

    // --- N10.3 no extra rights. (a) The law, for a Windows program: Wine's server opens its
    // files.
    let rule = "wineserver64 cannot read /disk/etc/os-release";
    immune::set_law(rule).expect("the law parses");
    let blocks_before = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let law = wine(&["../busybox.exe", "cat", "/disk/etc/os-release"], Vec::new());
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks_before;
    immune::set_law("").expect("an empty law parses");
    let law_ok = law.code() != 0 && law.out().is_empty() && blocks >= 1;
    // (b) W^X, with leave to alternate: what Wine asked for writable and executable at once, it
    // got as pages that are one or the other, and no page was ever both.
    let asked = linux::BOTH_ASKED.load(Ordering::Relaxed) - asked;
    let flips = linux::ALTERNATIONS.load(Ordering::Relaxed) - flips;
    let both = linux::BOTH_AT_ONCE.load(Ordering::Relaxed) - both;
    let wx = wait(
        task::spawn_from_disk(b"/usr/bin/linux-check", &[b"linux-check", b"wx"], cases::ENV, Vec::new()),
        "linux-check wx",
    );
    let wx_ok = asked > 0 && both == 0 && wx.code() == 0;
    // (c) A Windows program that never stops, frozen.
    let frozen = match start(cases::WINE, &["../busybox.exe", "sh", "-c", "while true; do echo x; done"], Vec::new()) {
        Ok(pid) => {
            wait_ticks(2000);
            sched::freeze(pid);
            let threads = processes::threads(pid);
            let before: Vec<u64> = threads.iter().map(|&t| sched::syscalls(t)).collect();
            wait_ticks(50);
            let after: Vec<u64> = threads.iter().map(|&t| sched::syscalls(t)).collect();
            let moved = before.iter().sum::<u64>() > 0;
            processes::end_group(pid, Ending::Ended);
            sched::wait(pid);
            Some((threads.len(), before, after, moved))
        }
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start the endless Windows program: {why}");
            None
        }
    };
    let frozen_ok = frozen.as_ref().is_some_and(|(n, before, after, moved)| *n > 0 && before == after && *moved);
    let (count, before, after) = frozen.map_or((0, Vec::new(), Vec::new()), |(n, b, a, _)| (n, b, a));
    r.check("N10", 3, "no extra rights", law_ok && wx_ok && frozen_ok, format_args!(
        "(a) with \"{rule}\", `busybox.exe cat /disk/etc/os-release`: exit {}, {:?} said, {blocks} block(s) told ({}); (b) Wine asked {asked} times for memory writable and executable at once and got it with leave to alternate; the kernel changed its pages {flips} times between writable and executable, and after {both} of them one was both at once; `linux-check wx`: exit {} ({}); (c) an endless Windows program ({count} threads), frozen: its calls {before:?} -> {after:?} in 50 ticks ({})",
        law.code(), law.err(), ok(law_ok), wx.code(), ok(wx_ok), ok(frozen_ok)));
    let (stopped, left) = stop_session();
    kprintln!("HELIX-KERNEL: Wine: `wineserver -k` exit {}, Linux tasks left {left}", stopped.code());

    // --- N10.4 health: a second session leaves everything as the first did. What this test
    // keeps of the second is made room for before measuring.
    let mut warm_cases = Vec::with_capacity(cases::CASES.len());
    let (frames_first, _) = memory::frame_counts();
    let heap_first = heap::free_bytes();
    let layer_first = crate::tests9::layer();
    let (warm_start, _, warm2) = start_session();
    let mut again = 0;
    for n in 1..=cases::CASES.len() {
        let (ran, cycles) = case(n, false);
        again += matches!(ran.ending, Some(Ending::Exited(_))) as usize;
        warm_cases.push(millions(cycles));
    }
    let warm_code = warm2.code();
    drop(warm2);
    let (_, left2) = stop_session();
    let (frames_second, _) = memory::frame_counts();
    let heap_second = heap::free_bytes();
    let layer_second = crate::tests9::layer();
    let health = again == cases::CASES.len()
        && warm_code == 5
        && left == 0
        && left2 == 0
        && frames_second == frames_first
        && heap_second == heap_first
        && layer_second == layer_first;
    r.check("N10", 4, "health", health, format_args!(
        "a second whole session ({again} of {} cases exited): free frames {frames_first} -> {frames_second}, free heap {heap_first} -> {heap_second} bytes, the file server's layer {layer_first:?} -> {layer_second:?}; Linux tasks left after each session: {left} and {left2}",
        cases::CASES.len()));

    // --- N10.5 measured.
    r.check("N10", 5, "measured", true, format_args!(
        "in millions of cycles: starting the session {} (the first, cold: {}); each case {warm_cases:?} (the first session's: {cold:?}); Linux's side by kernel/run.sh, this emulated machine",
        millions(warm_start), millions(cold_start)));
}
