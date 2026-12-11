//! Processes of the Linux personality (hito N7): fork (and clone and vfork as fork), execve
//! and wait4; what a process leaves when it ends; and the personality's keeper, a kernel
//! thread that loads the programs execve asks for from the disk, and frees the processes
//! nobody is left to wait for. Hito N8: the threads of a process.
//!
//! - fork copies the process: its memory (memory::fork_space), its descriptors (the files
//!   are shared, with their positions), its signals' actions, and the mask of the thread that
//!   forks, which is the child's only thread.
//! - clone with CLONE_THREAD makes another thread of the same process: the same memory,
//!   descriptors and signals' actions, a mask of its own.
//! - execve keeps the process (its number, its parent, its descriptors but those with
//!   O_CLOEXEC) and changes its program, read from the disk as hito N6 starts one, by the
//!   keeper: the process waits meanwhile, and the old program stays until the new one is
//!   loaded, so an error comes back to it. Its other threads end then.
//! - exit ends a thread; exit_group, or a signal that ends the process, all of them. A thread
//!   that ends clears its CLONE_CHILD_CLEARTID word and wakes whoever waits on it (pthread_join).
//! - A process ends when its last thread does: everything it had open closes at once (the
//!   other end of a pipe sees it), its parent gets SIGCHLD and is woken, and its children are
//!   the keeper's. wait4 gives the parent its child's end and frees it, all its threads.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::linux::{self, Output, Task};
use crate::memory;
use crate::sched::{self, Ending, Personality};
use crate::signals::{self, CLD_CONTINUED, CLD_EXITED, CLD_KILLED, CLD_STOPPED, Info, SIGCHLD, SIGKILL, SIGSEGV};
use crate::syscall::{copy_from_user, copy_to_user, copy_user};
use crate::task::{self, Program};
use crate::trap::TrapFrame;
use crate::{futex, immune, storage};

/// The parent of a process whose parent ended: the keeper frees it when it ends.
pub const ORPHAN: u64 = u64::MAX;

const CLONE_VM: u64 = 0x100;
const CLONE_FS: u64 = 0x200;
const CLONE_FILES: u64 = 0x400;
const CLONE_SIGHAND: u64 = 0x800;
const CLONE_VFORK: u64 = 0x4000;
/// Linux 5.5: the child starts with every handler back to the default (posix_spawn).
const CLONE_CLEAR_SIGHAND: u64 = 0x1_0000_0000;
const CLONE_THREAD: u64 = 0x1_0000;
const CLONE_SYSVSEM: u64 = 0x4_0000;
const CLONE_SETTLS: u64 = 0x8_0000;
const CLONE_PARENT_SETTID: u64 = 0x10_0000;
const CLONE_CHILD_CLEARTID: u64 = 0x20_0000;
const CLONE_DETACHED: u64 = 0x40_0000;
const CLONE_CHILD_SETTID: u64 = 0x100_0000;

const WNOHANG: u64 = 1;
/// G1: a child that stopped, and one that went on, are seen too.
const WUNTRACED: u64 = 2;
const WCONTINUED: u64 = 8;
/// The options of wait4 taken: those, and __WNOTHREAD, __WALL and __WCLONE, which change
/// nothing here.
const WAIT_OPTIONS: u64 = 1 | 2 | 8 | 0x2000_0000 | 0x4000_0000 | 0x8000_0000;

const E2BIG: i64 = 7;
const ENOENT: i64 = 2;
const ECHILD: i64 = 10;
const EAGAIN: i64 = 11;
const ENOMEM: i64 = 12;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const ENOSYS: i64 = 38;
const EPERM: i64 = 1;
const ESRCH: i64 = 3;

/// Threads made by clone with CLONE_THREAD so far (hito N8.1).
pub static THREADS_MADE: AtomicU64 = AtomicU64::new(0);
/// Children of clone with CLONE_VM | CLONE_VFORK so far (hito N9).
pub static VFORKS: AtomicU64 = AtomicU64::new(0);

/// The threads of process `pid` that have not ended.
pub fn threads(pid: u64) -> Vec<u64> {
    let mut v = Vec::new();
    sched::each_linux(|id, ended, t| {
        if t.pid == pid && !ended {
            v.push(id);
        }
    });
    v
}

/// The processes that have not ended, by number (/proc and sysinfo, hito N13).
pub fn pids() -> Vec<u64> {
    let mut v = Vec::new();
    sched::each_linux(|_, ended, t| {
        if !ended && !v.contains(&t.pid) {
            v.push(t.pid);
        }
    });
    v.sort_unstable();
    v
}

pub fn count() -> usize {
    pids().len()
}

