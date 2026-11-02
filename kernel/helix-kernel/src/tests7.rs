//! The boot test of hito N7 (docs/nucleo.md): Linux processes. BusyBox's sh (N4's, a boot
//! file) runs pipelines of Ubuntu's programs from the disk: fork, execve, wait4, pipes and
//! signals. Each case writes one line that kernel/run.sh compares with Linux.

use alloc::string::String;
use alloc::vec::Vec;

use crate::sched::{self, Ending};
use crate::tests::Report;
use crate::{arch, files, heap, memory, processes, storage, task};

mod cases {
    include!("../../sh-cases.rs");
}

/// How a program ended and what it wrote, as in tests6.rs.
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

/// A boot file, a Linux program, run with `argv`, N4's environment and no input.
fn boot_file(name: &'static str, argv: &[&[u8]]) -> Ran {
    match files::get(name) {
        Some((elf, phys)) => finish(task::spawn_linux(name, elf, Some(phys), None, argv, cases::ENV, Vec::new()), name),
        None => Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() },
    }
}

/// `sh -c script`, BusyBox's.
fn sh(script: &str) -> Ran {
    boot_file("busybox", &[b"sh", b"-c", script.as_bytes()])
}

/// Case `n` of sh-cases.rs, run; with `tell`, its line on the serial port.
fn case(n: usize, tell: bool) -> Ran {
    let ran = sh(cases::SCRIPTS[n - 1]);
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

const SIGPIPE: u8 = 13;
const SIGTERM: u8 = 15;

pub fn run(r: &mut Report) {
    if !storage::started() {
        for n in 1..=6 {
            r.check("N7", n, "Linux processes", false, format_args!("the disk did not start (N5)"));
        }
        return;
    }

    // --- N7.1 processes.
    let fork = boot_file("linux-check", &[b"linux-check", b"fork"]);
    r.check(
        "N7",
        1,
        "processes",
        fork.code() == 0,
        format_args!("`linux-check fork` (static, musl): {} (exit {})", text(&fork.stdout), fork.code()),
    );

    // --- N7.2 the cases, compared with Linux outside; and what ended them, for N7.3.
    let mut ran = Vec::new();
    let mut by_signal = Vec::new();
    for n in 1..=cases::SCRIPTS.len() {
        let before = (processes::ended_by(SIGPIPE), processes::ended_by(SIGTERM));
        ran.push(case(n, true));
        by_signal.push((processes::ended_by(SIGPIPE) - before.0, processes::ended_by(SIGTERM) - before.1));
    }
    let exited = ran.iter().filter(|r| matches!(r.ending, Some(Ending::Exited(_)))).count();
    r.check("N7", 2, "the same as Linux", exited == cases::SCRIPTS.len(), format_args!(
        "{exited} of {} cases of `sh -c` (BusyBox's sh, a boot file, running Ubuntu's programs from the disk) ran and exited; their lines (HELIX-SH 1-{}) are compared byte for byte with Linux 6.8, with the same tree as its root, by kernel/run.sh",
        cases::SCRIPTS.len(), cases::SCRIPTS.len()));

    // --- N7.3 signals.
    let yes = &ran[3];
    let pipe = yes.code() == 0 && yes.stdout == b"y\ny\ny\n" && by_signal[3].0 >= 1;
    let sleep = &ran[4];
    let term = sleep.stdout == b"143\n" && by_signal[4].1 == 1;
    let trap = &ran[5];
    let handler = trap.code() == 0 && trap.stdout == "atrapada\ndespués\n".as_bytes();
    let check = boot_file("linux-check", &[b"linux-check", b"signal"]);
    r.check("N7", 3, "signals", pipe && term && handler && check.code() == 0, format_args!(
        "(a) case 4: `yes` ended by SIGPIPE ({} time(s)), the pipeline gave \"{}\" ({}); case 5: `sleep` ended by SIGTERM ({} time(s)), sh said {} ({}); case 6: the handler ran and came back (\"{}\", {}); (b) `linux-check signal`: {} (exit {})",
        by_signal[3].0, text(&yes.stdout).replace('\n', "|"), ok(pipe), by_signal[4].1, text(&sleep.stdout), ok(term),
        text(&trap.stdout).replace('\n', "|"), ok(handler), text(&check.stdout), check.code()));

    // --- N7.4 no extra rights.
    let (driver, fs) = storage::tasks();
    let restarts = storage::restarts().0;
    let (fs_text, driver_text) = (alloc::format!("{fs}"), alloc::format!("{driver}"));
    let kill = boot_file("linux-check", &[b"linux-check", b"kill", fs_text.as_bytes(), driver_text.as_bytes()]);
    let alive = sched::running(fs) && sched::running(driver) && storage::restarts().0 == restarts;
    let denied = &ran[8];
    let eacces = denied.code() == 0 && denied.stdout == b"126\n" && text(&denied.stderr).contains("Permission denied");
    r.check("N7", 4, "no extra rights", kill.code() == 0 && alive && eacces, format_args!(
        "signals from a Linux task to `fs` (task {fs}) and the driver (task {driver}): {} (exit {}); both still running, the driver not started again ({}); case 9, a file without the right to run it: sh said \"{}\" and $? {} ({})",
        text(&kill.stdout), kill.code(), ok(alive), text(&denied.stderr), text(&denied.stdout), ok(eacces)));

    // --- N7.5 health: a hundred runs of case 1.
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let mut right = 0;
    for _ in 0..100 {
        let again = case(1, false);
        right += (again.code() == 0 && again.stdout == ran[0].stdout) as u32;
    }
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let (running, unreaped) = sched::linux_tasks();
    let health = right == 100 && frames_after == frames_before && heap_after == heap_before && running + unreaped == 0;
    r.check("N7", 5, "health", health, format_args!(
        "{right} of 100 runs of case 1 (two forks, an execve and a pipe each) gave the same; free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes; Linux tasks left: {running} running, {unreaped} not reaped"));

    // --- N7.6 measured.
    let t0 = arch::cycles();
    let looped = sh(cases::LOOP);
    let per = (arch::cycles() - t0) / cases::LOOPS;
    let t0 = arch::cycles();
    let piped = case(12, false);
    let pipe_cycles = arch::cycles() - t0;
    r.check("N7", 6, "measured", looped.code() == 0 && piped.stdout == ran[11].stdout, format_args!(
        "fork, execve and wait4 of /usr/bin/true from sh (`{}`): {per} cycles a round (the whole sh, rdtsc in the kernel, / {}); case 12, 8 MiB from the disk through a pipe to wc: {pipe_cycles} cycles (\"{}\"); Linux's side by kernel/run.sh, this emulated machine",
        cases::LOOP, cases::LOOPS, text(&piped.stdout)));
}
