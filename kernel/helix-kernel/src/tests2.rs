//! The boot test of hito N2 (docs/nucleo.md): user tasks in ring 3, isolation, system
//! calls, the kernel protected against itself, health and the cost of a system call.

use core::sync::atomic::Ordering;

use crate::memory::{self, NO_EXECUTE, WRITABLE};
use crate::sched::{self, Ending};
use crate::tests::{Report, wait_ticks};
use crate::{arch, heap, programs, task, trap};

const TASKS: u64 = 1000;

fn spawn(name: &'static str, elf: &[u8], arg: u64, owner: bool) -> u64 {
    task::spawn(name, elf, arg, owner, &[]).unwrap_or_else(|why| panic!("cannot start `{name}`: {why}"))
}

/// Ended by a page fault with exactly these error bits (present, write, user) at `address`?
fn page_fault(e: Option<Ending>, bits: u64, address: u64) -> bool {
    matches!(e, Some(Ending::Stopped { vector: 14, error, address: a, overflow: false, .. }) if error & 7 == bits && a == address)
}

fn general_protection(e: Option<Ending>) -> bool {
    matches!(e, Some(Ending::Stopped { vector: 13, .. }))
}

/// Recurses until its kernel stack runs out (hito N2.4): only a guard page stops it.
#[inline(never)]
#[allow(unconditional_recursion)]
fn deeper(n: u64) -> u64 {
    let room = [n; 64];
    core::hint::black_box(&room);
    deeper(n + 1).wrapping_add(room[7])
}

extern "sysv64" fn overflow_thread(_: u64) -> ! {
    deeper(0);
    unreachable!()
}

