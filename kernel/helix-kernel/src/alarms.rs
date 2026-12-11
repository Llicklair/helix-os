//! The Linux personality's real-time timer (hito N15): `alarm`, `setitimer` and `getitimer`
//! with ITIMER_REAL. BusyBox's ping sends each echo from its SIGALRM handler, and the first N15
//! boot showed it stuck after one: `alarm` gave ENOSYS. A kernel thread keeps every process's
//! timer and sends SIGALRM to the process whose timer runs out, starting it again with its
//! interval if it has one. The timer is the process's (POSIX): a child does not get it, and
//! `execve` keeps it.
//!
//! T2 (docs/ampliacion.md): POSIX's timers too (timer_create and the rest), as Linux 6.8's, kept
//! by the same thread:
//! - each a process's, numbered from 0; a child has none, and `execve` deletes them;
//! - of CLOCK_REALTIME, CLOCK_MONOTONIC or CLOCK_BOOTTIME (the CPU's clocks: EINVAL, not yet; the
//!   alarm clocks: EPERM, as for whoever lacks CAP_WAKE_ALARM);
//! - each run out is a signal (SIGEV_SIGNAL, to the process; SIGEV_THREAD_ID, to one of its
//!   threads, as glibc's SIGEV_THREAD uses it), or nothing (SIGEV_NONE), with si_code SI_TIMER,
//!   the timer's number, its overruns and its sigval;
//! - a run out while its last signal is still pending is an overrun of that signal, not another
//!   one (timer_getoverrun);
//! - setting one wakes the thread at once (`kick`): a timer of a few milliseconds is not late by
//!   the thread's sleep.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::linux::{NS_PER_TICK, Task};
use crate::signals::{self, Info, SI_TIMER};
use crate::syscall::{copy_from_user, copy_to_user};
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
/// The keeper's thread, plus one (0: not yet); and whether a timer changed since it last looked.
static KEEPER: AtomicU64 = AtomicU64::new(0);
static CHANGED: AtomicBool = AtomicBool::new(false);

/// T2: a POSIX timer: the tick it runs out next (None: disarmed), its interval in ticks, its clock,
/// what it does (SIGEV_*), with which signal, to which thread, with which sigval, and the overruns
/// of its last signal.
#[derive(Clone, Copy)]
struct Posix {
    clock: u64,
    at: Option<u64>,
    interval: u64,
    notify: u32,
    sig: u8,
    tid: u64,
    value: u64,
    overruns: i32,
}

static POSIX: Global<BTreeMap<(u64, u32), Posix>> = Global::new(BTreeMap::new());

fn posix() -> &'static mut BTreeMap<(u64, u32), Posix> {
    unsafe { &mut *POSIX.get() }
}

/// The keeper, started if it is not; and woken: a timer changed.
fn kick() {
    if !STARTED.swap(true, Ordering::Relaxed) {
        match sched::spawn_kernel("alarms", keeper, 0, false) {
            Some(id) => KEEPER.store(id + 1, Ordering::Relaxed),
            None => STARTED.store(false, Ordering::Relaxed),
        }
    }
    CHANGED.store(true, Ordering::Release);
    if let Some(id) = KEEPER.load(Ordering::Relaxed).checked_sub(1) {
        sched::wake_thread(id);
    }
}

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
    kick();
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

/// The keeper: SIGALRM to every process whose timer ran out, and what each POSIX timer that ran
/// out does; then a sleep until the next one (at most 100 ticks), which `kick` cuts short.
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        CHANGED.store(false, Ordering::Release);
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
        run_posix(now);
        let next = without_interrupts(|| {
            let real = timers().values().map(|t| t.at).min();
            let mine = posix().values().filter_map(|t| t.at).min();
            match (real, mine) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        });
        let now = TICKS.load(Ordering::Relaxed);
        let ticks = next.map_or(100, |at| at.saturating_sub(now).clamp(1, 100));
        sched::nap(ticks, || CHANGED.load(Ordering::Acquire));
    }
}

