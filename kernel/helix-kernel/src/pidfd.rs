//! P2 (docs/ampliacion.md): pidfds of the Linux personality, as Linux 6.8's. A descriptor that
//! stands for a process (pidfd_open): readable (POLLIN) once it has ended, a signal sent through it
//! (pidfd_send_signal), and waited for by it (waitid's P_PIDFD, processes.rs). GLib 2.80 watches
//! its child processes so, and Python's asyncio; until P2 they got ENOSYS and fell back to SIGCHLD.
//!
//! Processes are numbered by their first thread, and numbers are not given twice: a pidfd never
//! comes to stand for another process.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::arch::Global;
use crate::linux::{Fd, Open, Task, What};
use crate::sched;

const PIDFD_NONBLOCK: u64 = 0o4000;
const EBADF: i64 = 9;
const ESRCH: i64 = 3;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;

/// Who waits, in poll, for each process to end.
static WAITING: Global<BTreeMap<u64, Vec<u64>>> = Global::new(BTreeMap::new());

fn waiting() -> &'static mut BTreeMap<u64, Vec<u64>> {
    unsafe { &mut *WAITING.get() }
}

/// Whether process `pid` has ended (its last thread did; reaped or not).
pub fn gone(pid: u64) -> bool {
    sched::linux_of(pid).is_none_or(|t| t.pid != pid || t.status.is_some())
}

/// pidfd_open(pid, flags): a descriptor for process `pid` (its first thread's number), always
/// closed by execve, as Linux's.
pub fn open(p: &mut Task, pid: u64, flags: u64) -> i64 {
    if flags & !PIDFD_NONBLOCK != 0 || (pid as i32) <= 0 {
        return -EINVAL;
    }
    let pid = pid as u32 as u64;
    match sched::linux_of(pid) {
        None => return -ESRCH,
        Some(t) if t.pid != pid => return -EINVAL, // a thread that is not a process's first
        Some(t) if t.status.is_some() => {}        // ended, not reaped: Linux gives one too
        Some(_) => {}
    }
    let Some(fd) = p.free_fd(0) else { return -EMFILE };
    let open = Open::new(What::Pidfd(pid));
    open.nonblocking.set(flags & PIDFD_NONBLOCK != 0);
    p.put(fd, Fd { open, cloexec: true });
    fd as i64
}

/// The process a pidfd stands for, and whether it was opened with PIDFD_NONBLOCK.
pub fn pid_of(p: &Task, fd: u64) -> Result<(u64, bool), i64> {
    let Some(open) = p.file(fd) else { return Err(-EBADF) };
    match open.what {
        What::Pidfd(pid) => Ok((pid, open.nonblocking.get())),
        _ => Err(-EBADF),
    }
}

/// pidfd_send_signal(pidfd, sig, info, flags): the process to send it to, as kill(2) does
/// (linux.rs sends it). `info` (what rt_sigqueueinfo would carry) is not taken: only none.
pub fn target(p: &Task, fd: u64, info: u64, flags: u64) -> Result<u64, i64> {
    if flags != 0 || info != 0 {
        return Err(-EINVAL);
    }
    let (pid, _) = pid_of(p, fd)?;
    if gone(pid) {
        return Err(-ESRCH);
    }
    Ok(pid)
}

/// POLLIN once the process ended.
pub fn events(pid: u64, events: u16) -> u16 {
    if gone(pid) { events & 1 } else { 0 }
}

/// A poll that waits on it.
pub fn wait(pid: u64, id: u64) {
    let w = waiting().entry(pid).or_default();
    if !w.contains(&id) {
        w.push(id);
    }
}

/// Process `pid` ended (processes.rs): who polls its pidfds runs again.
pub fn ended(pid: u64) {
    if let Some(w) = waiting().remove(&pid) {
        for id in w {
            sched::wake_task(id);
        }
    }
}
