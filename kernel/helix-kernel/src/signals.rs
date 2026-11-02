//! Signals of the Linux personality (hito N7), as Linux's manual pages and its x86_64 ABI
//! describe them: kill, rt_sigaction, rt_sigprocmask, rt_sigpending, rt_sigsuspend and
//! rt_sigreturn, and handlers that really run.
//!
//! - A signal is pending until the task takes it: when a call of its returns, or when it next
//!   gets the CPU (sched.rs, `on_resume`) if it was running its own code.
//! - Taking one runs its handler on the task's stack, in Linux's frame (`rt_sigframe`: the
//!   registers, the floating point registers and the mask, then the signal's information),
//!   and the handler's return (rt_sigreturn, through the restorer the C library gave) puts
//!   it all back as it was, every register included.
//! - Without a handler, what Linux does by default: end the process (another task's at once,
//!   `send` says why), or nothing (SIGCHLD, SIGURG, SIGWINCH, SIGCONT). Processes are not
//!   stopped (no job control): SIGSTOP and the other stop signals do nothing.
//! - A call that waits (a pipe, wait4, a sleep, rt_sigsuspend) and has a signal to take is cut
//!   short: EINTR, or, with SA_RESTART where Linux restarts, the same call after the handler.
//! - Only Linux tasks get signals: a Hélix task (the file server, the driver) is not there
//!   for kill (ESRCH).

use crate::memory::{PAGE, USER_END};
use crate::sched;
use crate::syscall::{copy_from_user, copy_to_user};
use crate::trap::TrapFrame;

pub const SIGKILL: u8 = 9;
pub const SIGSEGV: u8 = 11;
pub const SIGPIPE: u8 = 13;
pub const SIGCHLD: u8 = 17;
const SIGCONT: u8 = 18;
const SIGSTOP: u8 = 19;
const SIGTTOU: u8 = 22;
const SIGURG: u8 = 23;
const SIGWINCH: u8 = 28;

const SIG_DFL: u64 = 0;
const SIG_IGN: u64 = 1;
const SA_NOCLDWAIT: u64 = 2;
const SA_RESTORER: u64 = 0x0400_0000;
const SA_RESTART: u64 = 0x1000_0000;
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;

/// What `si_code` says: sent by a process, or a child that exited or was killed.
pub const SI_USER: i32 = 0;
pub const CLD_EXITED: i32 = 1;
pub const CLD_KILLED: i32 = 2;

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
}

/// A process's signals: their actions, its mask, what is pending and with what.
pub struct Signals {
    actions: [Action; 64],
    pub blocked: u64,
    pub pending: u64,
    info: [Info; 64],
    /// The mask before rt_sigsuspend: the handler's frame keeps it, to put it back.
    suspended: Option<u64>,
}

impl Signals {
    pub fn new() -> Self {
        Signals {
            actions: [Action::default(); 64],
            blocked: 0,
            pending: 0,
            info: [Info::default(); 64],
            suspended: None,
        }
    }

    /// A child's (fork): the same actions and mask, nothing pending.
    pub fn forked(&self) -> Self {
        Signals { actions: self.actions, blocked: self.blocked, ..Signals::new() }
    }

    /// execve: every handler goes back to the default (what is ignored stays ignored); the
    /// mask and what is pending stay.
    pub fn exec(&mut self) {
        for a in self.actions.iter_mut().filter(|a| a.handler > SIG_IGN) {
            *a = Action::default();
        }
    }

    /// Whether a signal is pending that the mask lets through.
    #[inline(always)]
    pub fn ready(&self) -> bool {
        self.pending & !self.blocked != 0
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
                SIGCHLD | SIGCONT | SIGURG | SIGWINCH | SIGSTOP..=SIGTTOU => Effect::Ignore,
                _ => Effect::End,
            },
            _ => Effect::Handle(a),
        }
    }

    /// Pending signals the mask lets through and nothing would come of are dropped.
    fn settle(&mut self) {
        let mut ready = self.pending & !self.blocked;
        while ready != 0 {
            let sig = ready.trailing_zeros() as u8 + 1;
            if matches!(self.effect(sig), Effect::Ignore) {
                self.pending &= !bit(sig);
            }
            ready &= !bit(sig);
        }
    }
}