/// T2: what the POSIX timers that ran out by tick `now` do.
fn run_posix(now: u64) {
    // (pid, id, the timer, how many times it ran out)
    let due: Vec<(u64, u32, Posix, u64)> = without_interrupts(|| {
        let mut due = Vec::new();
        for (&(pid, id), t) in posix().iter_mut() {
            let Some(at) = t.at.filter(|&at| at <= now) else { continue };
            let times = (now - at).checked_div(t.interval).map_or(1, |n| n + 1);
            t.at = (t.interval != 0).then(|| at + times * t.interval);
            due.push((pid, id, *t, times));
        }
        due
    });
    for (pid, id, t, times) in due {
        if processes::threads(pid).is_empty() {
            forget(pid);
            continue;
        }
        let extra = (times - 1).min(i32::MAX as u64) as i32;
        let info = Info { code: SI_TIMER, pid: id, status: extra, value: t.value };
        let overruns = match t.notify {
            SIGEV_NONE => continue,
            SIGEV_THREAD_ID => {
                if signals::overran(t.tid, true, t.sig, id, extra + 1) {
                    None
                } else {
                    signals::send_thread(t.tid, t.sig, info);
                    Some(extra)
                }
            }
            _ => {
                if signals::overran(pid, false, t.sig, id, extra + 1) {
                    None
                } else {
                    signals::send_process(pid, t.sig, info);
                    Some(extra)
                }
            }
        };
        without_interrupts(|| {
            if let Some(t) = posix().get_mut(&(pid, id)) {
                t.overruns = match overruns {
                    Some(o) => o,
                    None => t.overruns.saturating_add(extra + 1),
                };
            }
        });
    }
}

const SIGEV_SIGNAL: u32 = 0;
const SIGEV_NONE: u32 = 1;
const SIGEV_THREAD_ID: u32 = 4;
const TIMER_ABSTIME: u64 = 1;
const CLOCK_REALTIME: u64 = 0;
const CLOCK_MONOTONIC: u64 = 1;
const CLOCK_BOOTTIME: u64 = 7;
const SIGALRM_DEFAULT: u8 = SIGALRM;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const EPERM: i64 = 1;
const EAGAIN: i64 = 11;
/// Timers a process may have (Linux counts them against RLIMIT_SIGPENDING).
const MOST: usize = 4096;

/// T2: execve, or the process's end: its POSIX timers go.
pub fn forget(pid: u64) {
    without_interrupts(|| posix().retain(|&(p, _), _| p != pid));
}

/// timer_create(clockid, sevp, timerid).
pub fn timer_create(p: &Task, clock: u64, sevp: u64, out: u64) -> i64 {
    match clock {
        CLOCK_REALTIME | CLOCK_MONOTONIC | CLOCK_BOOTTIME => {}
        8 | 9 => return -EPERM, // the alarm clocks: CAP_WAKE_ALARM
        _ => return -EINVAL,
    }
    let pid = p.pid;
    let id = without_interrupts(|| (0u32..).find(|&i| !posix().contains_key(&(pid, i))).unwrap_or(0));
    // Without one: SIGALRM to the process, its sigval the timer's number.
    let (mut notify, mut sig, mut tid, mut value) = (SIGEV_SIGNAL, SIGALRM_DEFAULT, 0, id as u64);
    if sevp != 0 {
        let mut e = [0u8; 20];
        if !copy_from_user(sevp, &mut e) {
            return -EFAULT;
        }
        value = u64::from_le_bytes(e[0..8].try_into().unwrap());
        let signo = i32::from_le_bytes(e[8..12].try_into().unwrap());
        notify = u32::from_le_bytes(e[12..16].try_into().unwrap());
        match notify {
            SIGEV_NONE => {}
            SIGEV_SIGNAL | SIGEV_THREAD_ID => {
                if !(1..=64).contains(&signo) {
                    return -EINVAL;
                }
                sig = signo as u8;
                if notify == SIGEV_THREAD_ID {
                    tid = i32::from_le_bytes(e[16..20].try_into().unwrap()) as u64;
                    if !processes::threads(pid).contains(&tid) {
                        return -EINVAL; // a thread of its own process only
                    }
                }
            }
            _ => return -EINVAL, // SIGEV_THREAD is glibc's, on top of SIGEV_THREAD_ID
        }
    }
    if without_interrupts(|| posix().keys().filter(|&&(p, _)| p == pid).count()) >= MOST {
        return -EAGAIN;
    }
    if !copy_to_user(out, &(id as i32).to_le_bytes()) {
        return -EFAULT;
    }
    let t = Posix { clock, at: None, interval: 0, notify, sig, tid, value, overruns: 0 };
    without_interrupts(|| posix().insert((pid, id), t));
    0
}

