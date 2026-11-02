//! The boot test of hito N6 (docs/nucleo.md): dynamic Linux programs, from the disk. Ubuntu's
//! coreutils start from /usr/bin of the disk, Ubuntu's loader (from the disk too) loads
//! Ubuntu's glibc, and each case writes one line that kernel/run.sh compares with Linux.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::sched::{self, Ending};
use crate::tests::Report;
use crate::{arch, files, heap, immune, memory, storage, task};

mod cases {
    include!("../../dynamic-cases.rs");
}

/// How a program ended and what it wrote, as in tests4.rs.
struct Ran {
    ending: Option<Ending>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Ran {
    fn code(&self) -> u64 {
        match self.ending {
            Some(Ending::Exited(code)) => code,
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

/// Runs /usr/bin/<argv[0]> from the disk.
fn run_dynamic(argv: &[&[u8]], stdin: Vec<u8>) -> Ran {
    let mut path = cases::BIN.to_vec();
    path.extend_from_slice(argv[0]);
    finish(task::spawn_from_disk(&path, argv, cases::ENV, stdin), core::str::from_utf8(argv[0]).unwrap_or("?"))
}

/// Case `n` of dynamic-cases.rs, run; with `tell`, its line on the serial port.
fn case(n: usize, tell: bool) -> Ran {
    let (argv, input) = &cases::CASES[n - 1];
    let mut stdin = Vec::new();
    cases::input(input, &mut stdin);
    let ran = run_dynamic(argv, stdin);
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

pub fn run(r: &mut Report) {
    if !storage::started() {
        for n in 1..=6 {
            r.check("N6", n, "dynamic programs from the disk", false, format_args!("the disk did not start (N5)"));
        }
        return;
    }

    // --- N6.1 and N6.2: the cases, from the disk (compared with Linux outside).
    let read_before = storage::bytes_read_into();
    let ran: Vec<Ran> = (1..=cases::CASES.len()).map(|n| case(n, true)).collect();
    let read = storage::bytes_read_into() - read_before;
    let exited = ran.iter().filter(|r| matches!(r.ending, Some(Ending::Exited(_)))).count();
    let mut programs: Vec<&[u8]> = cases::CASES.iter().map(|(argv, _)| argv[0]).collect();
    programs.sort_unstable();
    programs.dedup();
    r.check("N6", 1, "programs from the disk, not ours", exited == cases::CASES.len(), format_args!(
        "{} programs of Ubuntu's coreutils, dynamic, started from /usr/bin of the disk, with Ubuntu's loader (/lib64/ld-linux-x86-64.so.2, from the disk) loading Ubuntu's glibc (/lib/x86_64-linux-gnu/libc.so.6, from the disk): {exited} of {} cases ran and exited; {read} bytes read from the disk into their pages; none of them is a boot file",
        programs.len(), cases::CASES.len()));
    r.check("N6", 2, "the same as Linux", exited == cases::CASES.len(), format_args!(
        "their lines (HELIX-DYN 1-{}) are compared byte for byte with Linux 6.8, with the same tree as its root, by kernel/run.sh",
        cases::CASES.len()));

    // --- N6.3 mmap of files, from a static program.
    let map = match files::get("linux-check") {
        Some((elf, phys)) => finish(
            task::spawn_linux("linux-check", elf, Some(phys), None, &[b"linux-check", b"map"], cases::ENV, Vec::new()),
            "linux-check",
        ),
        None => Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() },
    };
    r.check(
        "N6",
        3,
        "mmap of files",
        map.code() == 0,
        format_args!("`linux-check map`: {} (exit {})", text(&map.stdout), map.code()),
    );

    // --- N6.4 the law sees what the loader opens.
    let rule = "cat cannot read /lib/x86_64-linux-gnu/libc.so.6";
    immune::set_law(rule).expect("the law parses");
    let blocks_before = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let forbidden = run_dynamic(&[b"cat", b"/disk/etc/os-release"], Vec::new());
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks_before;
    immune::set_law("").expect("an empty law parses");
    let again = run_dynamic(&[b"cat", b"/disk/etc/os-release"], Vec::new());
    let law = forbidden.code() == 127
        && text(&forbidden.stderr).contains("libc.so.6")
        && forbidden.stdout.is_empty()
        && blocks >= 1
        && again.code() == 0
        && again.stdout == ran[1].stdout;
    r.check("N6", 4, "the law sees what the loader opens", law, format_args!(
        "with \"{rule}\": `cat` did not start, exit {}, the loader said \"{}\", {blocks} block(s) told; without it, `cat` again: exit {} and the same output ({})",
        forbidden.code(), text(&forbidden.stderr), again.code(), ok(again.stdout == ran[1].stdout)));

    // --- N6.5 health: a hundred runs of /usr/bin/true.
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let mut ended_right = 0;
    for _ in 0..100 {
        ended_right += (run_dynamic(&[b"true"], Vec::new()).code() == 0) as u32;
    }
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let health = ended_right == 100 && frames_after == frames_before && heap_after == heap_before;
    r.check("N6", 5, "health", health, format_args!(
        "{ended_right} of 100 runs of /usr/bin/true (dynamic, from the disk) ended with 0; free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes"));

    // --- N6.6 measured: a dynamic program's whole life, and what it reads from the disk.
    let read_before = storage::bytes_read_into();
    let t0 = arch::cycles();
    for _ in 0..20 {
        run_dynamic(&[b"true"], Vec::new());
    }
    let life = (arch::cycles() - t0) / 20;
    let per_start = (storage::bytes_read_into() - read_before) / 20;
    r.check("N6", 6, "measured", life > 0, format_args!(
        "starting /usr/bin/true from the disk, its loader loading the glibc, running and reaping it: {life} cycles (average of 20, rdtsc in the kernel), reading {per_start} bytes from the disk each time (the program, the loader and the glibc's mappings; no cache yet); Linux's side by kernel/run.sh, this emulated machine"));
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}
