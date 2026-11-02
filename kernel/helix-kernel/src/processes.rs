//! Processes of the Linux personality (hito N7): fork (and clone and vfork as fork), execve
//! and wait4; what a process leaves when it ends; and the personality's keeper, a kernel
//! thread that loads the programs execve asks for from the disk, and frees the processes
//! nobody is left to wait for.
//!
//! - fork copies the process: its memory (memory::fork_space), its descriptors (the files
//!   are shared, with their positions), its signals' actions and mask.
//! - execve keeps the process (its number, its parent, its descriptors but those with
//!   O_CLOEXEC) and changes its program, read from the disk as hito N6 starts one, by the
//!   keeper: the process waits meanwhile, and the old program stays until the new one is
//!   loaded, so an error comes back to it.
//! - When a process ends, everything it had open closes at once (the other end of a pipe
//!   sees it), its parent gets SIGCHLD and is woken, and its children are the keeper's.
//!   wait4 gives the parent its child's end and frees it.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::linux::{self, Process};
use crate::memory;
use crate::sched::{self, Ending, Personality};
use crate::signals::{self, CLD_EXITED, CLD_KILLED, Info, SIGCHLD, SIGKILL, SIGSEGV};
use crate::syscall::{copy_from_user, copy_to_user, copy_user};
use crate::task::{self, Program};
use crate::trap::TrapFrame;
use crate::{immune, storage};

/// The parent of a process whose parent ended: the keeper frees it when it ends.
pub const ORPHAN: u64 = u64::MAX;

const CLONE_VM: u64 = 0x100;
const CLONE_VFORK: u64 = 0x4000;
const CLONE_PARENT_SETTID: u64 = 0x10_0000;
const CLONE_CHILD_CLEARTID: u64 = 0x20_0000;
const CLONE_CHILD_SETTID: u64 = 0x100_0000;

const WNOHANG: u64 = 1;
/// The options of wait4 taken: WNOHANG, and those that change nothing without stopped
/// processes or threads (WUNTRACED, WCONTINUED, __WNOTHREAD, __WALL, __WCLONE).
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

/// fork, vfork, and clone without CLONE_VM (threads are hito N8): the child's number, to the
/// parent; the child starts as the parent goes on, with 0.
pub fn fork(p: &mut Process, frame: &TrapFrame, clone: bool) -> i64 {
    let (flags, stack, parent_tid, child_tid) =
        if clone { (frame.rdi, frame.rsi, frame.rdx, frame.r10) } else { (SIGCHLD as u64, 0, 0, 0) };
    let known = 0xff | CLONE_VFORK | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID | CLONE_CHILD_SETTID;
    if flags & CLONE_VM != 0 || flags & !known != 0 {
        return -ENOSYS;
    }
    let (me, name) = sched::current_task();
    if !keeper_started() {
        return -EAGAIN;
    }
    let Some(root) = memory::fork_space(sched::current_root()) else { return -ENOMEM };
    let mut child = Box::new(p.forked(me));
    child.exit_signal = (flags & 0xff) as u8;
    let mut registers = *frame;
    if stack != 0 {
        registers.rsp = stack;
    }
    let Some(id) = sched::fork_current(&registers, root, child) else { return -EAGAIN };
    immune::appears(id, name, Personality::Linux);
    let tid = (id as u32).to_le_bytes();
    if flags & CLONE_CHILD_SETTID != 0 && child_tid != 0 {
        write_in(root, child_tid, &tid);
    }
    if flags & CLONE_PARENT_SETTID != 0 && parent_tid != 0 {
        copy_to_user(parent_tid, &tid);
    }
    id as i64
}

