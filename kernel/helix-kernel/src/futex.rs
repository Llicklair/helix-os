//! futex of the Linux personality (hito N8), as Linux's manual page describes it: what C
//! libraries build their mutexes, condition variables and pthread_join on. A thread waits on
//! a word of its process's memory while it holds a value; another wakes it.
//!
//! The queues are the kernel's, by (address space, address): private futexes and the others
//! are the same here, because no memory is shared between processes yet. A wait remembers it
//! was woken (`Waiting::woken`): the thread makes the same call again when it runs, and only
//! then does it return, with 0, ETIMEDOUT, or EINTR if a signal cut it short.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::arch::{Global, without_interrupts};
use crate::linux::{self, Task};
use crate::sched;
use crate::signals;
use crate::syscall::copy_from_user;
use crate::trap::{TICKS, TrapFrame};

const WAIT: u64 = 0;
const WAKE: u64 = 1;
const REQUEUE: u64 = 3;
const CMP_REQUEUE: u64 = 4;
const WAIT_BITSET: u64 = 9;
const WAKE_BITSET: u64 = 10;
const PRIVATE: u64 = 128;
const CLOCK_REALTIME: u64 = 256;

const EAGAIN: i64 = 11;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const ETIMEDOUT: i64 = 110;

/// A thread's wait on a futex: where, for which bits, until when, and whether it was woken.
pub struct Waiting {
    key: (u64, u64),
    until: Option<u64>,
    pub woken: bool,
}

/// Who waits on each futex, in the order they came: (thread, bits).
static QUEUES: Global<BTreeMap<(u64, u64), Vec<(u64, u32)>>> = Global::new(BTreeMap::new());

fn queues() -> &'static mut BTreeMap<(u64, u64), Vec<(u64, u32)>> {
    unsafe { &mut *QUEUES.get() }
}

/// futex(uaddr, op, val, timeout or val2, uaddr2, val3) of the running thread.
pub fn futex(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let Some(t) = sched::linux_task() else { return frame };
    let (at, op, val, timeout, at2, val3) = (f.rdi, f.rsi, f.rdx, f.r10, f.r8, f.r9);
    let root = t.root;
    match op & !(PRIVATE | CLOCK_REALTIME) {
        WAIT => wait(t, frame, at, val as u32, timeout, false, false, u32::MAX),
        WAIT_BITSET if val3 as u32 == 0 => signals::done(frame, -EINVAL),
        WAIT_BITSET => wait(t, frame, at, val as u32, timeout, true, op & CLOCK_REALTIME != 0, val3 as u32),
        WAKE => signals::done(frame, wake(root, at, val as u32 as u64, u32::MAX)),
        WAKE_BITSET if val3 as u32 == 0 => signals::done(frame, -EINVAL),
        WAKE_BITSET => signals::done(frame, wake(root, at, val as u32 as u64, val3 as u32)),
        REQUEUE => signals::done(frame, requeue(root, at, val as u32 as u64, timeout as u32 as u64, at2)),
        CMP_REQUEUE => match word(at) {
            Ok(now) if now != val3 as u32 => signals::done(frame, -EAGAIN),
            Ok(_) => signals::done(frame, requeue(root, at, val as u32 as u64, timeout as u32 as u64, at2)),
            Err(e) => signals::done(frame, e),
        },
        _ => signals::done(frame, linux::not_here_now(f.rax)),
    }
}

/// The 32-bit word at `at` of the running thread's memory.
fn word(at: u64) -> Result<u32, i64> {
    if at % 4 != 0 {
        return Err(-EINVAL);
    }
    let mut w = [0u8; 4];
    if !copy_from_user(at, &mut w) {
        return Err(-EFAULT);
    }
    Ok(u32::from_le_bytes(w))
}

