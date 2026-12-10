//! The boot test of mejora 13's S2, S3 and S4 (docs/nucleo.md), at the end of a normal boot, and
//! S6's numbers as dev lines (the counted ones come from mejora 13's measured pass). Each needs 4
//! CPUs: with fewer, a line says so, and they are no check.
//!
//! "With 4 CPUs and with 1" is the same program in the same boot, once on the first CPU alone
//! (sched_setaffinity, `linux-check calc` and `pin`) and once on the first four: the same machine,
//! at the same time, with the same load on the PC.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::Ordering;

use helix_immune::{Level, Settings};

use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::{arch, immune, smp, task};

#[allow(dead_code)] // only its environment and its first script
mod cases {
    include!("../../thread-cases.rs");
}

/// How a program of the disk ended, what it wrote, and the cycles from its start to its end.
struct Ran {
    ending: Option<Ending>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    cycles: u64,
}

impl Ran {
    fn exited(&self) -> bool {
        self.ending == Some(Ending::Exited(0))
    }
    fn out(&self) -> &str {
        core::str::from_utf8(&self.stdout).unwrap_or("?").trim_end()
    }
    fn err(&self) -> &str {
        core::str::from_utf8(&self.stderr).unwrap_or("?").trim_end()
    }
    /// The number after the last ": " and before " ms" in what it said, if any.
    fn ms(&self, text: &str) -> Option<u64> {
        let before = text.split(" ms").next()?;
        before.rsplit(": ").next()?.trim().parse().ok()
    }
}

fn exec(path: &[u8], argv: &[&[u8]]) -> Ran {
    let t0 = arch::cycles();
    let id = match task::spawn_from_disk_in(b"/", path, argv, cases::ENV, Vec::new()) {
        Ok(id) => id,
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `{}`: {why}", core::str::from_utf8(path).unwrap_or("?"));
            return Ran { ending: None, stdout: Vec::new(), stderr: Vec::new(), cycles: 0 };
        }
    };
    let (ending, output) = match sched::wait_full(id) {
        Some((ending, output)) => (Some(ending), output),
        None => (None, None),
    };
    let cycles = arch::cycles() - t0;
    let (stdout, stderr) = output.map_or((Vec::new(), Vec::new()), |o| (o.stdout, o.stderr));
    Ran { ending, stdout, stderr, cycles }
}

fn check(args: &[&str]) -> Ran {
    let mut argv: Vec<&[u8]> = alloc::vec![b"linux-check"];
    argv.extend(args.iter().map(|a| a.as_bytes()));
    exec(b"/usr/bin/linux-check", &argv)
}

/// The waits for the big kernel lock of each CPU so far (S6): (times, cycles).
pub fn lock_waits() -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    smp::each(|c| out.push((c.lock_waits.load(Ordering::Relaxed), c.lock_cycles.load(Ordering::Relaxed))));
    out
}

/// S6, a dev line: what each CPU waited for the big kernel lock between `before` and now.
pub fn tell_lock_waits(during: &str, before: &[(u64, u64)]) {
    let now = lock_waits();
    let mut line = String::new();
    for (i, ((n1, c1), (n0, c0))) in now.iter().zip(before).enumerate() {
        let _ = write!(line, "{}cpu {i}: {} waits, {} cycles", if i == 0 { "" } else { "; " }, n1 - n0, c1 - c0);
    }
    kprintln!("HELIX-KERNEL: M13-dev waits for the big kernel lock, {during}: {line}");
}

pub fn run(r: &mut Report) {
    let online = smp::online_mask().count_ones();
    if online < 4 {
        kprintln!("HELIX-KERNEL: mejora 13: S2, S3 and S4 need 4 CPUs, this boot has {online}: not run");
        // S6, a dev line: S2's programs on the CPUs there are, to set beside the same on CPU 0
        // alone in a boot with 4.
        let calc = check(&["calc", "4", "1"]);
        let script = cases::SCRIPTS[0];
        let sort = exec(b"/bin/sh", &[b"sh", b"-c", script.as_bytes()]);
        kprintln!(
            "HELIX-KERNEL: M13-dev S2's times with {online} CPU(s) in the boot: 4 threads of calc {:?} ms ({} cycles, {}); sort --parallel=4 {} cycles ({}, {})",
            calc.ms(calc.out()),
            calc.cycles,
            code(&calc),
            sort.cycles,
            code(&sort),
            sort.out()
        );
        return;
    }
    s2(r);
    s3(r);
    s4(r);
}