/// The program process `pid` runs (/proc/<pid>/exe, hito N9), while it has not ended.
pub fn exe_of(pid: u64) -> Option<alloc::vec::Vec<u8>> {
    let mut exe = None;
    sched::each_linux(|_, ended, t| {
        if t.pid == pid && !ended && exe.is_none() {
            exe = Some(t.exe.clone());
        }
    });
    exe
}

/// fork, vfork, and clone: a child process (without CLONE_VM), or a thread of this process
/// (CLONE_THREAD). The child's number, to the parent; the child starts as the parent goes
/// on, with 0.
pub fn fork(p: &mut Task, frame: &TrapFrame, clone: bool) -> i64 {
    let (flags, stack, parent_tid, child_tid, tls) =
        if clone { (frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r8) } else { (SIGCHLD as u64, 0, 0, 0, 0) };
    if flags & CLONE_THREAD != 0 {
        return clone_thread(p, frame, flags, stack, parent_tid, child_tid, tls);
    }
    let known = 0xff
        | CLONE_VM
        | CLONE_VFORK
        | CLONE_CLEAR_SIGHAND
        | CLONE_PARENT_SETTID
        | CLONE_CHILD_CLEARTID
        | CLONE_CHILD_SETTID;
    if flags & !known != 0 || (flags & CLONE_VM != 0 && flags & CLONE_VFORK == 0) {
        return -ENOSYS; // a process sharing memory with its parent and both running: not yet
    }
    let (me, name) = sched::current_task();
    if !keeper_started() {
        return -EAGAIN;
    }
    // Hito N9: posix_spawn's way (CLONE_VM | CLONE_VFORK). The child runs in this memory, and
    // this thread waits for it to run another program or end: this same call is made again
    // when it does, and gives the child's number then.
    if let Some(child) = p.vfork_child {
        if sched::linux_of(child).is_some_and(|c| c.vfork_parent.is_some()) {
            return VFORK_WAIT;
        }
        p.vfork_child = None;
        return child as i64;
    }
    let shared = flags & CLONE_VM != 0;
    let root = if shared {
        sched::current_root()
    } else {
        let Some(root) = memory::fork_space(sched::current_root()) else { return -ENOMEM };
        root
    };
    let mut child = Box::new(p.forked(p.pid, root));
    if shared {
        child.borrowed_root = true;
        child.vfork_parent = Some(me);
    }
    if flags & CLONE_CLEAR_SIGHAND != 0 {
        child.actions.clear_handlers();
    }
    child.exit_signal = (flags & 0xff) as u8;
    if flags & CLONE_CHILD_CLEARTID != 0 {
        child.clear_tid = child_tid;
    }
    let mut registers = *frame;
    if stack != 0 {
        registers.rsp = stack;
    }
    let _ = me;
    let Some(id) = sched::fork_current(&registers, root, child) else { return -EAGAIN };
    immune::appears(id, name, Personality::Linux);
    crate::shm::forked(p.pid, id); // M2: its System V attachments, the parent's
    let tid = (id as u32).to_le_bytes();
    if flags & CLONE_CHILD_SETTID != 0 && child_tid != 0 {
        write_in(root, child_tid, &tid);
    }
    if flags & CLONE_PARENT_SETTID != 0 && parent_tid != 0 {
        copy_to_user(parent_tid, &tid);
    }
    if shared {
        p.vfork_child = Some(id);
        VFORKS.fetch_add(1, Ordering::Relaxed);
        return VFORK_WAIT;
    }
    id as i64
}

/// What `fork` gives while the parent of a CLONE_VFORK waits for its child (linux.rs makes
/// the thread wait, and the call again when the child lets it go).
pub const VFORK_WAIT: i64 = i64::MIN;

/// A child of CLONE_VFORK lets its parent go: it ran another program, or ended.
fn release_vfork(t: &mut Task) {
    if let Some(parent) = t.vfork_parent.take() {
        sched::wake_task(parent);
    }
}

