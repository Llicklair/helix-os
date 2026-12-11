//! Signals of the Linux personality (hito N7), as Linux's manual pages and its x86_64 ABI
//! describe them: kill, tkill, tgkill, rt_sigaction, rt_sigprocmask, rt_sigpending,
//! rt_sigsuspend and rt_sigreturn, and handlers that really run.
//!
//! - A signal is pending until a thread takes it: when a call of its returns, or when it next
//!   gets the CPU (sched.rs, `on_resume`) if it was running its own code.
//! - Hito N8: a process's threads share its signals' actions, and each has its own mask.
//!   `kill` signals the process: one of its threads that does not block it takes it. `tgkill`,
//!   `tkill` and SIGPIPE signal one thread.
//! - Taking one runs its handler on the thread's stack, in Linux's frame (`rt_sigframe`: the
//!   registers, the floating point registers and the mask, then the signal's information),
//!   and the handler's return (rt_sigreturn, through the restorer the C library gave) puts
//!   it all back as it was, every register included.
//! - Without a handler, what Linux does by default: end the process, all its threads (another
//!   process at once, `send_process` says why), nothing (SIGCHLD, SIGURG, SIGWINCH, SIGCONT),
//!   or stop it (SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU; G1, docs/ampliacion.md): all its threads
//!   lose their turns until SIGCONT, which goes on with it even if ignored or handled. Its
//!   parent hears of both (SIGCHLD, unless SA_NOCLDSTOP, and wait4 with WUNTRACED and
//!   WCONTINUED). A process of an orphaned group is not stopped by SIGTSTP, SIGTTIN or SIGTTOU.
//! - G1: kill to a group (0, its own; -g, group g) and to every process (-1).
//! - Hito N9: a thread's alternate stack (sigaltstack), where a handler with SA_ONSTACK runs
//!   unless the thread is on it already, as Linux does it: `fork` keeps it, a new thread
//!   starts without one, `execve` drops it, and rt_sigreturn puts back the one the frame says.
//! - A call that waits (a pipe, a socket, wait4, a sleep, a futex, poll, rt_sigsuspend) and has
//!   a signal to take is cut short: EINTR, or, with SA_RESTART where Linux restarts, the same
//!   call after the handler.
//! - Only Linux tasks get signals: a Hélix task (the file server, the driver) is not there
//!   for kill (ESRCH).

use alloc::vec::Vec;

use crate::linux::Task;
use crate::memory::{PAGE, USER_END};
use crate::processes;
use crate::sched::{self, Ending};
use crate::syscall::{copy_from_user, copy_to_user};
use crate::trap::TrapFrame;

pub const SIGILL: u8 = 4;
pub const SIGFPE: u8 = 8;
pub const SIGKILL: u8 = 9;
pub const SIGSEGV: u8 = 11;
pub const SIGPIPE: u8 = 13;
pub const SIGCHLD: u8 = 17;
const SIGCONT: u8 = 18;
const SIGSTOP: u8 = 19;
const SIGTSTP: u8 = 20;
const SIGTTOU: u8 = 22;
const SIGURG: u8 = 23;
const SIGWINCH: u8 = 28;

const SIG_DFL: u64 = 0;
const SIG_IGN: u64 = 1;
const SA_NOCLDSTOP: u64 = 1;
const SA_NOCLDWAIT: u64 = 2;
const SA_ONSTACK: u64 = 0x0800_0000;
const SA_RESTORER: u64 = 0x0400_0000;
const SA_RESTART: u64 = 0x1000_0000;
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;

/// What `si_code` says: sent by a process (kill), by a thread (tgkill), or a child that
/// exited or was killed.
pub const SI_USER: i32 = 0;
pub const SI_TKILL: i32 = -6;
pub const SI_KERNEL: i32 = 0x80;
/// T2: sent by a POSIX timer that ran out (timer_create).
pub const SI_TIMER: i32 = -2;
pub const CLD_EXITED: i32 = 1;
pub const CLD_KILLED: i32 = 2;
pub const CLD_STOPPED: i32 = 5;
pub const CLD_CONTINUED: i32 = 6;

const EINTR: i64 = 4;
const ESRCH: i64 = 3;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;

/// The bit of signal `sig` (1 to 64) in a mask.
const fn bit(sig: u8) -> u64 {
    1 << (sig - 1)
}

/// What no mask blocks.
const UNBLOCKABLE: u64 = bit(SIGKILL) | bit(SIGSTOP);
/// The signals that stop a process by default (G1).
const STOPS: u64 = bit(SIGSTOP) | bit(SIGTSTP) | bit(21) | bit(SIGTTOU);

/// A signal's action, as Linux's struct sigaction for x86_64 keeps it.
#[derive(Clone, Copy, Default)]
struct Action {
    handler: u64,
    flags: u64,
    restorer: u64,
    mask: u64,
}

/// What came with a pending signal (its siginfo).
#[derive(Clone, Copy, Default)]
pub struct Info {
    pub code: i32,
    pub pid: u32,
    pub status: i32,
    /// T2: a timer's sigval (sigev_value), with SI_TIMER: then `pid` is the timer and `status`
    /// its overruns.
    pub value: u64,
}

/// A process's signals: their actions, and what is pending for the process (kill).
pub struct Actions {
    actions: [Action; 64],
    pub pending: u64,
    info: [Info; 64],
}

impl Actions {
    pub fn new() -> Self {
        Actions { actions: [Action::default(); 64], pending: 0, info: [Info::default(); 64] }
    }

    /// A child's (fork): the same actions, nothing pending.
    pub fn forked(&self) -> Self {
        Actions { actions: self.actions, ..Actions::new() }
    }

