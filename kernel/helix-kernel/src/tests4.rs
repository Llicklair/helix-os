//! The boot test of hito N4 (docs/nucleo.md): the Linux personality. Programs built for
//! Linux, not by us and not changed (Ubuntu's BusyBox), run on the Hélix kernel. Each case
//! writes one line; kernel/run.sh compares those lines with what Linux itself gives.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::Ordering;

use helix_immune::{Level, Settings};

use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::{arch, files, heap, immune, linux, memory, programs, task, tests3};

mod cases {
    include!("../../linux-cases.rs");
}

/// How a Linux program ended, and what it wrote.
struct Ran {
    ending: Option<Ending>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Ran {
    /// Its exit code; a program the kernel stopped is 256 and the vector, one that did not
    /// start 999.
    fn code(&self) -> u64 {
        match self.ending {
            Some(Ending::Exited(code)) => code,
            Some(Ending::Stopped { vector, .. }) => 256 + vector,
            Some(Ending::Signaled(sig)) => 256 + sig as u64,
            Some(Ending::Ended) => 300,
            None => 999,
        }
    }
    fn exited(&self) -> bool {
        matches!(self.ending, Some(Ending::Exited(_)))
    }
    fn says(&self, text: &str) -> bool {
        self.stderr.windows(text.len()).any(|w| w == text.as_bytes())
    }
}

/// Starts the boot file `file` as a Linux task named `name`.
fn start(name: &'static str, file: &str, argv: &[&[u8]], stdin: Vec<u8>) -> Result<u64, &'static str> {
    let (elf, phys) = files::get(file).ok_or("it is not among the boot files")?;
    task::spawn_linux(name, elf, Some(phys), None, argv, cases::ENV, stdin)
}

fn finish(id: Result<u64, &'static str>, name: &str) -> Ran {
    let id = match id {
        Ok(id) => id,
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `{name}`: {why}");
            return Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() };
        }
    };
    match sched::wait_full(id) {
        Some((ending, Some(p))) => Ran { ending: Some(ending), stdout: p.stdout, stderr: p.stderr },
        Some((ending, None)) => Ran { ending: Some(ending), stdout: Vec::new(), stderr: Vec::new() },
        None => Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() },
    }
}

fn exec(name: &'static str, file: &str, argv: &[&[u8]], stdin: &[u8]) -> Ran {
    finish(start(name, file, argv, stdin.to_vec()), name)
}

/// Case `n` of linux-cases.rs, run; with `tell`, its line on the serial port.
fn case(n: usize, tell: bool) -> Ran {
    let (argv, input) = &cases::CASES[n - 1];
    let name = core::str::from_utf8(argv[0]).unwrap_or("?");
    let mut stdin = Vec::new();
    cases::input(input, &mut stdin);
    let ran = finish(start(name, name, argv, stdin), name);
    if tell {
        let mut line = String::new();
        let _ = cases::line(n, ran.code(), &ran.stdout, &ran.stderr, &mut line);
        kprintln!("{line}");
    }
    ran
}

const BUSYBOX_CASES: usize = 16;