/// clone with CLONE_THREAD: another thread of the running one's process (hito N8), on `stack`,
/// with `tls` as its thread pointer (CLONE_SETTLS). Its number goes to `parent_tid` and
/// `child_tid` as the flags ask, and `child_tid` is cleared when it ends (CLONE_CHILD_CLEARTID).
#[allow(clippy::too_many_arguments)]
fn clone_thread(
    p: &mut Task,
    frame: &TrapFrame,
    flags: u64,
    stack: u64,
    parent_tid: u64,
    child_tid: u64,
    tls: u64,
) -> i64 {
    // A thread shares the memory and the signals' actions, as Linux asks.
    if flags & (CLONE_VM | CLONE_SIGHAND) != CLONE_VM | CLONE_SIGHAND {
        return -EINVAL;
    }
    let known = CLONE_VM
        | CLONE_FS
        | CLONE_FILES
        | CLONE_SIGHAND
        | CLONE_THREAD
        | CLONE_SYSVSEM
        | CLONE_SETTLS
        | CLONE_PARENT_SETTID
        | CLONE_CHILD_CLEARTID
        | CLONE_DETACHED
        | CLONE_CHILD_SETTID;
    if flags & CLONE_FILES == 0 || flags & !known != 0 {
        return -ENOSYS; // a thread with descriptors of its own: not yet
    }
    if !keeper_started() {
        return -EAGAIN;
    }
    let name = sched::current_name();
    let mut thread = Box::new(p.thread());
    if flags & CLONE_CHILD_CLEARTID != 0 {
        thread.clear_tid = child_tid;
    }
    let mut registers = *frame;
    if stack != 0 {
        registers.rsp = stack;
    }
    let fs = if flags & CLONE_SETTLS != 0 { tls } else { sched::fs_base() };
    let Some(id) = sched::spawn_thread(&registers, fs, thread) else { return -EAGAIN };
    THREADS_MADE.fetch_add(1, Ordering::Relaxed);
    immune::appears(id, name, Personality::Linux);
    let tid = (id as u32).to_le_bytes();
    if flags & CLONE_PARENT_SETTID != 0 && parent_tid != 0 {
        copy_to_user(parent_tid, &tid);
    }
    if flags & CLONE_CHILD_SETTID != 0 && child_tid != 0 {
        copy_to_user(child_tid, &tid);
    }
    id as i64
}

/// Writes `bytes` at `at` in the address space `root`, where it is the task's to write.
fn write_in(root: u64, at: u64, bytes: &[u8]) {
    for (i, &byte) in bytes.iter().enumerate() {
        let a = at + i as u64;
        // K3: a page fork shares gets its own frame first, or the write would reach the other's.
        memory::break_cow(root, a & !(memory::PAGE - 1));
        if let Some(phys) = memory::user_page(root, a & !(memory::PAGE - 1), true) {
            unsafe { *memory::virt(phys + (a & (memory::PAGE - 1))) = byte };
        }
    }
}

/// Every thread of process `pid` but the running one ends with `ending`, which is the
/// process's end from now on (exit_group, or a signal that ends it).
pub fn end_group(pid: u64, ending: Ending) {
    if let Some(t) = sched::linux_of(pid).or_else(|| threads(pid).first().and_then(|&id| sched::linux_of(id))) {
        t.status.get_or_insert(ending);
    }
    let me = sched::current_task().0;
    for id in threads(pid) {
        if id != me {
            sched::end_thread(id, ending);
        }
    }
}

/// exit: the running thread ends (its process too, if it was its last).
pub fn exit_thread(code: u64) -> *mut TrapFrame {
    sched::exit_current(code)
}

/// exit_group: the running thread's process ends with `code`, all its threads.
pub fn exit_group(code: u64) -> *mut TrapFrame {
    if let Some(t) = sched::linux_task() {
        end_group(t.pid, Ending::Exited(code));
    }
    sched::exit_current(code)
}

/// An execve the keeper is to load: whose, the program, and its arguments and environment.
struct Exec {
    id: u64,
    path: Vec<u8>,
    argv: Vec<Vec<u8>>,
    envp: Vec<Vec<u8>>,
}

static EXECS: Global<VecDeque<Exec>> = Global::new(VecDeque::new());
/// What the keeper loaded for each execve, until its process takes it: the new program, or
/// Linux's error number.
static LOADED: Global<BTreeMap<u64, Result<Program, i64>>> = Global::new(BTreeMap::new());
static KEEPER: AtomicU64 = AtomicU64::new(0);
/// A task ended that nobody will wait for (an orphan, a thread): the keeper has someone to
/// free.
static TO_FREE: AtomicBool = AtomicBool::new(false);

/// The strings of a null-ended array of pointers (argv, envp).
fn strings(at: u64) -> Result<Vec<Vec<u8>>, i64> {
    let mut out = Vec::new();
    if at == 0 {
        return Ok(out);
    }
    let mut total = 0;
    for i in 0..4096u64 {
        let mut word = [0u8; 8];
        if !copy_from_user(at + i * 8, &mut word) {
            return Err(-EFAULT);
        }
        let ptr = u64::from_le_bytes(word);
        if ptr == 0 {
            return Ok(out);
        }
        let s = linux::path(ptr).map_err(|e| if e == -36 { -E2BIG } else { e })?;
        total += s.len() + 1;
        if total > 128 << 10 {
            return Err(-E2BIG);
        }
        out.push(s);
    }
    Err(-E2BIG)
}