    /// clone with CLONE_CLEAR_SIGHAND (hito N9): every handler back to the default, as execve.
    pub fn clear_handlers(&mut self) {
        self.exec();
    }

    /// execve: every handler goes back to the default (what is ignored stays ignored); what is
    /// pending stays.
    pub fn exec(&mut self) {
        for a in self.actions.iter_mut().filter(|a| a.handler > SIG_IGN) {
            *a = Action::default();
        }
    }

    /// Whether children that end are freed at once, with no one to wait for them (SIGCHLD
    /// ignored on purpose, or SA_NOCLDWAIT).
    pub fn ignores_children(&self) -> bool {
        let a = self.actions[SIGCHLD as usize - 1];
        a.handler == SIG_IGN || a.flags & SA_NOCLDWAIT != 0
    }

    fn effect(&self, sig: u8) -> Effect {
        let a = self.actions[sig as usize - 1];
        match a.handler {
            SIG_IGN => Effect::Ignore,
            SIG_DFL => match sig {
                SIGCHLD | SIGCONT | SIGURG | SIGWINCH => Effect::Ignore,
                SIGSTOP..=SIGTTOU => Effect::Stop,
                _ => Effect::End,
            },
            _ => Effect::Handle(a),
        }
    }
}

/// A thread's signals: its mask, what is pending for it alone, and the mask rt_sigsuspend
/// (or ppoll) put aside, which the handler's frame keeps to put it back.
pub struct Mask {
    pub blocked: u64,
    pub pending: u64,
    info: [Info; 64],
    pub suspended: Option<u64>,
    /// Its alternate stack (hito N9), if it has one.
    pub altstack: Option<AltStack>,
}

/// An alternate signal stack: `size` bytes from `sp` up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AltStack {
    pub sp: u64,
    pub size: u64,
}

impl AltStack {
    fn holds(&self, at: u64) -> bool {
        at.wrapping_sub(self.sp) < self.size
    }
}

const SS_ONSTACK: u32 = 1;
const SS_DISABLE: u32 = 2;
/// Linux 4.7 and later: the stack is given up while a handler runs on it, and back after.
const SS_AUTODISARM: u32 = 1 << 31;
const MINSIGSTKSZ: u64 = 2048;
const EPERM: i64 = 1;
const ENOMEM: i64 = 12;

impl Mask {
    pub fn new() -> Self {
        Mask { blocked: 0, pending: 0, info: [Info::default(); 64], suspended: None, altstack: None }
    }

    /// A child's (fork): the same mask and alternate stack, nothing pending.
    pub fn forked(&self) -> Self {
        Mask { blocked: self.blocked, altstack: self.altstack, ..Mask::new() }
    }

    /// A new thread's: the same mask, no alternate stack, nothing pending.
    pub fn for_thread(&self) -> Self {
        Mask { blocked: self.blocked, ..Mask::new() }
    }
}

/// What `stack_t` says of thread `t`'s alternate stack, seen from `rsp`.
fn stack_t(t: &Task, rsp: u64) -> [u8; 24] {
    let mut b = [0u8; 24];
    let (sp, flags, size) = match t.signals.altstack {
        Some(a) => (a.sp, if a.holds(rsp) { SS_ONSTACK } else { 0 }, a.size),
        None => (0, SS_DISABLE, 0),
    };
    b[0..8].copy_from_slice(&sp.to_le_bytes());
    b[8..12].copy_from_slice(&flags.to_le_bytes());
    b[16..24].copy_from_slice(&size.to_le_bytes());
    b
}

/// Sets thread `t`'s alternate stack from a `stack_t` (sigaltstack, rt_sigreturn).
fn set_altstack(t: &mut Task, b: &[u8; 24], rsp: u64) -> i64 {
    let sp = u64::from_le_bytes(b[0..8].try_into().unwrap());
    let flags = u32::from_le_bytes(b[8..12].try_into().unwrap());
    let size = u64::from_le_bytes(b[16..24].try_into().unwrap());
    if t.signals.altstack.is_some_and(|a| a.holds(rsp)) {
        return -EPERM; // not while running on it
    }
    // SS_ONSTACK counts as 0, as Linux takes it (old programs pass it to mean enable).
    match flags & !SS_AUTODISARM {
        SS_DISABLE => t.signals.altstack = None,
        0 | SS_ONSTACK => {
            if size < MINSIGSTKSZ {
                return -ENOMEM;
            }
            if sp.checked_add(size).is_none_or(|end| end > USER_END) {
                return -EFAULT;
            }
            t.signals.altstack = Some(AltStack { sp, size });
        }
        _ => return -EINVAL,
    }
    0
}

/// sigaltstack(ss, old_ss): the old one first, then the new one, if any.
pub fn sigaltstack(t: &mut Task, rsp: u64, ss: u64, old: u64) -> i64 {
    if old != 0 && !copy_to_user(old, &stack_t(t, rsp)) {
        return -EFAULT;
    }
    if ss == 0 {
        return 0;
    }
    let mut b = [0u8; 24];
    if !copy_from_user(ss, &mut b) {
        return -EFAULT;
    }
    set_altstack(t, &b, rsp)
}

/// The signals thread `t` may take now: its own and its process's, but those it blocks.
#[inline(always)]
fn ready_bits(t: &Task) -> u64 {
    (t.signals.pending | t.actions.pending) & !t.signals.blocked
}

/// Whether thread `t` has a signal to take.
#[inline(always)]
pub fn ready(t: &Task) -> bool {
    ready_bits(t) != 0
}

