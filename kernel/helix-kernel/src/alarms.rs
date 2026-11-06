//! The Linux personality's real-time timer (hito N15): `alarm`, `setitimer` and `getitimer`
//! with ITIMER_REAL. BusyBox's ping sends each echo from its SIGALRM handler, and the first N15
//! boot showed it stuck after one: `alarm` gave ENOSYS. A kernel thread keeps every process's
//! timer and sends SIGALRM to the process whose timer runs out, starting it again with its
//! interval if it has one. The timer is the process's (POSIX): a child does not get it, and
//! `execve` keeps it.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::linux::NS_PER_TICK;
use crate::signals::{self, Info};
use crate::trap::TICKS;
use crate::{processes, sched};

const SIGALRM: u8 = 14;
/// si_code of a signal the kernel sends itself, as Linux's for SIGALRM.
const SI_KERNEL: i32 = 0x80;

#[derive(Clone, Copy)]
struct Timer {
    /// The tick it runs out at, and its interval in ticks (0: once).
    at: u64,
    interval: u64,
}

static TIMERS: Global<BTreeMap<u64, Timer>> = Global::new(BTreeMap::new());
static STARTED: AtomicBool = AtomicBool::new(false);

fn timers() -> &'static mut BTreeMap<u64, Timer> {
    unsafe { &mut *TIMERS.get() }
}

fn ticks_of(ns: u64) -> u64 {
    ns.div_ceil(NS_PER_TICK)
}

/// The timer of process `pid` now: (nanoseconds left, interval in nanoseconds), (0, 0) if none.
pub fn get(pid: u64) -> (u64, u64) {
    without_interrupts(|| {
        let now = TICKS.load(Ordering::Relaxed);
        timers().get(&pid).map_or((0, 0), |t| (t.at.saturating_sub(now).max(1) * NS_PER_TICK, t.interval * NS_PER_TICK))
    })
}

/// Sets the timer of process `pid` to run out in `value_ns` (0: none), then every
/// `interval_ns` (0: once); what it was before, as `get`.
pub fn set(pid: u64, value_ns: u64, interval_ns: u64) -> (u64, u64) {
    if !STARTED.swap(true, Ordering::Relaxed) && sched::spawn_kernel("alarms", keeper, 0, false).is_none() {
        STARTED.store(false, Ordering::Relaxed);
    }
    let old = get(pid);
    without_interrupts(|| {
        let now = TICKS.load(Ordering::Relaxed);
        if value_ns == 0 {
            timers().remove(&pid);
        } else {
            timers().insert(pid, Timer { at: now + ticks_of(value_ns).max(1), interval: ticks_of(interval_ns) });
        }
    });
    old
}

/// The keeper: SIGALRM to every process whose timer ran out, then a sleep until the next one
/// (at most 100 ticks, so that a timer set meanwhile is not late by more than that).
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        let now = TICKS.load(Ordering::Relaxed);
        let due: Vec<u64> = without_interrupts(|| {
            let mut due = Vec::new();
            timers().retain(|&pid, t| {
                if t.at > now {
                    return true;
                }
                due.push(pid);
                if t.interval == 0 {
                    return false;
                }
                while t.at <= now {
                    t.at += t.interval;
                }
                true
            });
            due
        });
        for pid in due {
            if processes::threads(pid).is_empty() {
                without_interrupts(|| timers().remove(&pid));
                continue;
            }
            signals::send_process(pid, SIGALRM, Info { code: SI_KERNEL, ..Info::default() });
        }
        let next = without_interrupts(|| timers().values().map(|t| t.at).min());
        let now = TICKS.load(Ordering::Relaxed);
        sched::sleep(next.map_or(100, |at| at.saturating_sub(now).clamp(1, 100)));
    }
}