/// execve(path, argv, envp): the first time, the keeper is asked to load the program and the
/// thread waits; when it is loaded (or could not be), the same call again takes it.
pub fn execve(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (id, name) = sched::current_task();
    let Some(p) = sched::linux_task() else { return frame };
    if !p.execing {
        let asked = linux::path(f.rdi).and_then(|path| {
            let (full, _) = linux::absolute(p, linux::AT_FDCWD as u64, &path)?;
            // /proc/self/exe runs the program it runs again (hito N9: BusyBox's sh runs most of
            // its commands so).
            let full = linux::proc_exe(p, &full).unwrap_or(full);
            Ok((full, strings(f.rsi)?, strings(f.rdx)?))
        });
        let (path, argv, envp) = match asked {
            Ok(asked) => asked,
            Err(e) => return signals::done(frame, e),
        };
        // The law reads running a program as reading it.
        if let Ok(text) = core::str::from_utf8(&path)
            && !immune::law_allows_file(id, name, text, false)
        {
            return signals::done(frame, -EACCES);
        }
        if !storage::started() {
            return signals::done(frame, -ENOENT);
        }
        p.exec_path = path.clone();
        if !ask_keeper(Exec { id, path, argv, envp }) {
            return signals::done(frame, -EAGAIN);
        }
        p.execing = true;
        return signals::wait(frame, false);
    }
    let Some(loaded_well) = without_interrupts(|| unsafe { (*LOADED.get()).get(&id).map(|l| l.is_ok()) }) else {
        return signals::wait(frame, false);
    };
    // From here on there is no going back: the other threads end, and the old program goes.
    // Mejora 13: another CPU may still run one of them, on the old address space, until its next
    // entry to the kernel (the end sent it a WAKE): the call is made again until none does.
    let pid = p.pid;
    if loaded_well {
        for other in threads(pid) {
            if other != id {
                sched::end_thread(other, Ending::Ended);
            }
        }
        // (A child of CLONE_VFORK runs in its parent's memory, which stays: the parent's own
        // threads may run it elsewhere.)
        if !p.borrowed_root && crate::tlb::remote(p.root) {
            return sched::retry_later(frame);
        }
    }
    let Some(loaded) = without_interrupts(|| unsafe { (*LOADED.get()).remove(&id) }) else {
        return signals::wait(frame, false);
    };
    p.execing = false;
    let image = match loaded {
        Ok(image) => image,
        Err(errno) => return signals::done(frame, -errno),
    };
    p.max_kib(); // C2: the old program's memory counts for ru_maxrss, as on Linux
    let old = p.root;
    p.root = image.root;
    let before = sched::current_task().1;
    sched::replace_image(image.root, image.name);
    // A child of CLONE_VFORK ran in its parent's memory: that stays, and the parent goes on.
    if p.borrowed_root {
        p.borrowed_root = false;
    } else {
        memory::destroy_address_space(old);
    }
    release_vfork(p);
    p.start_image(image.end, image.stack_low);
    p.close_on_exec();
    crate::alarms::forget(p.pid); // T2: execve deletes the POSIX timers
    crate::shm::gone(p.pid); // M2: and the System V attachments end, with the old memory
    p.actions.exec();
    p.signals.altstack = None;
    p.exe = image.exe;
    p.cmdline = image.cmdline;
    p.execed = true; // G1: its parent may not change its group any more
    p.creds.exec(); // U1: its saved ids, the effective ones
    p.confinement = image.confinement; // mejora 10: its profiles, and the new program's
    p.exec_path = Vec::new();
    p.clear_tid = 0;
    immune::exec(id, before, image.name, Personality::Linux);
    *f = TrapFrame {
        rip: image.start,
        rsp: image.sp,
        rflags: 0x202,
        cs: f.cs,
        ss: f.ss,
        vector: f.vector,
        ..TrapFrame::default()
    };
    signals::done(frame, 0)
}