fn timer_of(p: &Task, id: u64) -> Option<(u64, u32)> {
    let key = (p.pid, u32::try_from(id).ok()?);
    without_interrupts(|| posix().contains_key(&key)).then_some(key)
}

/// A struct itimerspec of a timer: (interval, value left), in nanoseconds.
fn itimerspec(interval: u64, left: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    for (i, ns) in [interval, left].into_iter().enumerate() {
        b[i * 16..i * 16 + 8].copy_from_slice(&(ns / 1_000_000_000).to_le_bytes());
        b[i * 16 + 8..i * 16 + 16].copy_from_slice(&(ns % 1_000_000_000).to_le_bytes());
    }
    b
}

/// What timer `key` has left now: (interval, value left), in nanoseconds; armed, at least a tick.
fn left(key: (u64, u32)) -> (u64, u64) {
    let now = TICKS.load(Ordering::Relaxed);
    without_interrupts(|| {
        posix().get(&key).map_or((0, 0), |t| {
            (t.interval * NS_PER_TICK, t.at.map_or(0, |at| at.saturating_sub(now).max(1) * NS_PER_TICK))
        })
    })
}

/// timer_settime(timerid, flags, new, old).
pub fn timer_settime(p: &Task, id: u64, flags: u64, new: u64, old: u64) -> i64 {
    let Some(key) = timer_of(p, id) else { return -EINVAL };
    if flags & !TIMER_ABSTIME != 0 {
        return -EINVAL;
    }
    let mut v = [0u8; 32];
    if !copy_from_user(new, &mut v) {
        return -EFAULT;
    }
    let word = |at: usize| u64::from_le_bytes(v[at..at + 8].try_into().unwrap());
    let (isec, insec, vsec, vnsec) = (word(0), word(8), word(16), word(24));
    if insec >= 1_000_000_000 || vnsec >= 1_000_000_000 || (isec as i64) < 0 || (vsec as i64) < 0 {
        return -EINVAL;
    }
    let ns = |s: u64, n: u64| s.saturating_mul(1_000_000_000).saturating_add(n);
    let (interval, value) = (ns(isec, insec), ns(vsec, vnsec));
    if old != 0 {
        let (i, l) = left(key);
        if !copy_to_user(old, &itimerspec(i, l)) {
            return -EFAULT;
        }
    }
    let now = TICKS.load(Ordering::Relaxed);
    let clock = without_interrupts(|| posix().get(&key).map_or(CLOCK_MONOTONIC, |t| t.clock));
    let at = if value == 0 {
        None
    } else if flags & TIMER_ABSTIME != 0 {
        // Absolute: since boot, or (CLOCK_REALTIME) since 1970, the firmware's time at boot off.
        let since_boot =
            if clock == CLOCK_REALTIME { value.saturating_sub(crate::linux::realtime_base_ns()) } else { value };
        Some(since_boot.div_ceil(NS_PER_TICK).max(now))
    } else {
        Some(now + ticks_of(value).max(1))
    };
    without_interrupts(|| {
        if let Some(t) = posix().get_mut(&key) {
            t.at = at;
            t.interval = ticks_of(interval);
            t.overruns = 0;
        }
    });
    kick();
    0
}

/// timer_gettime(timerid, curr).
pub fn timer_gettime(p: &Task, id: u64, at: u64) -> i64 {
    let Some(key) = timer_of(p, id) else { return -EINVAL };
    let (i, l) = left(key);
    if copy_to_user(at, &itimerspec(i, l)) { 0 } else { -EFAULT }
}

/// timer_getoverrun(timerid): the overruns of its last signal.
pub fn timer_getoverrun(p: &Task, id: u64) -> i64 {
    let Some(key) = timer_of(p, id) else { return -EINVAL };
    without_interrupts(|| posix().get(&key).map_or(0, |t| t.overruns.max(0) as i64))
}

/// timer_delete(timerid).
pub fn timer_delete(p: &Task, id: u64) -> i64 {
    let Some(key) = timer_of(p, id) else { return -EINVAL };
    without_interrupts(|| posix().remove(&key));
    0
}
