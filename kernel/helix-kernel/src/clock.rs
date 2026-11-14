//! The clock in time by the network (docs/ampliacion.md, S2): the kernel side.
//!
//! CLOCK_REALTIME is the firmware's time at boot plus the ticks since (hito N13, linux.rs). Putting
//! it in time is the person's to allow: a proposal `clock sync on` (person.rs, kind `clock`),
//! approved at the person's console, and remembered on the data volume in /home/.helix/clock, of
//! user 0 and 0600, as R1 remembers the network. Then, and only then, the kernel takes a new time
//! from `/usr/bin/helix-time` of the sealed disk (clock_settime or settimeofday): from any other
//! program it is EPERM, as Linux says to one without CAP_SYS_TIME. helix-time asks a time server
//! by SNTP; nothing here goes to the network.
//!
//! Moving the clock moves CLOCK_REALTIME's base: CLOCK_MONOTONIC does not change. What already
//! waits for an instant of CLOCK_REALTIME (an absolute timerfd, a futex) is not computed again, as
//! Linux would: said in ampliacion.md.

use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, Ordering};

use crate::linux::{self, Task};
use crate::memory;
use crate::sched;
use crate::syscall::copy_from_user;
use crate::trap::TICKS;

const EPERM: i64 = 1;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
pub const SETTIMEOFDAY: u64 = 164;
pub const CLOCK_SETTIME: u64 = 227;
const CLOCK_REALTIME: u64 = 0;
/// The only program the kernel takes a time from, on the sealed disk.
const PROGRAM: &[u8] = b"/usr/bin/helix-time";
const REMEMBERED: &[u8] = b"/home/.helix/clock";
/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
const NS: i128 = 1_000_000_000;

/// Whether the person allowed it; what was asked last and is not yet remembered (1 on, 2 off);
/// the thread that remembers it.
static ALLOWED: AtomicBool = AtomicBool::new(false);
static WANTED: AtomicU8 = AtomicU8::new(0);
static THREAD: AtomicU64 = AtomicU64::new(0);
/// When the clock was last moved (ms since boot; 0: never), and by how much (ms).
static SET_MS: AtomicU64 = AtomicU64::new(0);
static MOVED_MS: AtomicI64 = AtomicI64::new(0);

pub fn allowed() -> bool {
    ALLOWED.load(Ordering::SeqCst)
}

fn since_boot_ns() -> u64 {
    TICKS.load(Ordering::Relaxed) * linux::NS_PER_TICK
}

/// The person approved `clock sync on` (or off): it holds from now, and a kernel thread keeps it on
/// the data volume. From the person's console (person.rs).
pub fn want(on: bool) {
    ALLOWED.store(on, Ordering::SeqCst);
    WANTED.store(if on { 1 } else { 2 }, Ordering::SeqCst);
    match THREAD.load(Ordering::SeqCst) {
        0 => service(),
        t => sched::wake_thread(t),
    }
}

/// With the system (system.rs): the thread that reads what the data volume remembers, and keeps
/// what the person changes.
pub fn service() {
    if THREAD.load(Ordering::SeqCst) == 0
        && let Some(t) = sched::spawn_kernel("clock", keeper, 0, false)
    {
        THREAD.store(t, Ordering::SeqCst);
    }
}

extern "sysv64" fn keeper(_: u64) -> ! {
    // What the person approved in an earlier boot, unless they said something in this one already.
    if WANTED.load(Ordering::SeqCst) == 0 && remembered() {
        ALLOWED.store(true, Ordering::SeqCst);
        kprintln!("HELIX-CLOCK: the network may put the clock in time, as the person left it");
    }
    loop {
        match WANTED.swap(0, Ordering::SeqCst) {
            1 => remember(true),
            2 => remember(false),
            _ => sched::nap(60 * SECOND, || WANTED.load(Ordering::SeqCst) != 0),
        }
    }
}

/// Whether the data volume remembers `sync on`.
fn remembered() -> bool {
    let Ok((frames, attributes, _)) = crate::storage::read_file(REMEMBERED) else { return false };
    let on = attributes.size >= 7 && unsafe { core::slice::from_raw_parts(memory::virt(frames[0]), 7) } == b"sync on";
    crate::storage::drop_file(frames);
    on
}