pub fn run(r: &mut Report) {
    // --- N2.1 two programs in ring 3, each in its own address space, both moving.
    let w1 = spawn("worker 1", programs::WORKER, 0, false);
    let w2 = spawn("worker 2", programs::WORKER, 0, false);
    wait_ticks(150);
    let a = [sched::syscalls(w1), sched::syscalls(w2)];
    wait_ticks(150);
    let b = [sched::syscalls(w1), sched::syscalls(w2)];
    let (r1, r2) = (sched::root_of(w1).unwrap_or(0), sched::root_of(w2).unwrap_or(0));
    let apart = r1 != r2 && r1 != memory::root() && r2 != memory::root();
    let moving = a[0] > 0 && a[1] > 0 && b[0] > a[0] && b[1] > a[1];
    r.check("N2", 1, "user tasks", moving && apart, format_args!(
        "two workers in ring 3 that never yield, address spaces {r1:#x} and {r2:#x}: {} -> {} and {} -> {} system calls",
        a[0], b[0], a[1], b[1]));

    // --- N2.2 isolation: each bad program is stopped where it misbehaves, and nobody else notices.
    let owner = spawn("owner", programs::OWNER, 0, true);
    wait_ticks(30);
    let kread = sched::wait(spawn("kread", programs::KREAD, 0, false));
    let other = sched::wait(spawn("otherwrite", programs::OTHERWRITE, 0, false));
    let cli = sched::wait(spawn("cli", programs::PRIVILEGED, 0, false));
    let hlt = sched::wait(spawn("hlt", programs::PRIVILEGED, 1, false));
    let out = sched::wait(spawn("out", programs::PRIVILEGED, 2, false));
    let before = [sched::syscalls(owner), sched::syscalls(w1), sched::syscalls(w2)];
    wait_ticks(100);
    let after = [sched::syscalls(owner), sched::syscalls(w1), sched::syscalls(w2)];
    let stopped = page_fault(kread, 0b101, 0xffff_ffff_8000_0000) // present, read, from ring 3
        && page_fault(other, 0b110, task::OWNER_PAGE) // not present, write, from ring 3
        && general_protection(cli)
        && general_protection(hlt)
        && general_protection(out);
    let others = sched::running(owner) && before.iter().zip(after).all(|(b, a)| a > *b);
    r.check("N2", 2, "isolation", stopped && others, format_args!(
        "reading the kernel, writing where `owner` keeps its page, cli, hlt and out: all stopped there with their cause ({}); owner (its page intact) and both workers kept going ({})",
        if stopped { "ok" } else { "FAILED" }, if others { "ok" } else { "FAILED" }));

    // --- N2.3 system calls, and calls made the wrong way.
    let badsys = sched::wait(spawn("badsys", programs::BADSYS, 0, false));
    r.check("N2", 3, "system calls", badsys == Some(Ending::Exited(0)) && sched::running(owner), format_args!(
        "write, yield, time and exit work; a call that does not exist, the kernel's memory, memory nobody has, a wrapping address and a length past the limit each came back as an error: {badsys:?}"));

    // --- N2.4 the kernel protected against itself.
    let root = memory::root();
    let code = run as fn(&mut Report) as usize as u64;
    let data = &trap::EXEC_FAULTS as *const _ as u64;
    let rights = |at: u64| memory::lookup(root, at).map_or(0, |(_, f)| f);
    let wx = rights(code) & (WRITABLE | NO_EXECUTE) == 0 // code: not writable, executable
        && rights(data) & (WRITABLE | NO_EXECUTE) == WRITABLE | NO_EXECUTE // data: writable, not executable
        && rights(helix_bootinfo::PHYSICAL_OFFSET) & NO_EXECUTE != 0;
    let byte = unsafe { (code as *const u8).read_volatile() };
    let code_write_refused =
        !trap::try_write(code as *mut u8, 0x90) && unsafe { (code as *const u8).read_volatile() } == byte;
    let probe: extern "C" fn() = unsafe { core::mem::transmute(trap::EXEC_PROBE.as_ptr()) };
    probe();
    let data_exec_refused = trap::EXEC_FAULTS.load(Ordering::Relaxed) == 1;
    let user_overflow = sched::wait(spawn("overflow", programs::OVERFLOW, 0, false));
    let user_caught = matches!(user_overflow, Some(Ending::Stopped { overflow: true, .. }));
    let kernel_overflow = sched::spawn_kernel("overflow", overflow_thread, 0, true).and_then(sched::wait);
    let kernel_caught = matches!(kernel_overflow, Some(Ending::Stopped { vector: 8, overflow: true, .. }));
    r.check("N2", 4, "the kernel protected", wx && code_write_refused && data_exec_refused && user_caught && kernel_caught,
        format_args!(
            "W^X with NX ({}); writing the kernel's code faulted and changed nothing ({}); running its data faulted ({}); a task's stack overflow stopped at its guard page ({}); a kernel thread's too ({})",
            ok(wx), ok(code_write_refused), ok(data_exec_refused), ok(user_caught), ok(kernel_caught)));

    // --- N2.5 health: a thousand tasks made and ended one after another, nothing lost.
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let mut ended_right = 0;
    for i in 0..TASKS {
        if sched::wait(spawn("quick", programs::QUICK, i, false)) == Some(Ending::Exited(i)) {
            ended_right += 1;
        }
    }
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    r.check("N2", 5, "health", ended_right == TASKS && frames_after == frames_before && heap_after == heap_before, format_args!(
        "{ended_right} of {TASKS} tasks made, run and ended with their own exit code; free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes"));

    // --- N2.6 what an empty system call costs, measured alone: rdtsc counts the time of the
    // whole machine, and the workers and `owner` never give their turn up.
    for id in [w1, w2, owner] {
        sched::end(id);
        sched::wait(id);
    }
    let cost = sched::wait(spawn("bench", programs::BENCH, 0, false));
    let cycles = match cost {
        Some(Ending::Exited(c)) => c,
        _ => 0,
    };
    r.check("N2", 6, "measured", cycles > 0, format_args!(
        "an empty system call costs {cycles} cycles, round trip from ring 3 (rdtsc in the task, 100 000 calls, with no other task running; this emulated machine, {} cycles per timer tick)",
        cycles_per_tick()));
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

/// A sense of scale for the number above: how many cycles one timer tick lasts.
fn cycles_per_tick() -> u64 {
    let t0 = trap::TICKS.load(Ordering::Relaxed);
    while trap::TICKS.load(Ordering::Relaxed) == t0 {
        sched::sleep(1);
    }
    let (c1, t1) = (arch::cycles(), trap::TICKS.load(Ordering::Relaxed));
    wait_ticks(20);
    let (c2, t2) = (arch::cycles(), trap::TICKS.load(Ordering::Relaxed));
    (c2 - c1) / (t2 - t1).max(1)
}