/// What a signal does to the process that takes it.
enum Effect {
    Handle(Action),
    Ignore,
    End,
}

/// Signal `sig` for Linux task `target`, with `info`: nothing if it would do nothing and the
/// mask lets it through; the end of the task, at once, if it ends it and the task is another
/// (not one the immune system froze: it keeps the evidence); otherwise pending, and the task
/// runs to take it. True if another task has it to take now.
///
/// Why at once: on Linux, with one CPU, the task a signal wakes gets the CPU first, and has
/// ended by the time the sender's `kill` returns (here, 7 of 10 boots of Linux 6.8). BusyBox's
/// sh tells the two apart: a child that ended before its `kill` returned it frees and says
/// nothing; one that ended later, "Terminated" (hito N7, case 5).
pub fn send(target: u64, sig: u8, info: Info) -> bool {
    let Some(p) = sched::linux_of(target) else { return false };
    let s = &mut p.signals;
    let blocked = s.blocked & bit(sig) != 0;
    let running = sched::current_task().0 == target;
    match s.effect(sig) {
        Effect::Ignore if !blocked => return false,
        Effect::End if !blocked && !running && !sched::frozen(target) => {
            sched::signal_end(target, sig);
            return false;
        }
        _ => {}
    }
    if s.pending & bit(sig) == 0 {
        s.info[sig as usize - 1] = info;
    }
    s.pending |= bit(sig);
    if blocked {
        return false;
    }
    if running {
        sched::set_signal_ready(true);
        return false;
    }
    sched::interrupt(target);
    true
}

/// kill, tkill and tgkill: only to a Linux task (processes have no groups yet: a pid of 0 or
/// below is none). The task it signals, if it has a handler to run now, gets the CPU at once
/// and the sender goes on after it, as Linux's scheduler does with a task a signal wakes.
pub fn kill(frame: *mut TrapFrame, me: u64, pid: u64, sig: u64) -> *mut TrapFrame {
    if sig > 64 {
        return done(frame, -EINVAL);
    }
    if (pid as i64) <= 0 || sched::linux_of(pid).is_none() {
        return done(frame, -ESRCH);
    }
    if sig != 0 && send(pid, sig as u8, Info { code: SI_USER, pid: me as u32, status: 0 }) {
        unsafe { (*frame).rax = 0 };
        return sched::yield_to(pid, frame);
    }
    done(frame, 0)
}