/// Keeps `on` on the data volume, of user 0 and 0600, as net.rs keeps the network.
fn remember(on: bool) {
    use crate::storage::protocol::{Request, op};
    let call = |op: u8, handle: u64, position: u64, length: u64, path: Option<&[u8]>, data: &[u8]| {
        let r = Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 };
        match crate::storage::call_with(r, path, data) {
            Ok((n, slot)) => {
                crate::storage::free(slot);
                n
            }
            Err(_) => -5,
        }
    };
    if !crate::storage::data_volume() {
        kprintln!("HELIX-CLOCK: no data volume: kept for this boot only");
        return;
    }
    call(op::MKDIR, 0, 0o700, 0, Some(b"/home/.helix"), &[]);
    call(op::CHOWN, 0, 0, 0, Some(b"/home/.helix"), &[]);
    let text: &[u8] = if on { b"sync on\n" } else { b"sync off\n" };
    let handle = call(op::CREATE, 0, 0o600, 1 | 0o100 | 0o1000, Some(REMEMBERED), &[]);
    if handle >= 0 {
        call(op::WRITE, handle as u64, 0, text.len() as u64, None, text);
        call(op::CLOSE, handle as u64, 0, 0, None, &[]);
        call(op::CHOWN, 0, 0, 0, Some(REMEMBERED), &[]);
        call(op::CHMOD, 0, 0o600, 0, Some(REMEMBERED), &[]);
        call(op::SYNC, 0, 0, 0, None, &[]);
    }
    kprintln!("HELIX-CLOCK: the network {} put the clock in time, remembered", if on { "may" } else { "may not" });
}

/// Whether process `p` may set the clock: the program of the sealed disk, once the person allowed it.
fn may(p: &Task) -> bool {
    allowed() && crate::seal::sealed() && p.exe.as_slice() == PROGRAM
}

/// The clock to `ns` since 1970, for process `p`.
fn set(p: &Task, ns: i128) {
    let since = since_boot_ns() as i128;
    let before = linux::realtime_base_ns() as i128 + since;
    linux::set_realtime_base_ns((ns - since).max(0) as u64);
    let moved = ((ns - before) / 1_000_000) as i64;
    SET_MS.store((since / 1_000_000).max(1) as u64, Ordering::SeqCst);
    MOVED_MS.store(moved, Ordering::SeqCst);
    kprintln!("HELIX-CLOCK: set by helix-time (process {}): moved {moved:+} ms", p.pid);
}

/// clock_settime(clock, timespec): CLOCK_REALTIME only (another clock cannot be set: EINVAL, as
/// Linux), and only from helix-time once allowed (EPERM).
pub fn settime(p: &Task, clock: u64, at: u64) -> i64 {
    if clock != CLOCK_REALTIME {
        return -EINVAL;
    }
    if !may(p) {
        return -EPERM;
    }
    let mut ts = [0u8; 16];
    if !copy_from_user(at, &mut ts) {
        return -EFAULT;
    }
    let s = i64::from_le_bytes(ts[..8].try_into().unwrap());
    let n = i64::from_le_bytes(ts[8..].try_into().unwrap());
    if s < 0 || !(0..1_000_000_000).contains(&n) {
        return -EINVAL;
    }
    set(p, s as i128 * NS + n as i128);
    0
}

/// settimeofday(timeval, timezone): as clock_settime; with no timeval, nothing changes (the
/// timezone is not kept).
pub fn settimeofday(p: &Task, at: u64, _zone: u64) -> i64 {
    if !may(p) {
        return -EPERM;
    }
    if at == 0 {
        return 0;
    }
    let mut tv = [0u8; 16];
    if !copy_from_user(at, &mut tv) {
        return -EFAULT;
    }
    let s = i64::from_le_bytes(tv[..8].try_into().unwrap());
    let us = i64::from_le_bytes(tv[8..].try_into().unwrap());
    if s < 0 || !(0..1_000_000).contains(&us) {
        return -EINVAL;
    }
    set(p, s as i128 * NS + us as i128 * 1000);
    0
}

/// What /proc/helix/system says of it: whether the network may put the clock in time, and when it
/// last did and by how much.
pub fn lines() -> String {
    let mut out = format!("clock_sync {}\n", if allowed() { "on" } else { "off" });
    let at = SET_MS.load(Ordering::SeqCst);
    if at != 0 {
        out += &format!("clock_set {at} {}\n", MOVED_MS.load(Ordering::SeqCst));
    }
    out
}
