# Diagnostic only (never committed): ONLY=D7, `linux-check signal` many times, with the child's
# pause swept, and a watchdog that dumps the scheduler's table if a run takes too long.
# Applied to the worktree; undone with `git checkout -- kernel/`.
import re

K = "C:/Users/marcos/dev/helix-os-n5/kernel/"

def edit(path, old, new):
    p = K + path
    s = open(p, encoding="utf-8").read()
    assert s.count(old) == 1, (path, old[:60])
    open(p, "w", encoding="utf-8", newline="\n").write(s.replace(old, new))

# sched.rs: dump()
edit("helix-kernel/src/sched.rs", "/// The address space of thread `id`.\n",
'''/// DIAG (never committed): every thread, as the scheduler sees it.
pub fn dump() {
    without_interrupts(|| {
        let s = sched();
        kprintln!("DIAG: tick {} current slot {} switches {}", TICKS.load(Ordering::Relaxed), s.current, SWITCHES.load(Ordering::Relaxed));
        for (i, t) in s.slots.iter().enumerate() {
            let Some(t) = t.as_ref() else { continue };
            let f = unsafe { &*t.frame };
            let sig = t.linux.as_deref().map(|l| (l.pid, l.signals.pending, l.signals.blocked));
            kprintln!(
                "DIAG: slot {i} id {} `{}` user {} ending {:?} wake_at {} blocked_on {:?} deadline {} frozen {} limited {} idle {} signal_ready {} restarting {} syscalls {} rip {:#x} cs {:#x} rax {:#x} rsp {:#x} linux (pid, pending, blocked) {:?}",
                t.id, t.name, t.user, t.ending, t.wake_at, t.blocked_on, t.deadline, t.frozen, t.limited, t.idle,
                t.signal_ready, t.restarting, t.syscalls, f.rip, f.cs, f.rax, f.rsp, sig
            );
        }
    })
}

/// The address space of thread `id`.
''')

# tests.rs: ONLY=D7
edit("helix-kernel/src/tests.rs", "    if let Some((only, _)) = crate::files::get(\"only\") {\n",
'''    if let Some((only, _)) = crate::files::get("only")
        && only.starts_with(b"D7")
    {
        kprintln!("HELIX-KERNEL: only D7 (a diagnostic, never a pass)");
        match crate::storage::start() {
            Ok(()) => crate::tests7::diag(),
            Err(why) => kprintln!("HELIX-KERNEL: the disk did not start: {why}"),
        }
        arch::exit(EXIT_FAIL);
    }
    if let Some((only, _)) = crate::files::get("only") {
''')

# tests7.rs: diag()
edit("helix-kernel/src/tests7.rs", "pub fn run(r: &mut Report) {\n",
'''static LAST: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static RUN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

extern "sysv64" fn watchdog(_: u64) -> ! {
    use core::sync::atomic::Ordering::Relaxed;
    let mut dumped = 0;
    loop {
        sched::nap(2000, || false);
        let now = crate::trap::TICKS.load(Relaxed);
        if now - LAST.load(Relaxed) > 40_000 {
            kprintln!("DIAG: run {} has taken {} ticks", RUN.load(Relaxed), now - LAST.load(Relaxed));
            sched::dump();
            dumped += 1;
            if dumped == 3 {
                arch::exit(arch::EXIT_FAIL);
            }
        }
    }
}

/// DIAG (never committed): `linux-check signal` again and again, the child's pause swept.
pub fn diag() {
    use core::sync::atomic::Ordering::Relaxed;
    let ticks = || crate::trap::TICKS.load(Relaxed);
    LAST.store(ticks(), Relaxed);
    sched::spawn_kernel("watchdog", watchdog, 0, false).expect("a stack");
    let pauses: [&[u8]; 8] = [b"0", b"50000", b"200000", b"500000", b"1000000", b"2000000", b"5000000", b"20000000"];
    let mut n = 0;
    let mut bad = 0;
    for round in 0..40 {
        for pause in pauses {
            n += 1;
            RUN.store(n, Relaxed);
            let t0 = ticks();
            LAST.store(t0, Relaxed);
            let ran = boot_file("linux-check", &[b"linux-check", b"signal", pause]);
            let took = ticks() - t0;
            if ran.code() != 0 || took > 4000 {
                bad += 1;
                kprintln!("DIAG: run {n} pause {} exit {} in {took} ticks: {}", text(pause.as_ref()), ran.code(), text(&ran.stdout));
            }
        }
        kprintln!("DIAG: round {round}: {n} runs, {bad} odd");
    }
    kprintln!("DIAG: done, {n} runs, {bad} odd");
}

pub fn run(r: &mut Report) {
''')

# linux-check: `signal [pause in ns]`
edit("linux-check/src/main.rs", '        Some("signal") => signal(),\n',
     '        Some("signal") => signal(std::env::args().nth(2).and_then(|a| a.parse().ok()).unwrap_or(20_000_000)),\n')
edit("linux-check/src/main.rs", "fn signal() -> ! {\n", "fn signal(pause_ns: u64) -> ! {\n")
edit("linux-check/src/main.rs", "        let pause = [0u64, 20_000_000]; // 20 ms\n", "        let pause = [0u64, pause_ns];\n")
print("patched")