/// Pending signals thread `t` may take and nothing would come of are dropped.
fn settle(t: &mut Task) {
    let mut ready = ready_bits(t);
    while ready != 0 {
        let sig = ready.trailing_zeros() as u8 + 1;
        if matches!(t.actions.effect(sig), Effect::Ignore) {
            t.signals.pending &= !bit(sig);
            t.actions.pending &= !bit(sig);
        }
        ready &= !bit(sig);
    }
}

/// T2: a timer ran out again (`by` times) while its last signal is still pending (for thread
/// `tid`, or for its process): that signal counts them as overruns (si_overrun), and no other is
/// sent. Whether it was so.
pub fn overran(tid: u64, thread: bool, sig: u8, timer: u32, by: i32) -> bool {
    let Some(t) = sched::linux_of(tid) else { return false };
    let (pending, info) = if thread {
        (t.signals.pending, &mut t.signals.info[sig as usize - 1])
    } else {
        (t.actions.pending, &mut t.actions.info[sig as usize - 1])
    };
    if pending & bit(sig) == 0 || info.code != SI_TIMER || info.pid != timer {
        return false;
    }
    info.status = info.status.saturating_add(by);
    true
}

/// Takes `sig` off what thread `t` has pending (its own first, as Linux): what came with it.
fn dequeue(t: &mut Task, sig: u8) -> Info {
    if t.signals.pending & bit(sig) != 0 {
        t.signals.pending &= !bit(sig);
        t.signals.info[sig as usize - 1]
    } else {
        t.actions.pending &= !bit(sig);
        t.actions.info[sig as usize - 1]
    }
}

/// What a signal does to the process that takes it.
enum Effect {
    Handle(Action),
    Ignore,
    End,
    /// G1: it stops, all its threads, until SIGCONT.
    Stop,
}

/// G1: whether process group `pgid` is orphaned: none of its processes has its parent in another
/// group of the same session (a process whose parent ended has none).
pub fn orphaned(pgid: u64) -> bool {
    let mut members = Vec::new();
    sched::each_linux(|id, ended, t| {
        if !ended && id == t.pid && t.pgid == pgid {
            members.push((t.parent, t.sid));
        }
    });
    !members.iter().any(|&(parent, sid)| {
        sched::linux_of(parent).is_some_and(|pp| pp.pgid != pgid && pp.sid == sid && !sched::ended(parent))
    })
}

/// Y1: whether a group `pgid` of session `sid` is there (TIOCSPGRP).
pub fn group_in_session(pgid: u64, sid: u64) -> bool {
    let mut there = false;
    sched::each_linux(|id, ended, t| there |= !ended && id == t.pid && t.pgid == pgid && t.sid == sid);
    there
}

/// Y1: whether thread `t` ignores `sig` or blocks it (the terminal's job control asks).
pub fn ignores_or_blocks(t: &Task, sig: u8) -> bool {
    t.signals.blocked & bit(sig) != 0 || t.actions.actions[sig as usize - 1].handler == SIG_IGN
}

/// Y1: the kernel signals process `pid` (a terminal that hangs up): si_code SI_KERNEL.
pub fn send_kernel(pid: u64, sig: u8) {
    if let Some(t) = sched::linux_of(pid).filter(|t| t.pid == pid) {
        let pid = t.pid;
        if let Some(taker) = send_process(pid, sig, Info { code: SI_KERNEL, pid: 0, status: 0, value: 0 }) {
            sched::interrupt(taker);
        }
    }
}

/// Y1: the kernel signals every process of group `pgid` (a terminal's ^C, ^Z, SIGWINCH).
pub fn send_group(pgid: u64, sig: u8) {
    let mut targets = Vec::new();
    sched::each_linux(|id, ended, t| {
        if !ended && id == t.pid && t.pgid == pgid {
            targets.push(id);
        }
    });
    for pid in targets {
        send_kernel(pid, sig);
    }
}

/// G1: process `pid`'s parent hears that it stopped (`code` CLD_STOPPED) or went on
/// (CLD_CONTINUED): SIGCHLD, unless it asked not to (SA_NOCLDSTOP), and its wait4 wakes.
fn tell_parent(pid: u64, parent: u64, code: i32, sig: u8) {
    let Some(pp) = sched::linux_of(parent).filter(|_| parent != 0 && parent != processes::ORPHAN) else { return };
    if pp.actions.actions[SIGCHLD as usize - 1].flags & SA_NOCLDSTOP == 0 {
        send_process(parent, SIGCHLD, Info { code, pid: pid as u32, status: sig as i32, value: 0 });
    }
    for waiter in processes::threads(parent) {
        sched::wake_task(waiter);
    }
}

/// G1: process `pid` stops, all its threads, by `sig`.
fn stop_group(pid: u64, sig: u8) {
    let threads = processes::threads(pid);
    for &id in &threads {
        sched::set_stopped(id, true);
    }
    let Some(t) = threads.first().and_then(|&id| sched::linux_of(id)) else { return };
    t.stop = crate::linux::StopState { stopped: Some(sig), unseen_stop: true, unseen_continue: false };
    let parent = t.parent;
    tell_parent(pid, parent, CLD_STOPPED, sig);
}

/// G1: SIGCONT for process `pid`: the stop signals pending go, and it goes on if it was stopped.
fn continue_group(pid: u64) {
    let threads = processes::threads(pid);
    for &id in &threads {
        if let Some(t) = sched::linux_of(id) {
            t.signals.pending &= !STOPS;
        }
    }
    let Some(t) = threads.first().and_then(|&id| sched::linux_of(id)) else { return };
    t.actions.pending &= !STOPS;
    if t.stop.stopped.is_none() {
        return;
    }
    t.stop = crate::linux::StopState { stopped: None, unseen_stop: false, unseen_continue: true };
    for &id in &threads {
        sched::set_stopped(id, false);
    }
    let parent = t.parent;
    tell_parent(pid, parent, CLD_CONTINUED, SIGCONT);
}