/// S2: 4 threads of pure computation take at least 2.5 times less on 4 CPUs than on 1, and
/// Ubuntu's sort with --parallel=4 takes less, writing the same. And S6's dev lines: the times
/// on 1, 2 and 4 CPUs, and the waits for the lock during the run on 4.
fn s2(r: &mut Report) {
    let calc1 = check(&["calc", "4", "1"]);
    let calc2 = check(&["calc", "4", "2"]);
    let waits = lock_waits();
    let calc4 = check(&["calc", "4", "4"]);
    tell_lock_waits("during S2's 4 threads on 4 CPUs", &waits);
    let (ms1, ms2, ms4) = (calc1.ms(calc1.out()), calc2.ms(calc2.out()), calc4.ms(calc4.out()));
    let faster = calc1.cycles as f64 / calc4.cycles.max(1) as f64;
    let calc_ok = calc1.exited() && calc2.exited() && calc4.exited() && calc1.cycles * 10 >= calc4.cycles * 25;
    // Ubuntu's sort, not changed, with --parallel=4, as N8's case 1 runs it (whose line kernel/run.sh
    // compares with Linux): on the first CPU alone, and on the first four.
    let script = cases::SCRIPTS[0];
    let reference = exec(b"/bin/sh", &[b"sh", b"-c", script.as_bytes()]);
    let sort = |cpus: &str| {
        exec(b"/usr/bin/linux-check", &[b"linux-check", b"pin", cpus.as_bytes(), b"/bin/sh", b"-c", script.as_bytes()])
    };
    let (sort1, sort2, sort4) = (sort("1"), sort("2"), sort("4"));
    let same = !reference.stdout.is_empty()
        && [&sort1, &sort2, &sort4].iter().all(|s| s.exited() && s.stdout == reference.stdout);
    let sort_ok = same && sort4.cycles < sort1.cycles;
    kprintln!(
        "HELIX-KERNEL: M13-dev S2's times: 4 threads of calc on 1, 2 and 4 CPUs {:?}, {:?} and {:?} ms ({}, {} and {} cycles); sort --parallel=4 on 1, 2 and 4 CPUs {:?}, {:?} and {:?} ms ({}, {} and {} cycles)",
        ms1,
        ms2,
        ms4,
        calc1.cycles,
        calc2.cycles,
        calc4.cycles,
        sort1.ms(sort1.err()),
        sort2.ms(sort2.err()),
        sort4.ms(sort4.err()),
        sort1.cycles,
        sort2.cycles,
        sort4.cycles
    );
    r.check("M13", 2, "the programs run at once", calc_ok && sort_ok, format_args!(
        "`linux-check calc 4`, 4 threads of computation without a system call in their loops: {} cycles on CPU 0 alone, {} on CPUs 0 to 3, {faster:.2} times less (at least 2.5: {}) [{} | {}]; Ubuntu's sort --parallel=4 of N8's case 1 (`{script}`, whose line kernel/run.sh compares with Linux): {} cycles on 1 CPU, {} on 4 (less: {}), writing the same as unpinned ({}: {})",
        calc1.cycles, calc4.cycles, ok(calc1.cycles * 10 >= calc4.cycles * 25), calc1.out(), calc4.out(),
        sort1.cycles, sort4.cycles, ok(sort4.cycles < sort1.cycles), ok(same), reference.out()));
}

/// S3: with 4 threads on 4 CPUs, one takes a page away (munmap) that the other three read; from
/// the moment the call returns, every read of the others faults (SIGSEGV), none reads what was
/// there. The same with mprotect and a write.
fn s3(r: &mut Report) {
    let munmap = check(&["tlb", "munmap"]);
    let mprotect = check(&["tlb", "mprotect"]);
    r.check(
        "M13",
        3,
        "shared memory, with nothing left behind",
        munmap.exited() && mprotect.exited(),
        format_args!(
            "`linux-check tlb munmap`: {} ({}); `linux-check tlb mprotect`: {} ({})",
            munmap.out(),
            code(&munmap),
            mprotect.out(),
            code(&mprotect)
        ),
    );
}

/// S4: a thread pinned to CPU 3 tries /etc/shadow: the law blocks it in the kernel, and the
/// immune system sees it and does as on CPU 0 (A3, N3: watching, a law's block isolates the task).
fn s4(r: &mut Report) {
    // The immune system learns the program as it is (the read refused by the file server: no
    // process may read /etc/shadow), then watches.
    immune::learn(Personality::Linux);
    let learned = [check(&["shadow", "0"]), check(&["shadow", "3"])].iter().all(Ran::exited);
    let traces = immune::watch(Personality::Linux, &Settings::default()).unwrap_or(0);
    let rule = "linux-check cannot read /etc/shadow";
    immune::set_law(rule).expect("the law parses");
    let tried = [3u32, 0].map(|cpu| {
        let blocks_before = immune::LAW_BLOCKS.load(Ordering::Relaxed);
        let argv: [&[u8]; 3] = [b"linux-check", b"shadow", if cpu == 3 { b"3" } else { b"0" }];
        let id = task::spawn_from_disk_in(b"/", b"/usr/bin/linux-check", &argv, cases::ENV, Vec::new());
        let Ok(id) = id else { return (cpu, false, 0, Level::Normal, 0) };
        for _ in 0..300 {
            if sched::frozen(id) || !sched::running(id) {
                break;
            }
            wait_ticks(10);
        }
        let (frozen, level, ran) = (sched::frozen(id), immune::level(id), sched::ran_on(id));
        let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks_before;
        sched::end(id);
        sched::wait(id);
        (cpu, frozen, blocks, level, ran)
    });
    immune::set_law("").expect("an empty law parses");
    immune::stop(Personality::Linux);
    let [(_, frozen3, blocks3, level3, ran3), (_, frozen0, blocks0, level0, ran0)] = tried;
    let fine = learned
        && traces >= 2
        && blocks3 == 1
        && frozen3
        && level3 == Level::Isolate
        && ran3 == 1 << 3
        && blocks0 == 1
        && frozen0
        && level0 == level3
        && ran0 == 1;
    r.check("M13", 4, "the law and the immune system, on every CPU", fine, format_args!(
        "learned from {traces} runs of `linux-check shadow` (ok: {}); with \"{rule}\", pinned to CPU 3 (it ran on CPUs {ran3:#06b} since): {blocks3} block(s) told, immune {level3:?}, frozen: {frozen3}; the same on CPU 0 ({ran0:#06b}): {blocks0} block(s), immune {level0:?}, frozen: {frozen0}",
        ok(learned)));
}

fn code(r: &Ran) -> String {
    match r.ending {
        Some(Ending::Exited(n)) => alloc::format!("exit {n}"),
        Some(e) => alloc::format!("{e:?}"),
        None => "did not start".into(),
    }
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}