/// The keeper, started the first time a process forks or asks for a program: whether it is
/// there.
fn keeper_started() -> bool {
    if KEEPER.load(Ordering::Relaxed) != 0 {
        return true;
    }
    match sched::spawn_kernel("linux keeper", keeper, 0, false) {
        Some(id) => {
            KEEPER.store(id, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

/// Queues `exec` for the keeper, and wakes it.
fn ask_keeper(exec: Exec) -> bool {
    if !keeper_started() {
        return false;
    }
    without_interrupts(|| unsafe { (*EXECS.get()).push_back(exec) });
    sched::wake_thread(KEEPER.load(Ordering::Relaxed));
    true
}

fn wake_keeper_to_free() {
    TO_FREE.store(true, Ordering::Relaxed);
    let keeper = KEEPER.load(Ordering::Relaxed);
    if keeper != 0 {
        sched::wake_thread(keeper);
    }
}

/// The keeper: frees the processes that ended with no parent to wait for them, and the
/// threads that ended (but a process's first one, which is the process until it is freed);
/// and loads the programs execve asks for, one at a time.
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        if TO_FREE.swap(false, Ordering::Relaxed) {
            let (mut threads_ended, mut orphans) = (Vec::new(), Vec::new());
            without_interrupts(|| {
                sched::each_linux(|id, ended, t| {
                    if ended && id != t.pid {
                        threads_ended.push(id);
                    } else if ended && t.parent == ORPHAN {
                        orphans.push(id);
                    }
                })
            });
            for id in threads_ended {
                sched::reap(id);
            }
            for id in orphans {
                if without_interrupts(|| threads(id).is_empty()) {
                    sched::reap(id);
                }
            }
        }
        if let Some(exec) = without_interrupts(|| unsafe { (*EXECS.get()).pop_front() }) {
            if sched::running(exec.id) {
                let argv: Vec<&[u8]> = exec.argv.iter().map(Vec::as_slice).collect();
                let envp: Vec<&[u8]> = exec.envp.iter().map(Vec::as_slice).collect();
                // Mejora 10: under the profiles it has.
                let now = without_interrupts(|| sched::linux_of(exec.id).and_then(|t| t.confinement.clone()));
                // U1: for who runs it.
                let creds = without_interrupts(|| sched::linux_of(exec.id).map(|t| t.creds)).unwrap_or_default();
                let loaded =
                    task::load_from_disk(&exec.path, &argv, &envp, now.as_ref(), &creds).map_err(|(errno, _)| errno);
                without_interrupts(|| {
                    if sched::running(exec.id) {
                        unsafe { (*LOADED.get()).insert(exec.id, loaded) };
                        sched::wake_task(exec.id);
                    } else if let Ok(image) = loaded {
                        memory::destroy_address_space(image.root);
                    }
                });
            }
            continue;
        }
        sched::nap(2000, || TO_FREE.load(Ordering::Relaxed) || unsafe { !(*EXECS.get()).is_empty() });
    }
}

/// wait4(pid, status, options, rusage): a child process that ended (pid, or any for -1, of the
/// waiter's group for 0, of group -pid below that), freed with all its threads, and how it ended;
/// with WUNTRACED, one that stopped, and with WCONTINUED, one that went on (G1), each seen once;
/// or the thread waits for one.
pub fn wait4(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let Some((me, my_group)) = sched::linux_task().map(|t| (t.pid, t.pgid)) else { return frame };
    let (pid, status_at, options, usage_at) = (f.rdi as i64, f.rsi, f.rdx, f.r10);
    if options & !WAIT_OPTIONS != 0 {
        return signals::done(frame, -EINVAL);
    }
    let mut children = Vec::new();
    without_interrupts(|| {
        sched::each_linux(|id, _, c| {
            let wanted = match pid {
                -1 => true,
                0 => c.pgid == my_group,
                p if p < -1 => c.pgid == (-p) as u64,
                p => id == p as u64,
            };
            if id == c.pid && c.parent == me && wanted {
                children.push(id);
            }
        })
    });
    if children.is_empty() {
        return signals::done(frame, -ECHILD);
    }
    children.sort_unstable();
    // The oldest that ended, as Linux takes them; else one that stopped or went on, if asked.
    let ended = children.iter().copied().find(|&c| sched::ended(c) && threads(c).is_empty());
    let changed = || {
        children.iter().copied().find_map(|c| {
            let t = sched::linux_of(c)?;
            if options & WUNTRACED != 0
                && t.stop.unseen_stop
                && let Some(sig) = t.stop.stopped
            {
                return Some((c, (sig as i32) << 8 | 0x7f, true));
            }
            (options & WCONTINUED != 0 && t.stop.unseen_continue).then_some((c, 0xffff, false))
        })
    };
    let Some(child) = ended else {
        if let Some((c, status, stop)) = changed() {
            if (status_at != 0 && !copy_to_user(status_at, &status.to_le_bytes()))
                || (usage_at != 0 && !copy_to_user(usage_at, &usage_of(c)))
            {
                return signals::done(frame, -EFAULT);
            }
            if let Some(t) = sched::linux_of(c) {
                if stop {
                    t.stop.unseen_stop = false;
                } else {
                    t.stop.unseen_continue = false;
                }
            }
            return signals::done(frame, c as i64);
        }
        if options & WNOHANG != 0 {
            return signals::done(frame, 0);
        }
        return signals::block(frame, true);
    };
    if (status_at != 0 && !copy_user(status_at, 4, true, |_, _, _| {}))
        || (usage_at != 0 && !copy_user(usage_at, 144, true, |_, _, _| {}))
    {
        return signals::done(frame, -EFAULT);
    }
    let usage = usage_of(child);
    account(child);
    let status = match sched::reap(child) {
        Some(Ending::Exited(code)) => ((code & 0xff) << 8) as i32,
        Some(Ending::Signaled(sig)) => sig as i32,
        Some(Ending::Stopped { vector, .. }) => fault_signal(vector) as i32,
        _ => SIGKILL as i32,
    };
    if status_at != 0 {
        copy_to_user(status_at, &status.to_le_bytes());
    }
    if usage_at != 0 {
        copy_to_user(usage_at, &usage);
    }
    signals::done(frame, child as i64)
}

/// C2: a child's rusage, as Linux's wait4 gives it: its own and its reaped children's.
fn usage_of(c: u64) -> [u8; 144] {
    sched::linux_of(c).map_or([0; 144], |t| {
        let kib = t.max_kib();
        let cpu = t.cpu;
        crate::linux::rusage(
            cpu.user + cpu.children_user,
            cpu.system + cpu.children_system,
            kib.max(cpu.children_max_kib),
        )
    })
}

/// C2: what a child about to be reaped had goes to its parent's children's time (times,
/// getrusage).
fn account(child: u64) {
    let child_cpu = sched::linux_of(child).map(|t| t.cpu);
    if let (Some(c), Some(me)) = (child_cpu, sched::linux_task()) {
        me.cpu.children_user += c.user + c.children_user;
        me.cpu.children_system += c.system + c.children_system;
        me.cpu.children_max_kib = me.cpu.children_max_kib.max(c.max_kib).max(c.children_max_kib);
    }
}

const P_ALL: u64 = 0;
const P_PID: u64 = 1;
const P_PGID: u64 = 2;
const P_PIDFD: u64 = 3;
const WSTOPPED: u64 = 2;
const WEXITED: u64 = 4;
const WNOWAIT: u64 = 0x0100_0000;
const WAITID_OPTIONS: u64 =
    WNOHANG | WSTOPPED | WEXITED | WCONTINUED | WNOWAIT | 0x2000_0000 | 0x4000_0000 | 0x8000_0000;
const SIGCONT: i32 = 18;

/// P2 (docs/ampliacion.md): waitid(idtype, id, infop, options, rusage), as Linux 6.8's: a child
/// (any, by its pid, by its group, or by a pidfd) that ended (WEXITED), stopped (WSTOPPED) or went
/// on (WCONTINUED), told in a siginfo_t (SIGCHLD, CLD_*, its pid, uid and status), and reaped
/// unless WNOWAIT says to leave it. With WNOHANG and none, 0 and a siginfo with si_pid 0; by a
/// pidfd opened with PIDFD_NONBLOCK, EAGAIN.
pub fn waitid(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let Some((me, my_group)) = sched::linux_task().map(|t| (t.pid, t.pgid)) else { return frame };
    let (idtype, id, info_at, options, usage_at) = (f.rdi, f.rsi, f.rdx, f.r10, f.r8);
    if options & !WAITID_OPTIONS != 0 || options & (WEXITED | WSTOPPED | WCONTINUED) == 0 {
        return signals::done(frame, -EINVAL);
    }
    let mut nonblocking = false;
    let wanted: &dyn Fn(u64, &Task) -> bool = match idtype {
        P_ALL => &|_, _| true,
        P_PID if (id as i32) <= 0 => return signals::done(frame, -EINVAL),
        P_PID => &move |c, _| c == id as u32 as u64,
        P_PGID => {
            let group = if id == 0 { my_group } else { id as u32 as u64 };
            &move |_, t| t.pgid == group
        }
        P_PIDFD => {
            let Some(me_task) = sched::linux_task() else { return frame };
            match crate::pidfd::pid_of(me_task, id) {
                Ok((pid, nb)) => {
                    nonblocking = nb;
                    &move |c, _| c == pid
                }
                Err(e) => return signals::done(frame, e),
            }
        }
        _ => return signals::done(frame, -EINVAL),
    };
    let mut children = Vec::new();
    without_interrupts(|| {
        sched::each_linux(|cid, _, c| {
            if cid == c.pid && c.parent == me && wanted(cid, c) {
                children.push(cid);
            }
        })
    });
    if children.is_empty() {
        return signals::done(frame, -ECHILD);
    }
    children.sort_unstable();
    let ended = (options & WEXITED != 0)
        .then(|| children.iter().copied().find(|&c| sched::ended(c) && threads(c).is_empty()))
        .flatten();
    // (child, si_code, si_status, a stop or a going on to mark seen)
    let found: Option<(u64, i32, i32, Option<bool>)> = match ended {
        Some(c) => {
            let ending = sched::linux_of(c).and_then(|t| t.status);
            let (code, status) = match ending {
                Some(Ending::Exited(code)) => (CLD_EXITED, (code & 0xff) as i32),
                Some(Ending::Signaled(sig)) => (CLD_KILLED, sig as i32),
                Some(Ending::Stopped { vector, .. }) => (CLD_KILLED, fault_signal(vector) as i32),
                _ => (CLD_KILLED, SIGKILL as i32),
            };
            Some((c, code, status, None))
        }
        None => children.iter().copied().find_map(|c| {
            let t = sched::linux_of(c)?;
            if options & WSTOPPED != 0
                && t.stop.unseen_stop
                && let Some(sig) = t.stop.stopped
            {
                return Some((c, CLD_STOPPED, sig as i32, Some(true)));
            }
            (options & WCONTINUED != 0 && t.stop.unseen_continue).then_some((c, CLD_CONTINUED, SIGCONT, Some(false)))
        }),
    };
    let Some((child, code, status, mark)) = found else {
        if options & WNOHANG != 0 {
            if info_at != 0 && !copy_to_user(info_at, &[0u8; 128]) {
                return signals::done(frame, -EFAULT);
            }
            return signals::done(frame, 0);
        }
        if nonblocking {
            return signals::done(frame, -EAGAIN);
        }
        return signals::block(frame, true);
    };
    let mut info = [0u8; 128];
    if let Some(t) = sched::linux_of(child) {
        let hz = |ticks: u64| crate::linux::user_hz(ticks).to_le_bytes();
        info[0..4].copy_from_slice(&(SIGCHLD as i32).to_le_bytes());
        info[8..12].copy_from_slice(&code.to_le_bytes());
        info[16..20].copy_from_slice(&(child as i32).to_le_bytes());
        info[20..24].copy_from_slice(&t.creds.uid.to_le_bytes());
        info[24..28].copy_from_slice(&status.to_le_bytes());
        info[32..40].copy_from_slice(&hz(t.cpu.user + t.cpu.children_user));
        info[40..48].copy_from_slice(&hz(t.cpu.system + t.cpu.children_system));
    }
    if (info_at != 0 && !copy_to_user(info_at, &info)) || (usage_at != 0 && !copy_to_user(usage_at, &usage_of(child))) {
        return signals::done(frame, -EFAULT);
    }
    if options & WNOWAIT == 0 {
        match mark {
            Some(stop) => {
                if let Some(t) = sched::linux_of(child) {
                    if stop {
                        t.stop.unseen_stop = false;
                    } else {
                        t.stop.unseen_continue = false;
                    }
                }
            }
            None => {
                account(child);
                sched::reap(child);
            }
        }
    }
    signals::done(frame, 0)
}

/// G1: setpgid(pid, pgid), as Linux: for the caller (0) or a child of its session that has not
/// run execve; not for a session's leader; and into a group of the same session, or a new one
/// as the process's own number (0).
pub fn setpgid(p: &mut Task, pid: u64, pgid: u64) -> i64 {
    if (pgid as i64) < 0 {
        return -EINVAL;
    }
    let me = p.pid;
    let target = if pid == 0 { me } else { pid };
    let pgid = if pgid == 0 { target } else { pgid };
    let Some(t) = sched::linux_of(target).filter(|t| t.pid == target && !sched::ended(target)) else { return -ESRCH };
    if target != me && t.parent != me {
        return -ESRCH;
    }
    if t.sid != p.sid {
        return -EPERM;
    }
    if target != me && t.execed {
        return -EACCES;
    }
    if t.sid == target {
        return -EPERM;
    }
    let session = t.sid;
    if pgid != target {
        let mut there = false;
        sched::each_linux(|id, ended, o| there |= !ended && id == o.pid && o.pgid == pgid && o.sid == session);
        if !there {
            return -EPERM;
        }
    }
    t.pgid = pgid;
    0
}

/// G1: getpgid(pid) and getsid(pid): the group, or the session, of process `pid` (0: the
/// caller's).
pub fn group_of(p: &Task, pid: u64, session: bool) -> i64 {
    let target = if pid == 0 { p.pid } else { pid };
    match sched::linux_of(target).filter(|t| t.pid == target && !sched::ended(target)) {
        Some(t) => (if session { t.sid } else { t.pgid }) as i64,
        None => -ESRCH,
    }
}

/// G1: setsid(): a new session and group, both the caller's number; EPERM if it leads a group
/// already (some process is in the group of its number).
pub fn setsid(p: &mut Task) -> i64 {
    let me = p.pid;
    let mut leads = false;
    sched::each_linux(|id, ended, o| leads |= !ended && id == o.pid && o.pgid == me);
    if leads {
        return -EPERM;
    }
    (p.pgid, p.sid) = (me, me);
    me as i64
}

/// The signal Linux ends a process with for what the CPU said (a fault the kernel stopped
/// it for: no handler runs for those yet).
fn fault_signal(vector: u64) -> u8 {
    match vector {
        0 | 16 | 19 => 8, // SIGFPE
        6 => 4,           // SIGILL
        3 | 1 => 5,       // SIGTRAP
        _ => SIGSEGV,
    }
}

/// Processes a signal ended, by signal (hito N7.3).
static SIGNALED: [AtomicU64; 65] = [const { AtomicU64::new(0) }; 65];

pub fn ended_by(sig: u8) -> u64 {
    SIGNALED[sig as usize].load(Ordering::Relaxed)
}

/// Linux thread `id` ended (sched.rs, the moment it did): its CLONE_CHILD_CLEARTID word is
/// cleared and whoever waits on it woken. If it was its process's last thread, the process
/// ends: what it had open closes, its children are the keeper's, and its parent gets SIGCHLD
/// and runs (its wait4).
pub fn ended(id: u64, ending: Ending) {
    let Some(t) = sched::linux_of(id) else { return };
    futex::forget(id);
    release_vfork(t);
    if t.clear_tid != 0 {
        let at = t.clear_tid;
        t.clear_tid = 0;
        write_in(t.root, at, &[0; 4]);
        futex::wake(t.root, at, 1, u32::MAX);
    }
    let pid = t.pid;
    if threads(pid).iter().all(|&other| other == id) {
        linux::locks::drop_all(pid); // its last thread: its file locks go (hito N9)
    }
    if id == pid && t.first_ended.is_none() {
        t.first_ended = Some(ending);
    }
    if !threads(pid).is_empty() {
        if id != pid {
            wake_keeper_to_free(); // a thread that is not the first: nobody waits for it
        }
        return;
    }
    // Its last thread: the process ends.
    let status = t.status.or(t.first_ended).unwrap_or(ending);
    t.status = Some(status);
    if let Ending::Signaled(sig) = status {
        SIGNALED[sig as usize % 65].fetch_add(1, Ordering::Relaxed);
    }
    t.close_all();
    // A session's leader that ends leaves its terminal of control free (Y1, K1: a new shell on
    // the same terminal makes it its own).
    if t.sid == pid {
        crate::tty::leader_ended(pid);
    }
    let (parent, exit_signal) = (t.parent, t.exit_signal);
    if id != pid {
        wake_keeper_to_free();
    }
    let mut orphans_ended = false;
    sched::each_linux(|cid, ended, c| {
        if c.parent == pid && cid == c.pid {
            c.parent = ORPHAN;
            orphans_ended |= ended;
        }
    });
    if orphans_ended {
        wake_keeper_to_free();
    }
    sched::wake_waiter(pid);
    crate::pidfd::ended(pid); // P2: its pidfds are readable now
    crate::shm::gone(pid); // M2: its System V attachments end
    if parent == 0 {
        return;
    }
    let ignored = sched::linux_of(parent).is_none_or(|pp| pp.actions.ignores_children());
    if parent == ORPHAN || ignored {
        if let Some(t) = sched::linux_of(id) {
            t.parent = ORPHAN;
        }
        wake_keeper_to_free();
        return;
    }
    let (code, status) = match status {
        Ending::Exited(code) => (CLD_EXITED, (code & 0xff) as i32),
        Ending::Signaled(sig) => (CLD_KILLED, sig as i32),
        Ending::Stopped { vector, .. } => (CLD_KILLED, fault_signal(vector) as i32),
        Ending::Ended => (CLD_KILLED, SIGKILL as i32),
    };
    if exit_signal != 0 {
        signals::send_process(parent, exit_signal, Info { code, pid: pid as u32, status, value: 0 });
    }
    for waiter in threads(parent) {
        sched::wake_task(waiter);
    }
}

/// Whether thread `id` (its Linux part `t`) can be freed: it ended (sched.rs knows), and if
/// it is its process's first thread, every other one has too.
pub fn reapable(id: u64, t: &Task) -> bool {
    id != t.pid || threads(t.pid).is_empty()
}

/// How the process ended, for its first thread's end.
pub fn status(id: u64, t: &Task) -> Option<Ending> {
    if id == t.pid { t.status } else { None }
}

/// Linux thread `id` was freed. If it was its process's first one, the process goes: what it
/// wrote is gathered (for whoever started it), its other threads are freed too, and a program
/// loaded for it that it never took goes.
pub fn reaped(id: u64, t: &mut Task) -> Option<Output> {
    let left = without_interrupts(|| unsafe { (*LOADED.get()).remove(&id) });
    if let Some(Ok(image)) = left {
        memory::destroy_address_space(image.root);
    }
    if id != t.pid {
        return None;
    }
    let mut others = Vec::new();
    without_interrupts(|| {
        sched::each_linux(|other, _, o| {
            if other != id && o.pid == id {
                others.push(other);
            }
        })
    });
    for other in others {
        sched::reap(other);
    }
    t.take_output();
    Some(Output { stdout: core::mem::take(&mut t.stdout), stderr: core::mem::take(&mut t.stderr) })
}