/// Signal `sig` for the whole process `pid`, with `info` (kill, SIGCHLD). Nothing if it would
/// do nothing and some thread lets it through; the end of the process, all its threads, at
/// once, if it ends it and it is another (not one the immune system froze: it keeps the
/// evidence); otherwise pending for the process, and a thread that does not block it runs to
/// take it. Gives that thread, if it is another task's to run now.
///
/// Why at once: on Linux, with one CPU, the task a signal wakes gets the CPU first, and has
/// ended by the time the sender's `kill` returns (in 13 of 16 boots of Linux 6.8 here).
/// BusyBox's sh tells the two apart: a child that ended before its `kill` returned it frees
/// and says nothing; one that ended later, "Terminated" (hito N7, case 5).
pub fn send_process(pid: u64, sig: u8, info: Info) -> Option<u64> {
    let threads = processes::threads(pid);
    let first = *threads.first()?;
    let t = sched::linux_of(first)?;
    let lets_through: Vec<u64> = threads
        .iter()
        .copied()
        .filter(|&id| sched::linux_of(id).is_some_and(|t| t.signals.blocked & bit(sig) == 0))
        .collect();
    let me = sched::current_task().0;
    let mine = threads.contains(&me);
    // G1: SIGCONT goes on with a stopped process whatever it then does; a stop signal takes a
    // pending SIGCONT away.
    if sig == SIGCONT {
        continue_group(pid);
    } else if STOPS & bit(sig) != 0 {
        t.actions.pending &= !bit(SIGCONT);
    }
    let t = sched::linux_of(first)?;
    match t.actions.effect(sig) {
        Effect::Ignore if !lets_through.is_empty() => return None,
        Effect::End if !lets_through.is_empty() && !mine && !threads.iter().any(|&id| sched::frozen(id)) => {
            processes::end_group(pid, Ending::Signaled(sig));
            return None;
        }
        // G1: a stop is at once too, as an end is; in an orphaned group, only SIGSTOP stops.
        Effect::Stop if !lets_through.is_empty() && sig != SIGSTOP && orphaned(t.pgid) => return None,
        Effect::Stop if !lets_through.is_empty() && !mine => {
            stop_group(pid, sig);
            return None;
        }
        _ => {}
    }
    if t.actions.pending & bit(sig) == 0 {
        t.actions.info[sig as usize - 1] = info;
    }
    t.actions.pending |= bit(sig);
    if mine && lets_through.contains(&me) {
        sched::set_signal_ready(true);
        return None;
    }
    let taker = *lets_through.first()?;
    sched::interrupt(taker);
    Some(taker)
}

/// Signal `sig` for thread `tid` alone (tgkill, tkill, SIGPIPE), with `info`. A signal that
/// ends the process ends all its threads, as `send_process`. Gives `tid`, if it is another
/// task's to run now.
pub fn send_thread(tid: u64, sig: u8, info: Info) -> Option<u64> {
    let t = sched::linux_of(tid)?;
    let blocked = t.signals.blocked & bit(sig) != 0;
    let me = sched::current_task().0;
    let pid = t.pid;
    let mine = processes::threads(pid).contains(&me);
    if sig == SIGCONT {
        continue_group(pid);
    }
    let t = sched::linux_of(tid)?;
    match t.actions.effect(sig) {
        Effect::Ignore if !blocked => return None,
        Effect::End if !blocked && !mine && !sched::frozen(tid) => {
            processes::end_group(pid, Ending::Signaled(sig));
            return None;
        }
        Effect::Stop if !blocked && sig != SIGSTOP && orphaned(t.pgid) => return None,
        Effect::Stop if !blocked && !mine => {
            stop_group(pid, sig);
            return None;
        }
        _ => {}
    }
    if t.signals.pending & bit(sig) == 0 {
        t.signals.info[sig as usize - 1] = info;
    }
    t.signals.pending |= bit(sig);
    if blocked {
        return None;
    }
    if tid == me {
        sched::set_signal_ready(true);
        return None;
    }
    sched::interrupt(tid);
    Some(tid)
}

/// kill (to the process `pid` is a thread of), and tkill and tgkill (to thread `tid`, of
/// process `tgid` for tgkill): only to a Linux task (processes have no groups yet: a pid of 0
/// or below is none). The thread that has a handler to run for it now gets the CPU at once,
/// and the sender goes on after it, as Linux's scheduler does with a task a signal wakes.
pub fn kill(frame: *mut TrapFrame, me: u64, pid: u64, sig: u64) -> *mut TrapFrame {
    signal(frame, me, pid, sig, None)
}

/// tkill(tid, sig), and tgkill(tgid, tid, sig) with `tgid`.
pub fn tgkill(frame: *mut TrapFrame, me: u64, tgid: Option<u64>, tid: u64, sig: u64) -> *mut TrapFrame {
    signal(frame, me, tid, sig, Some(tgid))
}

