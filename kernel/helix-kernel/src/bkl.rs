//! Mejora 13: the big kernel lock (docs/nucleo.md). Inside the kernel, one CPU at a time; the
//! programs, on all of them at once. Every entry to the kernel (a system call, an interrupt, an
//! exception) takes it, unless this CPU has it already (an interrupt of a kernel thread, a fault
//! inside a call), and the way back to ring 3 lets it go. A kernel thread has it while it runs,
//! and the idle loop waits without it. So everything `without_interrupts` protected on one CPU
//! stays protected: while it runs, no other CPU is in the kernel either.
//!
//! A ticket lock, so that the CPUs that wait get in in their order. It is let go by trap_common
//! once the CPU is on the stack of what it goes back to (`PerCpu::exit`, EXIT_RELEASE): until
//! then it is still on the stack of the thread it leaves, which another CPU could free
//! (sched::reap) as soon as it had the lock.
//!
//! While the boot CPU is the only one in the scheduler (SOLO: always with -smp 1), it keeps the
//! lock for good, and no entry pays for taking it and letting it go.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::smp::{self, EXIT_RELEASE, IDLE};
use crate::trap::TrapFrame;

/// The next ticket to hand out; the boot CPU has had ticket 0 since boot (it runs the boot
/// thread).
#[unsafe(link_section = ".data.hot")]
static NEXT: AtomicU32 = AtomicU32::new(1);
/// The ticket whose CPU is inside. Only that CPU changes it, with one increment (trap_common).
#[unsafe(link_section = ".data.hot")]
pub static NOW: AtomicU32 = AtomicU32::new(0);
/// Only the boot CPU is in the scheduler: it holds the lock all the time. smp::start clears it
/// on the boot CPU, which holds the lock then, before it starts any other.
#[unsafe(link_section = ".data.hot")]
pub static SOLO: AtomicBool = AtomicBool::new(true);

/// On every entry to the kernel: takes the lock if this CPU does not have it yet, and waits
/// for it meanwhile, with interrupts off. Whether it took it now (the CPU came from ring 3 or
/// from its idle loop).
#[inline(always)]
pub fn enter() -> bool {
    let cpu = smp::this();
    if cpu.holds_bkl {
        return false;
    }
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    if NOW.load(Ordering::Acquire) != ticket {
        wait_for(ticket);
    }
    cpu.holds_bkl = true;
    true
}

/// Another CPU is inside: waits for `ticket`'s turn (out of the entry's way), with interrupts
/// off. Meanwhile it does the TLB flushes the one inside may ask for and wait for (tlb.rs): it
/// cannot take their interrupt, and the one inside would wait for it for ever. What it waited is
/// counted for S6 (`PerCpu::lock_waits`, `lock_cycles`).
#[inline(never)]
fn wait_for(ticket: u32) {
    let start = crate::arch::cycles();
    while NOW.load(Ordering::Acquire) != ticket {
        smp::flush_if_asked();
        core::hint::spin_loop();
    }
    let cpu = smp::this();
    cpu.lock_waits.fetch_add(1, Ordering::Relaxed);
    cpu.lock_cycles.fetch_add(crate::arch::cycles() - start, Ordering::Relaxed);
}

/// On the way out to `next`: if it is ring 3, or this CPU's idle loop, the lock goes (trap_common
/// lets it go once it is on that frame's stack). A kernel thread keeps it, and so does the boot
/// CPU while it is the only one (SOLO).
#[inline(always)]
pub fn leave_for(next: *const TrapFrame) {
    if SOLO.load(Ordering::Relaxed) {
        return;
    }
    let cpu = smp::this();
    if cpu.holds_bkl && (unsafe { (*next).cs } & 3 == 3 || cpu.current == IDLE) {
        cpu.holds_bkl = false;
        cpu.exit |= EXIT_RELEASE;
    }
}