/// Writes `bytes` at `at` in the address space `root`, where it is the task's to write.
fn write_in(root: u64, at: u64, bytes: &[u8]) {
    for (i, &byte) in bytes.iter().enumerate() {
        let a = at + i as u64;
        if let Some(phys) = memory::user_page(root, a & !(memory::PAGE - 1), true) {
            unsafe { *memory::virt(phys + (a & (memory::PAGE - 1))) = byte };
        }
    }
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
/// An orphan ended: the keeper has someone to free.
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
/// process waits; when it is loaded (or could not be), the same call again takes it.
pub fn execve(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (id, name) = sched::current_task();
    let Some(p) = sched::linux_process() else { return frame };
    if !p.execing {
        let asked = linux::path(f.rdi).and_then(|path| {
            let (full, _) = linux::absolute(p, linux::AT_FDCWD as u64, &path)?;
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
        if !ask_keeper(Exec { id, path, argv, envp }) {
            return signals::done(frame, -EAGAIN);
        }
        p.execing = true;
        return signals::wait(frame, false);
    }
    let Some(loaded) = without_interrupts(|| unsafe { (*LOADED.get()).remove(&id) }) else {
        return signals::wait(frame, false);
    };
    p.execing = false;
    let image = match loaded {
        Ok(image) => image,
        Err(errno) => return signals::done(frame, -errno),
    };
    // From here on there is no going back: the old program goes.
    sched::replace_image(image.root, image.name);
    p.start_image(image.end, image.stack_low);
    p.close_on_exec();
    p.signals.exec();
    immune::ended(id, Personality::Linux);
    immune::appears(id, image.name, Personality::Linux);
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

/// The keeper: frees the processes that ended with no parent to wait for them, and loads the
/// programs execve asks for, one at a time.
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        if TO_FREE.swap(false, Ordering::Relaxed) {
            let mut orphans = Vec::new();
            without_interrupts(|| {
                sched::each_linux(|id, ended, p| {
                    if ended && p.parent == ORPHAN {
                        orphans.push(id);
                    }
                })
            });
            for id in orphans {
                sched::reap(id);
            }
        }
        if let Some(exec) = without_interrupts(|| unsafe { (*EXECS.get()).pop_front() }) {
            if sched::running(exec.id) {
                let argv: Vec<&[u8]> = exec.argv.iter().map(Vec::as_slice).collect();
                let envp: Vec<&[u8]> = exec.envp.iter().map(Vec::as_slice).collect();
                let loaded = task::load_from_disk(&exec.path, &argv, &envp).map_err(|(errno, _)| errno);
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

/// wait4(pid, status, options, rusage): a child that ended (any, for a pid of -1, 0 or a
/// group's: there are no groups), freed, and how it ended; or it waits for one.
pub fn wait4(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let me = sched::current_task().0;
    let (pid, status_at, options, usage_at) = (f.rdi as i64, f.rsi, f.rdx, f.r10);
    if options & !WAIT_OPTIONS != 0 {
        return signals::done(frame, -EINVAL);
    }
    let (mut any, mut first) = (false, None::<u64>);
    without_interrupts(|| {
        sched::each_linux(|id, ended, c| {
            if c.parent == me && (pid <= 0 || id == pid as u64) {
                any = true;
                if ended && first.is_none_or(|oldest| id < oldest) {
                    first = Some(id); // the oldest, as Linux takes them
                }
            }
        })
    });
    if !any {
        return signals::done(frame, -ECHILD);
    }
    let Some(child) = first else {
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
        copy_to_user(usage_at, &[0; 144]);
    }
    signals::done(frame, child as i64)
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

/// Linux task `id` ended (sched.rs, the moment it did): what it had open closes, its children
/// are the keeper's, and its parent gets SIGCHLD and runs (its wait4).
pub fn ended(id: u64, ending: Ending) {
    let Some(p) = sched::linux_of(id) else { return };
    if let Ending::Signaled(sig) = ending {
        SIGNALED[sig as usize % 65].fetch_add(1, Ordering::Relaxed);
    }
    p.close_all();
    let (parent, exit_signal) = (p.parent, p.exit_signal);
    let mut orphans_ended = false;
    sched::each_linux(|_, ended, c| {
        if c.parent == id {
            c.parent = ORPHAN;
            orphans_ended |= ended;
        }
    });
    if orphans_ended {
        wake_keeper_to_free();
    }
    if parent == 0 {
        return;
    }
    let ignored = sched::linux_of(parent).is_none_or(|pp| pp.signals.ignores_children());
    if parent == ORPHAN || ignored {
        if let Some(p) = sched::linux_of(id) {
            p.parent = ORPHAN;
        }
        wake_keeper_to_free();
        return;
    }
    let (code, status) = match ending {
        Ending::Exited(code) => (CLD_EXITED, (code & 0xff) as i32),
        Ending::Signaled(sig) => (CLD_KILLED, sig as i32),
        Ending::Stopped { vector, .. } => (CLD_KILLED, fault_signal(vector) as i32),
        Ending::Ended => (CLD_KILLED, SIGKILL as i32),
    };
    if exit_signal != 0 {
        signals::send(parent, exit_signal, Info { code, pid: id as u32, status });
    }
    sched::wake_task(parent);
}

/// Linux task `id` was freed: what it wrote is gathered, and a program loaded for it that it
/// never took goes.
pub fn reaped(id: u64, p: &mut Process) {
    p.take_output();
    let left = without_interrupts(|| unsafe { (*LOADED.get()).remove(&id) });
    if let Some(Ok(image)) = left {
        memory::destroy_address_space(image.root);
    }
}