/// FUTEX_WAIT and FUTEX_WAIT_BITSET: if the word at `at` is still `val`, the thread waits until
/// it is woken (for `bits`), its time runs out (`timeout`: relative, or `absolute` for
/// WAIT_BITSET), or a signal cuts it short.
#[allow(clippy::too_many_arguments)]
fn wait(
    t: &mut Task,
    frame: *mut TrapFrame,
    at: u64,
    val: u32,
    timeout: u64,
    absolute: bool,
    realtime: bool,
    bits: u32,
) -> *mut TrapFrame {
    let now = TICKS.load(Ordering::Relaxed);
    let me = sched::current_task().0;
    if let Some(w) = &t.futex {
        // The same call again, after waiting.
        let (woken, until, key) = (w.woken, w.until, w.key);
        if woken {
            t.futex = None;
            return signals::done(frame, 0);
        }
        if until.is_some_and(|u| now >= u) {
            remove(key, me);
            t.futex = None;
            return signals::done(frame, -ETIMEDOUT);
        }
        if signals::cut_short() {
            remove(key, me);
            t.futex = None;
            return signals::interrupted(frame, false);
        }
        return wait_on(until, frame);
    }
    let value = match word(at) {
        Ok(value) => value,
        Err(e) => return signals::done(frame, e),
    };
    if value != val {
        return signals::done(frame, -EAGAIN);
    }
    let until = if timeout == 0 {
        None
    } else {
        match linux::deadline(timeout, absolute, realtime) {
            Ok(until) => Some(until),
            Err(e) => return signals::done(frame, e),
        }
    };
    if until.is_some_and(|u| now >= u) {
        return signals::done(frame, -ETIMEDOUT);
    }
    if signals::cut_short() {
        return signals::interrupted(frame, false);
    }
    let key = (t.root, at);
    without_interrupts(|| queues().entry(key).or_default().push((me, bits)));
    t.futex = Some(Waiting { key, until, woken: false });
    wait_on(until, frame)
}

fn wait_on(until: Option<u64>, frame: *mut TrapFrame) -> *mut TrapFrame {
    match until {
        Some(until) => sched::wait_until(until, frame),
        None => sched::wait_for_answer(frame),
    }
}

/// Takes thread `id` out of the queue of `key`.
fn remove(key: (u64, u64), id: u64) {
    without_interrupts(|| {
        if let Some(q) = queues().get_mut(&key) {
            q.retain(|&(t, _)| t != id);
            if q.is_empty() {
                queues().remove(&key);
            }
        }
    })
}

/// Thread `id` ended: it waits on no futex any more.
pub fn forget(id: u64) {
    if let Some(t) = sched::linux_of(id)
        && let Some(w) = t.futex.take()
    {
        remove(w.key, id);
    }
}

/// Wakes up to `n` threads waiting on the futex at `at` of address space `root` for any of
/// `bits`: how many.
pub fn wake(root: u64, at: u64, n: u64, bits: u32) -> i64 {
    without_interrupts(|| {
        let Some(q) = queues().get_mut(&(root, at)) else { return 0 };
        let mut woken = 0;
        let mut i = 0;
        while i < q.len() && woken < n {
            let (id, want) = q[i];
            if want & bits == 0 {
                i += 1;
                continue;
            }
            q.remove(i);
            if let Some(t) = sched::linux_of(id)
                && let Some(w) = t.futex.as_mut()
            {
                w.woken = true;
            }
            sched::wake_task(id);
            woken += 1;
        }
        if q.is_empty() {
            queues().remove(&(root, at));
        }
        woken as i64
    })
}

/// FUTEX_REQUEUE: wakes up to `n` waiters of `at`, and moves up to `moved` more to `to`: how
/// many it woke and moved.
fn requeue(root: u64, at: u64, n: u64, moved: u64, to: u64) -> i64 {
    let woken = wake(root, at, n, u32::MAX);
    without_interrupts(|| {
        let Some(q) = queues().get_mut(&(root, at)) else { return woken };
        let k = (moved as usize).min(q.len());
        let taken: Vec<(u64, u32)> = q.drain(..k).collect();
        if q.is_empty() {
            queues().remove(&(root, at));
        }
        for &(id, _) in &taken {
            if let Some(t) = sched::linux_of(id)
                && let Some(w) = t.futex.as_mut()
            {
                w.key = (root, to);
            }
        }
        queues().entry((root, to)).or_default().extend(taken);
        woken + k as i64
    })
}

/// Threads waiting on futexes now (for the health checks).
pub fn waiting() -> usize {
    without_interrupts(|| queues().values().map(Vec::len).sum())
}