/// A signal to the process `pid` is a thread of, or (`thread`) to that thread, of process
/// `tgid` if it says one.
fn signal(frame: *mut TrapFrame, me: u64, pid: u64, sig: u64, thread: Option<Option<u64>>) -> *mut TrapFrame {
    if sig > 64 {
        return done(frame, -EINVAL);
    }
    let from = sched::linux_of(me).and_then(|s| s.confinement.clone());
    if thread.is_none() && (pid as i64) <= 0 {
        return kill_many(frame, me, pid as i64, sig as u8, from);
    }
    let Some(t) = (pid as i64 > 0).then(|| sched::linux_of(pid)).flatten() else { return done(frame, -ESRCH) };
    let process = t.pid;
    if let Some(Some(tgid)) = thread
        && tgid != process
    {
        return done(frame, -ESRCH);
    }
    // Mejora 10: a process with profiles signals only those that carry them all.
    if !crate::profiles::may_signal(from.as_ref(), t.confinement.as_ref(), process, sig) {
        return done(frame, -EPERM);
    }
    // U1: and only those of its user (or, SIGCONT, of its session), as Linux's kill_ok_by_cred.
    let sender = sched::linux_of(me).map(|s| (s.creds, s.sid));
    if let Some((creds, sid)) = sender
        && !creds.may_signal(&t.creds)
        && !(sig == SIGCONT as u64 && sid == t.sid)
    {
        return done(frame, -EPERM);
    }
    if sig == 0 {
        return done(frame, 0);
    }
    let woken = match thread {
        Some(_) => send_thread(pid, sig as u8, Info { code: SI_TKILL, pid: me_pid(me), status: 0, value: 0 }),
        None => send_process(process, sig as u8, Info { code: SI_USER, pid: me_pid(me), status: 0, value: 0 }),
    };
    match woken {
        Some(taker) => {
            unsafe { (*frame).rax = 0 };
            sched::yield_to(taker, frame)
        }
        None => done(frame, 0),
    }
}

/// G1: kill(0, sig) to the sender's own group, kill(-g, sig) to group g, kill(-1, sig) to every
/// Linux process but the sender's: ESRCH if there is none, EPERM if it may signal none of them.
fn kill_many(
    frame: *mut TrapFrame,
    me: u64,
    pid: i64,
    sig: u8,
    from: Option<alloc::rc::Rc<crate::profiles::Confinement>>,
) -> *mut TrapFrame {
    let Some(sender) = sched::linux_of(me) else { return done(frame, -ESRCH) };
    let (mine, my_group, my_session, sender_creds) = (sender.pid, sender.pgid, sender.sid, sender.creds);
    let mut targets = Vec::new();
    sched::each_linux(|id, ended, t| {
        let wanted = match pid {
            0 => t.pgid == my_group,
            -1 => t.pid != mine,
            g => t.pgid == (-g) as u64,
        };
        // U1: only those of its user (or, SIGCONT, of its session): the others are skipped, and
        // if none is left, EPERM.
        let may = sender_creds.may_signal(&t.creds) || (sig == SIGCONT && t.sid == my_session);
        if !ended && id == t.pid && wanted {
            targets.push((id, t.confinement.clone(), may));
        }
    });
    if targets.is_empty() {
        return done(frame, -ESRCH);
    }
    let mut sent = false;
    let mut woken = None;
    for (target, confinement, may) in targets {
        if !may || !crate::profiles::may_signal(from.as_ref(), confinement.as_ref(), target, sig as u64) {
            continue;
        }
        sent = true;
        if sig != 0 {
            let taker = send_process(target, sig, Info { code: SI_USER, pid: me_pid(me), status: 0, value: 0 });
            woken = woken.or(taker);
        }
    }
    match (sent, woken) {
        (false, _) => done(frame, -EPERM),
        (true, Some(taker)) => {
            unsafe { (*frame).rax = 0 };
            sched::yield_to(taker, frame)
        }
        (true, None) => done(frame, 0),
    }
}

/// The process number of thread `me`, as a signal's sender says it.
fn me_pid(me: u64) -> u32 {
    sched::linux_of(me).map_or(me, |t| t.pid) as u32
}

