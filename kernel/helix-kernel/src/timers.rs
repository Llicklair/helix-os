//! eventfd and timerfd of the Linux personality (hito N13), as eventfd(2) and timerfd_create(2)
//! describe them: GLib wakes its main loops with the first, and WebKit's three processes keep
//! their timers in the second.
//!
//! - An eventfd is a counter: a write adds to it, a read takes it whole (or one, with
//!   EFD_SEMAPHORE), and a reader of 0 waits for a write.
//! - A timerfd is a clock's alarm: settime arms it (once, or every so often), and a read takes
//!   how many times it went off since. A reader of none waits until the next; poll sees it
//!   ready from then on, and wakes at that tick.
//!
//! Times are the kernel's ticks (NS_PER_TICK each): an alarm goes off at the first tick at or
//! after the time asked for. CLOCK_REALTIME is the firmware's time at boot plus the ticks
//! (linux.rs), so an absolute time of that clock is taken back to ticks.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::sync::atomic::Ordering;

use crate::linux::{self, Fd, NS_PER_TICK, Open, Step, Task, What};
use crate::sched;
use crate::syscall::{copy_from_user, copy_to_user};
use crate::trap::TICKS;

const EFD_SEMAPHORE: u64 = 1;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
const TFD_TIMER_ABSTIME: u64 = 1;
const TFD_TIMER_CANCEL_ON_SET: u64 = 2;

const CLOCK_REALTIME: u64 = 0;
const CLOCK_MONOTONIC: u64 = 1;
const CLOCK_BOOTTIME: u64 = 7;
const CLOCK_REALTIME_ALARM: u64 = 8;
const CLOCK_BOOTTIME_ALARM: u64 = 9;

const EAGAIN: i64 = 11;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;
const EBADF: i64 = 9;

/// What an eventfd is: its count, whether reads take one at a time, and who waits for it.
pub struct Counter {
    value: u64,
    semaphore: bool,
    waiting: Vec<u64>,
}

/// What a timerfd is: whether its clock is CLOCK_REALTIME's, the tick it goes off next (none:
/// disarmed), every how many ticks after that (0: once), how many times it went off and was not
/// read yet, and who waits for it.
pub struct Timer {
    realtime: bool,
    next: Option<u64>,
    every: u64,
    expired: u64,
    waiting: Vec<u64>,
}

fn wake(waiting: &mut Vec<u64>) {
    for id in waiting.drain(..) {
        sched::wake_task(id);
    }
}

fn now() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

impl Counter {
    pub fn events(&self, events: u16) -> u16 {
        (if self.value > 0 { events & 1 } else { 0 }) | if self.value < u64::MAX - 1 { events & 4 } else { 0 }
    }

    pub fn wait(&mut self, id: u64) {
        if !self.waiting.contains(&id) {
            self.waiting.push(id);
        }
    }
}

impl Timer {
    /// Counts what went off up to now.
    fn settle(&mut self) {
        let now = now();
        let Some(next) = self.next else { return };
        if now < next {
            return;
        }
        if self.every == 0 {
            self.expired += 1;
            self.next = None;
        } else {
            let times = (now - next) / self.every + 1;
            self.expired += times;
            self.next = Some(next + times * self.every);
        }
    }

    pub fn events(&mut self, events: u16) -> u16 {
        self.settle();
        if self.expired > 0 { events & 1 } else { 0 }
    }

    /// The tick it goes off next, for a poll that waits on it.
    pub fn next(&mut self) -> Option<u64> {
        self.settle();
        if self.expired > 0 { Some(now()) } else { self.next }
    }

    pub fn wait(&mut self, id: u64) {
        if !self.waiting.contains(&id) {
            self.waiting.push(id);
        }
    }
}

fn install(p: &mut Task, what: What, flags: u64) -> i64 {
    let Some(fd) = p.free_fd(0) else { return -EMFILE };
    let open = Open::new(what);
    open.nonblocking.set(flags & O_NONBLOCK != 0);
    p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
    fd as i64
}

/// eventfd2(initval, flags) and eventfd(initval).
pub fn eventfd(p: &mut Task, initial: u64, flags: u64) -> i64 {
    if flags & !(EFD_SEMAPHORE | O_NONBLOCK | O_CLOEXEC) != 0 {
        return -EINVAL;
    }
    let counter = Counter { value: initial as u32 as u64, semaphore: flags & EFD_SEMAPHORE != 0, waiting: Vec::new() };
    install(p, What::Counter(Rc::new(RefCell::new(counter))), flags)
}

/// A read of an eventfd: its count, as 8 bytes; or EAGAIN, or the thread waits, while it is 0.
pub fn read_counter(counter: &RefCell<Counter>, id: u64, nonblocking: bool, at: u64, len: u64) -> Step {
    if len < 8 {
        return Step::Done(-EINVAL);
    }
    let mut c = counter.borrow_mut();
    if c.value == 0 {
        if nonblocking {
            return Step::Done(-EAGAIN);
        }
        c.wait(id);
        return Step::Block;
    }
    let taken = if c.semaphore { 1 } else { c.value };
    if !copy_to_user(at, &taken.to_le_bytes()) {
        return Step::Done(-EFAULT);
    }
    c.value -= taken;
    wake(&mut c.waiting);
    Step::Done(8)
}