/// rt_sigaction(sig, act, oldact, size).
pub fn action(s: &mut Signals, sig: u64, act: u64, old: u64, size: u64) -> i64 {
    if size != 8 || sig == 0 || sig > 64 || (act != 0 && (sig == SIGKILL as u64 || sig == SIGSTOP as u64)) {
        return -EINVAL;
    }
    let i = sig as usize - 1;
    let mut new = [0u8; 32];
    if act != 0 && !copy_from_user(act, &mut new) {
        return -EFAULT;
    }
    let a = s.actions[i];
    let mut was = [0u8; 32];
    for (k, v) in [a.handler, a.flags, a.restorer, a.mask].iter().enumerate() {
        was[k * 8..k * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    if old != 0 && !copy_to_user(old, &was) {
        return -EFAULT;
    }
    if act != 0 {
        let word = |k: usize| u64::from_le_bytes(new[k * 8..k * 8 + 8].try_into().unwrap());
        s.actions[i] = Action { handler: word(0), flags: word(1), restorer: word(2), mask: word(3) & !UNBLOCKABLE };
        // A pending signal that is to be ignored from now on goes (POSIX).
        if matches!(s.effect(sig as u8), Effect::Ignore) {
            s.pending &= !bit(sig as u8);
        }
    }
    0
}

/// rt_sigprocmask(how, set, oldset, size).
pub fn mask(s: &mut Signals, how: u64, set: u64, old: u64, size: u64) -> i64 {
    if size != 8 {
        return -EINVAL;
    }
    let was = s.blocked;
    if set != 0 {
        let mut m = [0u8; 8];
        if !copy_from_user(set, &mut m) {
            return -EFAULT;
        }
        let m = u64::from_le_bytes(m);
        s.blocked = match how {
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

/// rt_sigpending(set, size): what is pending and blocked.
pub fn pending(s: &Signals, set: u64, size: u64) -> i64 {
    if size > 8 {
        return -EINVAL;
    }
    let bytes = (s.pending & s.blocked).to_le_bytes();
    if copy_to_user(set, &bytes[..size as usize]) { 0 } else { -EFAULT }
}

/// The first ready signal that ends the process, if any.
fn fatal(s: &Signals) -> Option<u8> {
    let mut ready = s.pending & !s.blocked;
    while ready != 0 {
        let sig = ready.trailing_zeros() as u8 + 1;
        if matches!(s.effect(sig), Effect::End) {
            return Some(sig);
        }
        ready &= !bit(sig);
    }
    None
}

/// The running task's call waits for something it cannot be cut short of (the file server's
/// answer, or the keeper's program for execve), and makes the same call again afterwards
/// (`retry`: soon, without waiting). A signal that ends the process ends it even here, as
/// Linux's fatal signals end a task in a "killable" wait: what it waited for is let go when
/// it comes (storage.rs, processes.rs).
pub fn wait(frame: *mut TrapFrame, retry: bool) -> *mut TrapFrame {
    if let Some(p) = sched::linux_process()
        && let Some(sig) = fatal(&p.signals)
    {
        return sched::signaled_current(sig);
    }
    if retry { sched::retry_later(frame) } else { sched::wait_for_answer(frame) }
}

/// A call of the running Linux task is done with `result`: it returns, after taking a signal
/// if one is ready.
pub fn done(frame: *mut TrapFrame, result: i64) -> *mut TrapFrame {
    unsafe { (*frame).rax = result as u64 };
    match sched::linux_process() {
        Some(p) if p.signals.ready() => deliver(frame),
        _ => frame,
    }
}

/// The running task's call has to wait (for a pipe or a child): it does, unless a signal is
/// ready, which cuts it short: EINTR, or, if its handler has SA_RESTART and the call is
/// `restartable`, the same call again once the handler returns.
pub fn block(frame: *mut TrapFrame, restartable: bool) -> *mut TrapFrame {
    let Some(p) = sched::linux_process() else { return frame };
    p.signals.settle();
    if !p.signals.ready() {
        return sched::wait_for_answer(frame);
    }
    let sig = (p.signals.pending & !p.signals.blocked).trailing_zeros() as u8 + 1;
    let restart = restartable && matches!(p.signals.effect(sig), Effect::Handle(a) if a.flags & SA_RESTART != 0);
    let f = unsafe { &mut *frame };
    if restart {
        f.rip -= 2; // back to the `syscall` instruction, rax still the call's number
    } else {
        f.rax = (-EINTR) as u64;
    }
    deliver(frame)
}

/// rt_sigsuspend(mask, size): the mask is `mask` until a signal comes, and the call is EINTR
/// once its handler has run (the old mask back then).
pub fn suspend(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let Some(p) = sched::linux_process() else { return frame };
    let mut m = [0u8; 8];
    if f.rsi != 8 {
        return done(frame, -EINVAL);
    }
    if !copy_from_user(f.rdi, &mut m) {
        return done(frame, -EFAULT);
    }
    let s = &mut p.signals;
    if s.suspended.is_none() {
        s.suspended = Some(s.blocked);
    }
    s.blocked = u64::from_le_bytes(m) & !UNBLOCKABLE;
    s.settle();
    if s.ready() {
        f.rax = (-EINTR) as u64;
        return deliver(frame);
    }
    sched::wait_for_answer(frame)
}

/// What taking a signal did.
enum Taken {
    Nothing,
    Handler,
    Ended(u8),
}

/// The running task takes its next ready signal, as `frame` goes back to it.
fn take(frame: *mut TrapFrame) -> Taken {
    let Some(p) = sched::linux_process() else { return Taken::Nothing };
    loop {
        let ready = p.signals.pending & !p.signals.blocked;
        if ready == 0 {
            sched::set_signal_ready(false);
            return Taken::Nothing;
        }
        let sig = ready.trailing_zeros() as u8 + 1;
        p.signals.pending &= !bit(sig);
        match p.signals.effect(sig) {
            Effect::Ignore => continue,
            Effect::End => return Taken::Ended(sig),
            Effect::Handle(action) => {
                if !push_frame(frame, sig, action) {
                    return Taken::Ended(SIGSEGV);
                }
                sched::set_signal_ready(p.signals.ready());
                return Taken::Handler;
            }
        }
    }
}

/// The running task takes a ready signal on its way back from a call: the frame to resume
/// (another thread's, if the signal ended it).
pub fn deliver(frame: *mut TrapFrame) -> *mut TrapFrame {
    match take(frame) {
        Taken::Ended(sig) => sched::signaled_current(sig),
        _ => frame,
    }
}

/// The scheduler gives the CPU to a Linux task with a signal ready, its frame not in the
/// middle of a call (sched.rs): it takes it. False if that ended it.
pub fn on_resume(frame: *mut TrapFrame) -> bool {
    match take(frame) {
        Taken::Ended(sig) => {
            sched::signaled_now(sig);
            false
        }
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

/// Puts signal `sig`'s frame on the running task's stack and makes `frame` start its
/// handler there, with the mask the action says. False if the task's stack cannot take it.
fn push_frame(frame: *mut TrapFrame, sig: u8, action: Action) -> bool {
    let f = unsafe { &mut *frame };
    let Some(p) = sched::linux_process() else { return false };
    if action.flags & SA_RESTORER == 0 {
        return false; // x86_64 always returns through the C library's restorer
    }
    // Below the red zone of the code it interrupts.
    let Some(fp_at) = f.rsp.checked_sub(128 + 512).map(|a| a & !63) else { return false };
    let Some(at) = fp_at.checked_sub(FRAME as u64).map(|a| (a & !15).wrapping_sub(8)) else { return false };
    if at < PAGE || fp_at + 512 > USER_END {
        return false;
    }
    let s = &mut p.signals;
    let old_mask = s.suspended.take().unwrap_or(s.blocked);
    let mut b = [0u8; FRAME];
    let mut put = |at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
    put(0, action.restorer);
    put(UC, 2 | 4); // UC_SIGCONTEXT_SS | UC_STRICT_RESTORE_SS
    put(UC + 24, 2); // uc_stack.ss_flags: SS_DISABLE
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
    let info = s.info[sig as usize - 1];
    put(SIGINFO, sig as u64); // si_signo, and si_errno 0
    put(SIGINFO + 8, info.code as u32 as u64);
    put(SIGINFO + 16, info.pid as u64 | (crate::linux::UID << 32));
    put(SIGINFO + 24, info.status as u32 as u64);
    let mut fp = [0u8; 512];
    sched::fpu_state(&mut fp);
    if !copy_to_user(fp_at, &fp) || !copy_to_user(at, &b) {
        return false;
    }
    s.blocked = (s.blocked | action.mask | if action.flags & SA_NODEFER == 0 { bit(sig) } else { 0 }) & !UNBLOCKABLE;
    if action.flags & SA_RESETHAND != 0 {
        s.actions[sig as usize - 1] = Action::default();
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
    let Some(p) = sched::linux_process() else { return frame };
    let at = f.rsp.wrapping_sub(8);
    let mut b = [0u8; FRAME];
    if !copy_from_user(at, &mut b) {
        return sched::signaled_current(SIGSEGV);
    }
    let get = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let r = |i: usize| get(MCONTEXT + i * 8);
    let rip = r(16);
    let fp_at = get(FPSTATE);
    let mut fp = [0u8; 512];
    if rip >= USER_END || (fp_at != 0 && !copy_from_user(fp_at, &mut fp)) {
        return sched::signaled_current(SIGSEGV);
    }
    (f.r8, f.r9, f.r10, f.r11, f.r12, f.r13, f.r14, f.r15) = (r(0), r(1), r(2), r(3), r(4), r(5), r(6), r(7));
    (f.rdi, f.rsi, f.rbp, f.rbx, f.rdx, f.rax, f.rcx, f.rsp) = (r(8), r(9), r(10), r(11), r(12), r(13), r(14), r(15));
    f.rip = rip;
    f.rflags = 0x202 | (r(17) & USER_FLAGS);
    f.vector = 0; // not 0x80: back by iretq, which puts rcx and r11 back too
    p.signals.blocked = get(SIGMASK) & !UNBLOCKABLE;
    sched::set_fpu_state(if fp_at != 0 { Some(&fp) } else { None });
    if p.signals.ready() { deliver(frame) } else { frame }
}