/// rt_sigaction(sig, act, oldact, size).
pub fn action(t: &mut Task, sig: u64, act: u64, old: u64, size: u64) -> i64 {
    if size != 8 || sig == 0 || sig > 64 || (act != 0 && (sig == SIGKILL as u64 || sig == SIGSTOP as u64)) {
        return -EINVAL;
    }
    let i = sig as usize - 1;
    let mut new = [0u8; 32];
    if act != 0 && !copy_from_user(act, &mut new) {
        return -EFAULT;
    }
    let a = t.actions.actions[i];
    let mut was = [0u8; 32];
    for (k, v) in [a.handler, a.flags, a.restorer, a.mask].iter().enumerate() {
        was[k * 8..k * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    if old != 0 && !copy_to_user(old, &was) {
        return -EFAULT;
    }
    if act != 0 {
        let word = |k: usize| u64::from_le_bytes(new[k * 8..k * 8 + 8].try_into().unwrap());
        t.actions.actions[i] =
            Action { handler: word(0), flags: word(1), restorer: word(2), mask: word(3) & !UNBLOCKABLE };
        // A pending signal that is to be ignored from now on goes (POSIX), for every thread.
        if matches!(t.actions.effect(sig as u8), Effect::Ignore) {
            t.actions.pending &= !bit(sig as u8);
            for id in processes::threads(t.pid) {
                if let Some(other) = sched::linux_of(id) {
                    other.signals.pending &= !bit(sig as u8);
                }
            }
        }
    }
    0
}

/// rt_sigprocmask(how, set, oldset, size): the running thread's mask.
pub fn mask(t: &mut Task, how: u64, set: u64, old: u64, size: u64) -> i64 {
    if size != 8 {
        return -EINVAL;
    }
    let was = t.signals.blocked;
    if set != 0 {
        let mut m = [0u8; 8];
        if !copy_from_user(set, &mut m) {
            return -EFAULT;
        }
        let m = u64::from_le_bytes(m);
        t.signals.blocked = match how {
            0 => was | m,
            1 => was & !m,
            2 => m,
            _ => return -EINVAL,
        } & !UNBLOCKABLE;
    }
    if old != 0 && !copy_to_user(old, &was.to_le_bytes()) {
        return -EFAULT;
    }
    0
}

/// rt_sigpending(set, size): what is pending for the thread or its process, and blocked.
pub fn pending(t: &Task, set: u64, size: u64) -> i64 {
    if size > 8 {
        return -EINVAL;
    }
    let bytes = ((t.signals.pending | t.actions.pending) & t.signals.blocked).to_le_bytes();
    if copy_to_user(set, &bytes[..size as usize]) { 0 } else { -EFAULT }
}

/// The first ready signal that ends the process, if any.
fn fatal(t: &Task) -> Option<u8> {
    let mut ready = ready_bits(t);
    while ready != 0 {
        let sig = ready.trailing_zeros() as u8 + 1;
        if matches!(t.actions.effect(sig), Effect::End) {
            return Some(sig);
        }
        ready &= !bit(sig);
    }
    None
}

/// The running thread's process ends by signal `sig`, all its threads: the frame to resume
/// (another thread's).
fn die(sig: u8) -> *mut TrapFrame {
    if let Some(t) = sched::linux_task() {
        processes::end_group(t.pid, Ending::Signaled(sig));
    }
    sched::signaled_current(sig)
}

/// The running task's call waits for something it cannot be cut short of (the file server's
/// answer, or the keeper's program for execve), and makes the same call again afterwards
/// (`retry`: soon, without waiting). A signal that ends the process ends it even here, as
/// Linux's fatal signals end a task in a "killable" wait: what it waited for is let go when
/// it comes (storage.rs, processes.rs).
pub fn wait(frame: *mut TrapFrame, retry: bool) -> *mut TrapFrame {
    if let Some(t) = sched::linux_task()
        && let Some(sig) = fatal(t)
    {
        return die(sig);
    }
    if retry { sched::retry_later(frame) } else { sched::wait_for_answer(frame) }
}

/// A call of the running Linux task is done with `result`: it returns, after taking a signal
/// if one is ready.
pub fn done(frame: *mut TrapFrame, result: i64) -> *mut TrapFrame {
    #[cfg(feature = "trace")]
    crate::trace::done(unsafe { (*frame).rax }, unsafe { &*frame }, result);
    unsafe { (*frame).rax = result as u64 };
    match sched::linux_task() {
        Some(t) if ready(t) => deliver(frame),
        _ => frame,
    }
}

/// The running task's call has to wait (for a pipe, a socket, a child or a futex): it does,
/// until tick `until` if there is one, unless a signal is ready, which cuts it short: EINTR,
/// or, if its handler has SA_RESTART and the call is `restartable`, the same call again once
/// the handler returns.
pub fn block(frame: *mut TrapFrame, restartable: bool) -> *mut TrapFrame {
    block_until(frame, restartable, None)
}

pub fn block_until(frame: *mut TrapFrame, restartable: bool, until: Option<u64>) -> *mut TrapFrame {
    let Some(t) = sched::linux_task() else { return frame };
    settle(t);
    if !ready(t) {
        return match until {
            Some(until) => sched::wait_until(until, frame),
            None => sched::wait_for_answer(frame),
        };
    }
    interrupted(frame, restartable)
}

/// The running task's call was waiting and a signal cut it short: EINTR, or the same call
/// again after the handler (SA_RESTART and `restartable`); then the signal.
pub fn interrupted(frame: *mut TrapFrame, restartable: bool) -> *mut TrapFrame {
    let Some(t) = sched::linux_task() else { return frame };
    let sig = ready_bits(t).trailing_zeros() as u8 + 1;
    // A stop makes the call again once the process goes on, as Linux's ERESTARTSYS does when no
    // handler runs (G1: a job of the background that read its terminal, Y1).
    let restart = restartable
        && match t.actions.effect(sig) {
            Effect::Handle(a) => a.flags & SA_RESTART != 0,
            Effect::Stop => true,
            _ => false,
        };
    let f = unsafe { &mut *frame };
    if restart {
        f.rip -= 2; // back to the `syscall` instruction, rax still the call's number
    } else {
        f.rax = (-EINTR) as u64;
    }
    deliver(frame)
}

/// Whether the running thread has a signal to take that would do something (the ignored ones
/// go): for calls that wait and look before they do.
pub fn cut_short() -> bool {
    match sched::linux_task() {
        Some(t) => {
            settle(t);
            ready(t)
        }
        None => false,
    }
}

/// rt_sigsuspend(mask, size): the mask is `mask` until a signal comes, and the call is EINTR
/// once its handler has run (the old mask back then).
pub fn suspend(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let Some(t) = sched::linux_task() else { return frame };
    let mut m = [0u8; 8];
    if f.rsi != 8 {
        return done(frame, -EINVAL);
    }
    if !copy_from_user(f.rdi, &mut m) {
        return done(frame, -EFAULT);
    }
    swap_mask(t, u64::from_le_bytes(m));
    settle(t);
    if ready(t) {
        f.rax = (-EINTR) as u64;
        return deliver(frame);
    }
    sched::wait_for_answer(frame)
}

/// The running thread's mask is `mask` for a while (rt_sigsuspend, ppoll): the one it had is put
/// aside, once, for the handler's frame or for `restore_mask`.
pub fn swap_mask(t: &mut Task, mask: u64) {
    if t.signals.suspended.is_none() {
        t.signals.suspended = Some(t.signals.blocked);
    }
    t.signals.blocked = mask & !UNBLOCKABLE;
}

/// The mask put aside by `swap_mask` comes back (the call ended with no handler to run).
pub fn restore_mask(t: &mut Task) {
    if let Some(mask) = t.signals.suspended.take() {
        t.signals.blocked = mask;
    }
}

/// What taking a signal did.
enum Taken {
    Nothing,
    Handler,
    Ended(u8),
    /// G1: it stopped its process.
    Stopped,
}

/// The running task takes its next ready signal, as `frame` goes back to it.
fn take(frame: *mut TrapFrame) -> Taken {
    let Some(t) = sched::linux_task() else { return Taken::Nothing };
    loop {
        let ready = ready_bits(t);
        if ready == 0 {
            sched::set_signal_ready(false);
            return Taken::Nothing;
        }
        let sig = ready.trailing_zeros() as u8 + 1;
        let info = dequeue(t, sig);
        match t.actions.effect(sig) {
            Effect::Ignore => continue,
            Effect::End => return Taken::Ended(sig),
            Effect::Stop if sig != SIGSTOP && orphaned(t.pgid) => continue,
            Effect::Stop => {
                let pid = t.pid;
                stop_group(pid, sig);
                sched::set_signal_ready(ready_bits(t) != 0);
                return Taken::Stopped;
            }
            Effect::Handle(action) => {
                if !push_frame(t, frame, sig, action, info, None) {
                    return Taken::Ended(SIGSEGV);
                }
                sched::set_signal_ready(self::ready(t));
                return Taken::Handler;
            }
        }
    }
}

/// The running task takes a ready signal on its way back from a call: the frame to resume
/// (another thread's, if the signal ended its process).
pub fn deliver(frame: *mut TrapFrame) -> *mut TrapFrame {
    match take(frame) {
        Taken::Ended(sig) => die(sig),
        // G1: stopped; it goes on from here at SIGCONT.
        Taken::Stopped => sched::yield_now(frame),
        _ => frame,
    }
}

/// A fault of the running Linux task (a page fault, a general protection fault, an invalid
/// instruction, a division by zero) that it has a handler for, and does not block (hito N9):
/// the handler runs, with what Linux gives it (si_addr, and the trap's number, error code and
/// address in the ucontext), and may move the task on, as Wine does with its own faults.
/// Whether it runs; if not, the task stops, as before.
pub fn fault(frame: *mut TrapFrame, vector: u64, error: u64, address: u64) -> bool {
    let Some(t) = sched::linux_task() else { return false };
    let (sig, code) = match vector {
        14 => (SIGSEGV, if error & 1 != 0 { 2 } else { 1 }), // SEGV_ACCERR, SEGV_MAPERR
        13 => (SIGSEGV, 0x80),                               // SI_KERNEL
        6 => (SIGILL, 2),                                    // ILL_ILLOPN
        0 => (SIGFPE, 1),                                    // FPE_INTDIV
        _ => return false,
    };
    if t.signals.blocked & bit(sig) != 0 {
        return false;
    }
    let Effect::Handle(action) = t.actions.effect(sig) else { return false };
    #[cfg(feature = "trace")]
    {
        let f = unsafe { &*frame };
        let (id, name) = sched::current_task();
        if name.starts_with("wine") {
            kprintln!(
                "T {id} {name} SIGNAL {sig} for vector {vector} error {error:#x} address {address:#x} at {:#x} rsp {:#x} rax {:#x} rcx {:#x} rdx {:#x}",
                f.rip,
                f.rsp,
                f.rax,
                f.rcx,
                f.rdx
            );
        }
    }
    let info = Info { code, pid: 0, status: 0, value: 0 };
    let address = if vector == 14 { address } else { 0 };
    push_frame(t, frame, sig, action, info, Some((vector, error, address)))
}

/// The scheduler gives the CPU to a Linux task with a signal ready, its frame not in the
/// middle of a call (sched.rs): it takes it. False if that ended it.
pub fn on_resume(frame: *mut TrapFrame) -> bool {
    match take(frame) {
        Taken::Ended(sig) => {
            if let Some(t) = sched::linux_task() {
                processes::end_group(t.pid, Ending::Signaled(sig));
            }
            sched::signaled_now(sig);
            false
        }
        Taken::Stopped => false,
        _ => true,
    }
}

// Linux's rt_sigframe for x86_64, with the offsets it has: the restorer's address (where the
// handler returns), the ucontext (flags, link, the alternate stack, the registers as a
// sigcontext, the mask), then the siginfo. The floating point registers go apart, above it,
// 64-byte aligned, and the sigcontext points to them.
const UC: usize = 8;
const MCONTEXT: usize = UC + 40;
const SIGMASK: usize = MCONTEXT + 256;
const SIGINFO: usize = SIGMASK + 8;
const FRAME: usize = SIGINFO + 128;
/// The sigcontext's registers, in its order, from r8 to the flags.
const REGISTERS: usize = 18;
const CSGSFS: usize = MCONTEXT + REGISTERS * 8;
const OLDMASK: usize = MCONTEXT + 21 * 8;
const FPSTATE: usize = MCONTEXT + 23 * 8;
/// The flags a task may change: the arithmetic ones, the direction and alignment checking.
const USER_FLAGS: u64 = 0x4_0cd5;

/// Puts signal `sig`'s frame (with `info`) on thread `t`'s stack and makes `frame` start its
/// handler there, with the mask the action says. A fault's (`fault`: its vector, error code and
/// address) says them, as Linux: in the sigcontext (err, trapno, cr2) and in si_addr. False if
/// the stack cannot take it.
fn push_frame(
    t: &mut Task,
    frame: *mut TrapFrame,
    sig: u8,
    action: Action,
    info: Info,
    fault: Option<(u64, u64, u64)>,
) -> bool {
    let f = unsafe { &mut *frame };
    if action.flags & SA_RESTORER == 0 {
        return false; // x86_64 always returns through the C library's restorer
    }
    // Below the red zone of the code it interrupts, or (SA_ONSTACK) at the top of its
    // alternate stack, if it has one and is not on it already: as Linux's get_sigframe.
    let uc_stack = stack_t(t, f.rsp);
    let mut sp = f.rsp.wrapping_sub(128);
    if action.flags & SA_ONSTACK != 0
        && let Some(a) = t.signals.altstack
        && !a.holds(f.rsp)
    {
        sp = a.sp + a.size;
    }
    let Some(fp_at) = sp.checked_sub(512).map(|a| a & !63) else { return false };
    let Some(at) = fp_at.checked_sub(FRAME as u64).map(|a| (a & !15).wrapping_sub(8)) else { return false };
    if at < PAGE || fp_at + 512 > USER_END {
        return false;
    }
    let old_mask = t.signals.suspended.take().unwrap_or(t.signals.blocked);
    let mut b = [0u8; FRAME];
    let mut put = |at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
    put(0, action.restorer);
    put(UC, 2 | 4); // UC_SIGCONTEXT_SS | UC_STRICT_RESTORE_SS
    // uc_stack: the alternate stack as it was (stack_t: sp, flags and padding, size).
    for (i, word) in uc_stack.chunks(8).enumerate() {
        put(UC + 16 + i * 8, u64::from_le_bytes(word.try_into().unwrap()));
    }
    let registers = [
        f.r8, f.r9, f.r10, f.r11, f.r12, f.r13, f.r14, f.r15, f.rdi, f.rsi, f.rbp, f.rbx, f.rdx, f.rax, f.rcx, f.rsp,
        f.rip, f.rflags,
    ];
    for (i, &r) in registers.iter().enumerate() {
        put(MCONTEXT + i * 8, r);
    }
    put(CSGSFS, f.cs & 0xffff | (f.ss & 0xffff) << 48);
    put(OLDMASK, old_mask);
    put(FPSTATE, fp_at);
    put(SIGMASK, old_mask);
    put(SIGINFO, sig as u64); // si_signo, and si_errno 0
    put(SIGINFO + 8, info.code as u32 as u64);
    match fault {
        Some((vector, error, address)) => {
            put(MCONTEXT + 19 * 8, error);
            put(MCONTEXT + 20 * 8, vector);
            put(MCONTEXT + 22 * 8, address);
            put(SIGINFO + 16, address); // si_addr
        }
        // T2: a timer's si_timerid, si_overrun and si_value.
        None if info.code == SI_TIMER => {
            put(SIGINFO + 16, info.pid as u64 | (info.status as u32 as u64) << 32);
            put(SIGINFO + 24, info.value);
        }
        None => {
            put(SIGINFO + 16, info.pid as u64 | (crate::linux::UID << 32));
            put(SIGINFO + 24, info.status as u32 as u64);
        }
    }
    let mut fp = [0u8; 512];
    sched::fpu_state(&mut fp);
    if !copy_to_user(fp_at, &fp) || !copy_to_user(at, &b) {
        return false;
    }
    let s = &mut t.signals;
    s.blocked = (s.blocked | action.mask | if action.flags & SA_NODEFER == 0 { bit(sig) } else { 0 }) & !UNBLOCKABLE;
    if action.flags & SA_RESETHAND != 0 {
        t.actions.actions[sig as usize - 1] = Action::default();
    }
    f.rip = action.handler;
    f.rsp = at;
    f.rdi = sig as u64;
    f.rsi = at + SIGINFO as u64;
    f.rdx = at + UC as u64;
    f.rax = 0;
    f.rflags &= !(0x400 | 0x100 | 0x1_0000); // DF, TF and RF off, as Linux starts a handler
    sched::set_fpu_state(None); // the handler starts with clean registers
    true
}

/// rt_sigreturn: the handler returned (its `ret` took the restorer's address off the frame):
/// everything goes back as the frame keeps it, by iretq, which loses no register.
pub fn sigreturn(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let Some(t) = sched::linux_task() else { return frame };
    let at = f.rsp.wrapping_sub(8);
    let mut b = [0u8; FRAME];
    if !copy_from_user(at, &mut b) {
        return die(SIGSEGV);
    }
    let get = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let r = |i: usize| get(MCONTEXT + i * 8);
    let rip = r(16);
    let fp_at = get(FPSTATE);
    let mut fp = [0u8; 512];
    if rip >= USER_END || (fp_at != 0 && !copy_from_user(fp_at, &mut fp)) {
        return die(SIGSEGV);
    }
    (f.r8, f.r9, f.r10, f.r11, f.r12, f.r13, f.r14, f.r15) = (r(0), r(1), r(2), r(3), r(4), r(5), r(6), r(7));
    (f.rdi, f.rsi, f.rbp, f.rbx, f.rdx, f.rax, f.rcx, f.rsp) = (r(8), r(9), r(10), r(11), r(12), r(13), r(14), r(15));
    f.rip = rip;
    f.rflags = 0x202 | (r(17) & USER_FLAGS);
    f.vector = 0; // not 0x80: back by iretq, which puts rcx and r11 back too
    t.signals.blocked = get(SIGMASK) & !UNBLOCKABLE;
    // The alternate stack the frame says, as Linux's restore_altstack (an error changes nothing).
    let uc_stack: [u8; 24] = b[UC + 16..UC + 40].try_into().unwrap();
    set_altstack(t, &uc_stack, f.rsp);
    sched::set_fpu_state(if fp_at != 0 { Some(&fp) } else { None });
    if ready(t) { deliver(frame) } else { frame }
}