/// A write to an eventfd: 8 bytes added to its count; or EAGAIN, or the thread waits, while
/// they do not fit.
pub fn write_counter(counter: &RefCell<Counter>, id: u64, nonblocking: bool, at: u64, len: u64) -> Step {
    let mut v = [0u8; 8];
    if len < 8 {
        return Step::Done(-EINVAL);
    }
    if !copy_from_user(at, &mut v) {
        return Step::Done(-EFAULT);
    }
    let v = u64::from_le_bytes(v);
    if v == u64::MAX {
        return Step::Done(-EINVAL);
    }
    let mut c = counter.borrow_mut();
    if c.value > u64::MAX - 1 - v {
        if nonblocking {
            return Step::Done(-EAGAIN);
        }
        c.wait(id);
        return Step::Block;
    }
    c.value += v;
    wake(&mut c.waiting);
    Step::Done(8)
}

/// timerfd_create(clockid, flags).
pub fn timerfd_create(p: &mut Task, clock: u64, flags: u64) -> i64 {
    if flags & !(O_NONBLOCK | O_CLOEXEC) != 0 {
        return -EINVAL;
    }
    let realtime = match clock {
        CLOCK_REALTIME | CLOCK_REALTIME_ALARM => true,
        CLOCK_MONOTONIC | CLOCK_BOOTTIME | CLOCK_BOOTTIME_ALARM => false,
        _ => return -EINVAL,
    };
    let timer = Timer { realtime, next: None, every: 0, expired: 0, waiting: Vec::new() };
    install(p, What::Timer(Rc::new(RefCell::new(timer))), flags)
}

fn timer_of(p: &Task, fd: u64) -> Result<Rc<RefCell<Timer>>, i64> {
    match p.file(fd).as_deref().map(|o| &o.what) {
        Some(What::Timer(t)) => Ok(t.clone()),
        Some(_) => Err(-EINVAL),
        None => Err(-EBADF),
    }
}

/// The nanoseconds of the timespec at `at`, or EINVAL.
fn timespec_at(at: u64) -> Result<u64, i64> {
    let mut ts = [0u8; 16];
    if !copy_from_user(at, &mut ts) {
        return Err(-EFAULT);
    }
    let s = i64::from_le_bytes(ts[..8].try_into().unwrap());
    let n = i64::from_le_bytes(ts[8..].try_into().unwrap());
    if s < 0 || !(0..1_000_000_000).contains(&n) {
        return Err(-EINVAL);
    }
    Ok((s as u64).saturating_mul(1_000_000_000).saturating_add(n as u64))
}

fn put_itimerspec(at: u64, every: u64, left: u64) -> bool {
    let mut t = [0u8; 32];
    let (e, l) = (every * NS_PER_TICK, left * NS_PER_TICK);
    t[..8].copy_from_slice(&(e / 1_000_000_000).to_le_bytes());
    t[8..16].copy_from_slice(&(e % 1_000_000_000).to_le_bytes());
    t[16..24].copy_from_slice(&(l / 1_000_000_000).to_le_bytes());
    t[24..].copy_from_slice(&(l % 1_000_000_000).to_le_bytes());
    copy_to_user(at, &t)
}

/// What is left of a timer: every how many ticks, and how many until the next (0: disarmed).
fn left(t: &mut Timer) -> (u64, u64) {
    t.settle();
    (t.every, t.next.map_or(0, |n| n.saturating_sub(now()).max(1)))
}

/// timerfd_settime(fd, flags, new, old).
pub fn timerfd_settime(p: &mut Task, fd: u64, flags: u64, new: u64, old: u64) -> i64 {
    if flags & !(TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET) != 0 {
        return -EINVAL;
    }
    let timer = match timer_of(p, fd) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let (every, value) = match (timespec_at(new), timespec_at(new + 16)) {
        (Ok(e), Ok(v)) => (e, v),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    let mut t = timer.borrow_mut();
    if old != 0 {
        let (e, l) = left(&mut t);
        if !put_itimerspec(old, e, l) {
            return -EFAULT;
        }
    }
    t.expired = 0;
    if value == 0 {
        t.next = None;
        t.every = 0;
    } else {
        let at = if flags & TFD_TIMER_ABSTIME != 0 {
            let since_boot = if t.realtime { value.saturating_sub(linux::realtime_base_ns()) } else { value };
            since_boot.div_ceil(NS_PER_TICK)
        } else {
            now() + value.div_ceil(NS_PER_TICK)
        };
        t.next = Some(at);
        t.every = every.div_ceil(NS_PER_TICK);
    }
    wake(&mut t.waiting);
    0
}

/// timerfd_gettime(fd, cur).
pub fn timerfd_gettime(p: &mut Task, fd: u64, at: u64) -> i64 {
    let timer = match timer_of(p, fd) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let (e, l) = left(&mut timer.borrow_mut());
    if put_itimerspec(at, e, l) { 0 } else { -EFAULT }
}

/// A read of a timerfd: how many times it went off since the last read, as 8 bytes; or EAGAIN,
/// or the thread waits for the next (forever, if it is disarmed).
pub fn read_timer(timer: &RefCell<Timer>, id: u64, nonblocking: bool, at: u64, len: u64) -> Step {
    if len < 8 {
        return Step::Done(-EINVAL);
    }
    let mut t = timer.borrow_mut();
    t.settle();
    if t.expired == 0 {
        if nonblocking {
            return Step::Done(-EAGAIN);
        }
        t.wait(id);
        return match t.next {
            Some(next) => Step::BlockUntil(next),
            None => Step::Block,
        };
    }
    if !copy_to_user(at, &t.expired.to_le_bytes()) {
        return Step::Done(-EFAULT);
    }
    t.expired = 0;
    Step::Done(8)
}