pub fn run(r: &mut Report) {
    let have = |f: &str| files::get(f).is_some();
    let mut listed = String::new();
    for (name, size) in files::list() {
        let _ = write!(listed, "{name} ({size} bytes) ");
    }
    kprintln!("HELIX-KERNEL: boot files: {}", if listed.is_empty() { "none" } else { listed.trim_end() });
    if !have("busybox") || !have("linux-check") {
        for n in 1..=6 {
            r.check(
                "N4",
                n,
                "the Linux personality",
                false,
                format_args!("busybox and linux-check have to be boot files (\\HELIX\\PROGRAMS)"),
            );
        }
        return;
    }

    // N3's engine for Hélix tasks learned one service: N4's native test tasks (two that
    // only give their turn up) are not that, and it would rightly freeze them. N4 tests the
    // personality; the Linux tasks get their own engine below.
    immune::stop(Personality::Helix);
    kprintln!(
        "HELIX-KERNEL: immune: the engine for Hélix tasks stops here (N3 is done); Linux tasks get theirs in N4.4"
    );

    // --- N4.1 and N4.2: the cases, each one line (compared with Linux outside).
    let ran: Vec<Ran> = (1..=cases::CASES.len()).map(|n| case(n, true)).collect();
    let busybox_ended = ran[..BUSYBOX_CASES].iter().filter(|r| r.exited()).count();
    let check_ended = ran[BUSYBOX_CASES].exited();

    // --- N4.3 what is not there: every number from 335 to 511 and an absurd one.
    let odd = exec("linux-check", "linux-check", &[b"linux-check", b"odd"], b"");

    // --- N4.4 (a) isolation, beside a native pair that goes on; (b) W^X; (c) the law.
    let (server, client) = tests3::pair("service", programs::SERVER, 200);
    let kernel = exec("linux-check", "linux-check", &[b"linux-check", b"kernel"], b"");
    let cli = exec("linux-check", "linux-check", &[b"linux-check", b"cli"], b"");
    let beside = sched::wait(client) == Some(Ending::Exited(0)) && sched::wait(server) == Some(Ending::Exited(0));
    let isolated = matches!(kernel.ending, Some(Ending::Stopped { vector: 14, address, .. }) if address >= memory::USER_END)
        && matches!(cli.ending, Some(Ending::Stopped { vector: 13, .. }))
        && beside;
    let wx = exec("linux-check", "linux-check", &[b"linux-check", b"wx"], b"");
    let rule = "busybox cannot read /etc/shadow";
    immune::set_law(rule).expect("the law parses");
    let blocks_before = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let shadow = exec("busybox", "busybox", &[b"busybox", b"cat", b"/etc/shadow"], b"");
    let hostname = exec("busybox", "busybox", &[b"busybox", b"cat", b"/etc/hostname"], b"");
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks_before;
    immune::set_law("").expect("an empty law parses");
    let law = shadow.code() == 1
        && shadow.says("Permission denied")
        && hostname.code() == 1
        && hostname.says("No such file or directory")
        && blocks == 1;

    // --- N4.5 (a) each task's floating point and SSE registers are its own.
    let a = task::spawn("fpu", programs::FPU, 0x0123_4567_89ab_cdef, false, &[]).expect("fpu starts");
    let b = task::spawn("fpu", programs::FPU, 0xfedc_ba98_7654_3210, false, &[]).expect("fpu starts");
    let (fa, fb) = (sched::wait(a), sched::wait(b));
    let fpu = fa == Some(Ending::Exited(0)) && fb == Some(Ending::Exited(0));
    // (b) a thousand runs, nothing lost.
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let mut ended_right = 0;
    for _ in 0..1000 {
        ended_right += (exec("busybox", "busybox", &[b"busybox", b"true"], b"").code() == 0) as u32;
    }
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let health = fpu && ended_right == 1000 && frames_after == frames_before && heap_after == heap_before;

    // --- N4.6 measured: a Linux call, and a program's whole life.
    let bench = exec("linux-check", "linux-check", &[b"linux-check", b"bench"], b"");
    let getppid: u64 = core::str::from_utf8(&bench.stdout).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    for _ in 0..10 {
        exec("busybox", "busybox", &[b"busybox", b"true"], b"");
    }
    let t0 = arch::cycles();
    for _ in 0..100 {
        exec("busybox", "busybox", &[b"busybox", b"true"], b"");
    }
    let life = (arch::cycles() - t0) / 100;

    // --- N4.4 (d) the immune system: it learns BusyBox, then judges it.
    immune::learn(Personality::Linux);
    for _ in 0..3 {
        for n in 1..=BUSYBOX_CASES {
            case(n, false);
        }
    }
    let settings = Settings::default();
    let traces = immune::watch(Personality::Linux, &settings).expect("it was learning");
    let thresholds = immune::thresholds(Personality::Linux).unwrap_or_default();
    let mut normal_level = Level::Normal;
    let mut same = true;
    for n in 1..=BUSYBOX_CASES {
        let (argv, input) = &cases::CASES[n - 1];
        let mut stdin = Vec::new();
        cases::input(input, &mut stdin);
        let id = start("busybox", "busybox", argv, stdin).expect("busybox starts");
        let again = finish(Ok(id), "busybox");
        same &= again.code() == ran[n - 1].code() && again.stdout == ran[n - 1].stdout;
        normal_level = normal_level.max(immune::level(id));
    }
    let astray = start("busybox", "linux-check", &[b"linux-check", b"astray"], Vec::new()).expect("it starts");
    let (s2, c2) = tests3::pair("service", programs::SERVER, 600);
    for _ in 0..300 {
        if sched::frozen(astray) {
            break;
        }
        wait_ticks(10);
    }
    let astray_level = immune::level(astray);
    let caught = sched::frozen(astray) && astray_level == Level::Isolate;
    let native_ok = sched::wait(c2) == Some(Ending::Exited(0)) && sched::wait(s2) == Some(Ending::Exited(0));
    let native_level = immune::level(s2).max(immune::level(c2));
    sched::end(astray);
    sched::wait(astray);
    let immune_ok = same && normal_level < Level::Limit && caught && native_ok && native_level < Level::Limit;

    // --- The report, in order.
    r.check("N4", 1, "a program that is not ours", busybox_ended == BUSYBOX_CASES, format_args!(
        "Ubuntu's BusyBox (glibc, static): {busybox_ended} of {BUSYBOX_CASES} cases ran and exited; their lines (HELIX-CASE 1-{BUSYBOX_CASES}) are compared byte for byte with Linux 6.8 by kernel/run.sh"));
    r.check(
        "N4",
        2,
        "both C libraries of Linux",
        check_ended,
        format_args!(
            "linux-check (musl, position independent): case 17 {}; compared with Linux by kernel/run.sh",
            if check_ended { "ran and exited" } else { "FAILED" }
        ),
    );
    let mut implemented = String::new();
    for &nr in linux::IMPLEMENTED {
        let _ = write!(implemented, "{} ", linux::name_of(nr));
    }
    let mut missing = String::new();
    for nr in linux::missing() {
        if linux::name_of(nr) != "(not a Linux call)" {
            let _ = write!(missing, "{} ", linux::name_of(nr));
        }
    }
    r.check("N4", 3, "what is missing, told", odd.code() == 0, format_args!(
        "every number from 335 to 511 and an absurd one: ENOSYS, nothing hung ({:?}); {} calls implemented: {}; asked for and missing: {}",
        odd.ending, linux::IMPLEMENTED.len(), implemented.trim_end(), missing.trim_end()));
    r.check("N4", 4, "no extra rights for coming from Linux", isolated && wx.code() == 0 && law && immune_ok, format_args!(
        "(a) reading the kernel's memory stopped it ({:?}), so did `cli` ({:?}), and a native pair beside went on ({}); (b) W^X: writable and executable at once refused by mmap and mprotect, one then the other allowed ({:?}); (c) with \"{rule}\": `cat /etc/shadow` {:?}, `cat /etc/hostname` {:?}, {blocks} block told ({}); (d) learned from {traces} traces of BusyBox, thresholds {thresholds:?} bits/call; the same work again: highest level {normal_level:?}, same results ({}); `linux-check astray` started as `busybox`: {astray_level:?}, frozen ({}); the native tasks beside it: ended well ({}), highest level {native_level:?}",
        kernel.ending, cli.ending, ok(beside), wx.ending,
        core::str::from_utf8(&shadow.stderr).unwrap_or("?").trim_end(), core::str::from_utf8(&hostname.stderr).unwrap_or("?").trim_end(),
        ok(law), ok(same), ok(caught), ok(native_ok)));
    r.check("N4", 5, "health", health, format_args!(
        "two tasks with their own patterns in the 16 XMM registers gave their turn up 10 000 times each, and saw them wrong {fa:?} and {fb:?} times (as exit codes); {ended_right} of 1000 runs of `busybox true` ended with 0; free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes"));
    r.check("N4", 6, "measured", getppid > 0 && life > 0, format_args!(
        "a Linux call (getppid, linux-check bench, rdtsc in the program) costs {getppid} cycles on Hélix; starting, running and reaping `busybox true` costs {life} cycles (average of 100, rdtsc in the kernel); Linux's side by kernel/run.sh, this emulated machine"));
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}
