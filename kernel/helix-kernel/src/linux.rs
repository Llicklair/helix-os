//! The Linux personality (docs/nucleo.md, hito N4). A task that runs a program built for
//! Linux makes Linux's system calls: the same `syscall` instruction, Linux's x86_64
//! numbers and its registers, and the kernel answers them with its own means. Written from
//! what is published (the manual pages, the System V ABI for x86_64) and checked against
//! Linux itself, byte for byte (kernel/run.sh).
//!
//! What a static program's C library needs is here: memory (brk, mmap, munmap, mprotect),
//! its thread pointer (arch_prctl), standard input, output and error, the time, exit.
//! Any other call is ENOSYS, told the first time each program asks for it.
//!
//! Files (hito N5): the files are the disk's, and the file server's (storage.rs); since hito
//! N6 the disk is the root, and before it starts nothing is there (ENOENT). openat, read,
//! pread64, lseek, fstat, newfstatat, getdents64 and close go to the server as requests, and
//! the task waits for the answer: it makes the same call again when woken, and finds the
//! answer there. The disk is read-only. Either way, the law is looked at first, here, and
//! what it forbids is EACCES.
//!
//! mmap of a file (hito N6, what the glibc loader needs), from the pages the kernel keeps
//! (storage.rs, mejora 6): the server fills each page once. A read-only mapping maps the
//! kept pages themselves, shared by every task and never written; a writable one is a copy.
//! Past the end of the file, fresh zero pages.
//!
//! Processes (hito N7): fork, execve and wait4 (processes.rs), pipes (pipes.rs), dup, and
//! signals that are delivered (signals.rs). A descriptor is an open file, shared by the
//! descriptors dup makes and by the processes fork makes, with its position, as on Linux;
//! it closes when the last of them closes it. And /dev/null, the personality's own.
//!
//! Coming from Linux gives a program nothing a Hélix task does not have: its memory is
//! never writable and executable at once (W^X), and the law and the immune system see it
//! as any other task.

use alloc::collections::BTreeSet;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell, UnsafeCell};
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU64, Ordering};

use helix_immune::Abi;
use helix_immune::syscalls::name as call_name;

use crate::arch::Global;
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, USER, USER_END, WRITABLE};
use crate::pipes::Pipe;
use crate::sched::{self, Ending, Personality};
use crate::signals::{self, Actions, Info, Mask, SI_USER, SIGPIPE};
use crate::sockets::{self, Extra, Got, Socket};
use crate::storage::protocol::{Attributes, Request, SLOT_DATA, op};
use crate::storage::{self, NotSent, Pages};
use crate::syscall::{copy_from_user, copy_to_user, copy_user};
use crate::task::STACK_TOP;
use crate::trap::{TICKS, TrapFrame};
use crate::{immune, processes};

/// The user and group every Linux program sees itself run as. Hélix has no root.
pub const UID: u64 = 1000;

/// The stack grows on its own (a fault below it maps another page) down to this, 8 MiB as
/// on Linux; the page under it is never mapped.
pub const STACK_LOWEST: u64 = STACK_TOP - (8 << 20);
pub const STACK_GUARD: u64 = STACK_LOWEST - memory::PAGE;
/// mmap gives out addresses downwards from here.
const MMAP_TOP: u64 = 0x7f00_0000_0000;
/// The most the program break can grow.
const BRK_MAX: u64 = 256 << 20;
/// What a program may write to its standard output or error and the kernel keeps.
const OUTPUT_MAX: usize = 1 << 20;
/// Nanoseconds a timer tick lasts (apic.rs: 0x8000 · 16 counts of QEMU's 1 GHz clock).
const NS_PER_TICK: u64 = 524_288;

/// What a Linux program's standard output or error gathers, for whoever started it (at most
/// OUTPUT_MAX bytes): shared by every process that writes there.
pub type Sink = RefCell<Vec<u8>>;

/// An open file, Linux's "open file description" (hito N7): shared by the descriptors dup
/// makes and by the processes fork makes, with where it is. It closes when the last of
/// them lets it go.
pub struct Open {
    pub(crate) what: What,
    /// O_NONBLOCK, as pipe2 or fcntl left it.
    pub(crate) nonblocking: Cell<bool>,
}

pub(crate) enum What {
    /// The standard input the kernel gave the program, and how much has been read.
    Input(RefCell<(Vec<u8>, usize)>),
    /// Its standard output or error.
    Output(Rc<Sink>),
    /// A file or folder of the disk: the file server's handle, its path, and the inode and
    /// size the server gave when it was opened.
    Disk {
        handle: u64,
        path: Vec<u8>,
        directory: bool,
        inode: u64,
        size: u64,
    },
    /// The end of a pipe it reads, or writes (pipes.rs).
    Reads(Rc<RefCell<Pipe>>),
    Writes(Rc<RefCell<Pipe>>),
    /// /dev/null, opened with these access flags (O_RDONLY, O_WRONLY or O_RDWR).
    Null(u64),
    /// An AF_UNIX socket (sockets.rs, hito N8).
    Socket(Rc<RefCell<Socket>>),
}

impl Open {
    pub(crate) fn new(what: What) -> Rc<Open> {
        Rc::new(Open { what, nonblocking: Cell::new(false) })
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        match &self.what {
            What::Disk { handle, .. } => storage::close_handle(*handle),
            What::Reads(pipe) => pipe.borrow_mut().close_reader(),
            What::Writes(pipe) => pipe.borrow_mut().close_writer(),
            _ => {}
        }
    }
}

/// A file descriptor: its open file, and whether execve closes it (O_CLOEXEC).
#[derive(Clone)]
pub(crate) struct Fd {
    pub(crate) open: Rc<Open>,
    pub(crate) cloexec: bool,
}

/// What a Linux process has (hito N8: shared by its threads, each one a task of its own):
/// its memory, its descriptors, its signals' actions, its parent. It owns its address space,
/// which goes when the process does: when its last thread is freed.
pub struct Process {
    /// What it wrote to its standard output and error, once it is freed: what the outputs
    /// it was started with gathered (those of a process fork made are its parent's).
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    sinks: Option<(Rc<Sink>, Rc<Sink>)>,
    /// The program break: where it starts (the page after the program) and where it is.
    brk_start: u64,
    brk: u64,
    /// What mmap gave out and has not been taken back (start, end, protection), and where it
    /// goes next. Anonymous memory gets its pages when they are first touched (hito N8).
    regions: Vec<(u64, u64, u64)>,
    mmap_next: u64,
    /// The lowest page of its first thread's stack mapped so far.
    stack_low: u64,
    /// Its file descriptors, by number; `None` is a closed one.
    fds: Vec<Option<Fd>>,
    /// Hito N7: its parent (0: the kernel started it; processes::ORPHAN: it ended), the
    /// signal it sends its parent when it ends, and its signals' actions.
    pub parent: u64,
    pub exit_signal: u8,
    pub actions: Actions,
    /// Hito N8: its number (getpid), its first thread's; its address space; and how it ended
    /// (exit_group or a signal, for all its threads), or how its first thread did.
    pub pid: u64,
    pub root: u64,
    pub status: Option<Ending>,
    pub first_ended: Option<Ending>,
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.root != 0 {
            memory::destroy_address_space(self.root);
        }
    }
}

/// What a Linux task has besides what every task has: one thread of a process (hito N8).
/// Its process's fields are its own to use (`Deref`): only one thread runs at a time, and
/// none is ever in the middle of a call when another runs.
pub struct Task {
    process: Rc<UnsafeCell<Process>>,
    /// The transfer slot of the file request it waits for (storage.rs).
    waiting: Option<u8>,
    /// The file mapping the server is filling for it (`map_file`).
    filling: Option<Fill>,
    /// How much of the pipe or socket write it waits in went so far.
    written: u64,
    /// The tick its sleep ends at (nanosleep).
    sleep_until: Option<u64>,
    /// The tick the poll it waits in gives up at, if it waits.
    poll_until: Option<Option<u64>>,
    /// It waits for the keeper to load the program of its execve (processes.rs).
    pub execing: bool,
    /// Its signal mask, and what is pending for it alone.
    pub signals: Mask,
    /// Where its thread number is cleared, and whoever waits there woken, when it ends
    /// (CLONE_CHILD_CLEARTID, set_tid_address).
    pub clear_tid: u64,
    /// The futex it waits on (futex.rs).
    pub futex: Option<crate::futex::Waiting>,
}

impl Deref for Task {
    type Target = Process;
    fn deref(&self) -> &Process {
        unsafe { &*self.process.get() }
    }
}

impl DerefMut for Task {
    fn deref_mut(&mut self) -> &mut Process {
        unsafe { &mut *self.process.get() }
    }
}

/// What a process wrote, for whoever started it (sched::wait_full).
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// A file mapping waiting for its pages to be kept (hito N6, mejora 6): where it goes, how
/// big it is, and where it starts in the file.
#[derive(Clone, Copy)]
struct Fill {
    start: u64,
    size: u64,
    offset: u64,
}

/// Pages of files mapped so far: shared (the kept pages themselves) and copied (writable).
pub static FILE_PAGES_SHARED: AtomicU64 = AtomicU64::new(0);
pub static FILE_PAGES_COPIED: AtomicU64 = AtomicU64::new(0);

impl Task {
    /// The first thread of a new process, in the address space `root` (it is the process's
    /// from now on), with `stdin` as all of its standard input.
    pub fn new(stdin: Vec<u8>, program_end: u64, stack_low: u64, root: u64) -> Self {
        let (out, err) = (Rc::new(RefCell::new(Vec::new())), Rc::new(RefCell::new(Vec::new())));
        let fd = |what| Some(Fd { open: Open::new(what), cloexec: false });
        let mut process = Process {
            stdout: Vec::new(),
            stderr: Vec::new(),
            fds: vec![
                fd(What::Input(RefCell::new((stdin, 0)))),
                fd(What::Output(out.clone())),
                fd(What::Output(err.clone())),
            ],
            sinks: Some((out, err)),
            brk_start: 0,
            brk: 0,
            regions: Vec::new(),
            mmap_next: MMAP_TOP,
            stack_low,
            parent: 0,
            exit_signal: 0,
            actions: Actions::new(),
            pid: 0,
            root,
            status: None,
            first_ended: None,
        };
        process.start_image(program_end, stack_low);
        Task::of(Rc::new(UnsafeCell::new(process)), Mask::new())
    }

    fn of(process: Rc<UnsafeCell<Process>>, signals: Mask) -> Self {
        Task {
            process,
            waiting: None,
            filling: None,
            written: 0,
            sleep_until: None,
            poll_until: None,
            execing: false,
            signals,
            clear_tid: 0,
            futex: None,
        }
    }

    /// The first thread of the child fork makes of this one's process: a process of its own,
    /// in `root` (a copy of the memory), with its memory as it is, its open files (shared), its
    /// signals' actions (nothing pending), this thread's mask, and `parent`.
    pub fn forked(&self, parent: u64, root: u64) -> Task {
        let p: &Task = self;
        let process = Process {
            stdout: Vec::new(),
            stderr: Vec::new(),
            sinks: None,
            brk_start: p.brk_start,
            brk: p.brk,
            regions: p.regions.clone(),
            mmap_next: p.mmap_next,
            stack_low: p.stack_low,
            fds: p.fds.clone(),
            parent,
            exit_signal: 0,
            actions: p.actions.forked(),
            pid: 0,
            root,
            status: None,
            first_ended: None,
        };
        Task::of(Rc::new(UnsafeCell::new(process)), self.signals.forked())
    }

    /// Another thread of this one's process (clone with CLONE_THREAD), with its mask.
    pub fn thread(&self) -> Task {
        Task::of(self.process.clone(), self.signals.forked())
    }
}

impl Process {
    /// Its memory as a new program starts with it (a start, or execve).
    pub fn start_image(&mut self, program_end: u64, stack_low: u64) {
        self.brk_start = program_end.div_ceil(PAGE) * PAGE;
        self.brk = self.brk_start;
        self.regions.clear();
        self.mmap_next = MMAP_TOP;
        self.stack_low = stack_low;
    }

    /// execve: the descriptors with O_CLOEXEC close.
    pub fn close_on_exec(&mut self) {
        for fd in self.fds.iter_mut() {
            if fd.as_ref().is_some_and(|f| f.cloexec) {
                *fd = None;
            }
        }
    }

    /// It ended: all it had open closes now.
    pub fn close_all(&mut self) {
        self.fds = Vec::new();
    }

    /// It was freed: what its outputs gathered is taken.
    pub fn take_output(&mut self) {
        if let Some((out, err)) = self.sinks.take() {
            self.stdout = core::mem::take(&mut *out.borrow_mut());
            self.stderr = core::mem::take(&mut *err.borrow_mut());
        }
    }

    /// The open file of descriptor `fd`.
    pub(crate) fn file(&self, fd: u64) -> Option<Rc<Open>> {
        Some(self.fds.get(fd as usize)?.as_ref()?.open.clone())
    }

    fn what(&self, fd: u64) -> Option<&What> {
        Some(&self.fds.get(fd as usize)?.as_ref()?.open.what)
    }

    fn open(&self, fd: u64) -> bool {
        self.fds.get(fd as usize).is_some_and(Option::is_some)
    }

    /// The disk handle of `fd`, if it is a file or folder of the disk.
    fn disk(&self, fd: u64) -> Option<(u64, bool)> {
        match self.what(fd)? {
            What::Disk { handle, directory, .. } => Some((*handle, *directory)),
            _ => None,
        }
    }

    /// The lowest closed descriptor from `from`, below 1024 (RLIMIT_NOFILE).
    pub(crate) fn free_fd(&self, from: u64) -> Option<u64> {
        (from..1024).find(|&n| !self.open(n))
    }

    /// Descriptor `fd` is `entry` from now on (what it was closes).
    pub(crate) fn put(&mut self, fd: u64, entry: Fd) {
        if fd as usize >= self.fds.len() {
            self.fds.resize_with(fd as usize + 1, || None);
        }
        self.fds[fd as usize] = Some(entry);
    }

    /// Descriptor `fd` closes.
    pub(crate) fn close_fd(&mut self, fd: u64) {
        if let Some(slot) = self.fds.get_mut(fd as usize) {
            *slot = None;
        }
    }
}

// Linux's x86_64 system call numbers (arch/x86/entry/syscalls/syscall_64.tbl).
const READ: u64 = 0;
const WRITE: u64 = 1;
const OPEN: u64 = 2;
const CLOSE: u64 = 3;
const STAT: u64 = 4;
const FSTAT: u64 = 5;
const LSTAT: u64 = 6;
const POLL: u64 = 7;
const LSEEK: u64 = 8;
const MMAP: u64 = 9;
const MPROTECT: u64 = 10;
const MUNMAP: u64 = 11;
const BRK: u64 = 12;
const RT_SIGACTION: u64 = 13;
const RT_SIGPROCMASK: u64 = 14;
const RT_SIGRETURN: u64 = 15;
const IOCTL: u64 = 16;
const PREAD64: u64 = 17;
const READV: u64 = 19;
const WRITEV: u64 = 20;
const ACCESS: u64 = 21;
const PIPE: u64 = 22;
const SCHED_YIELD: u64 = 24;
const MADVISE: u64 = 28;
const DUP: u64 = 32;
const DUP2: u64 = 33;
const NANOSLEEP: u64 = 35;
const GETPID: u64 = 39;
const SOCKET: u64 = 41;
const CONNECT: u64 = 42;
const ACCEPT: u64 = 43;
const SENDTO: u64 = 44;
const RECVFROM: u64 = 45;
const SENDMSG: u64 = 46;
const RECVMSG: u64 = 47;
const SHUTDOWN: u64 = 48;
const BIND: u64 = 49;
const LISTEN: u64 = 50;
const GETSOCKNAME: u64 = 51;
const GETPEERNAME: u64 = 52;
const SOCKETPAIR: u64 = 53;
const SETSOCKOPT: u64 = 54;
const GETSOCKOPT: u64 = 55;
const CLONE: u64 = 56;
const FORK: u64 = 57;
const VFORK: u64 = 58;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const UNAME: u64 = 63;
const FCNTL: u64 = 72;
const GETCWD: u64 = 79;
const READLINK: u64 = 89;
const GETTIMEOFDAY: u64 = 96;
const GETRLIMIT: u64 = 97;
const GETUID: u64 = 102;
const GETGID: u64 = 104;
const GETEUID: u64 = 107;
const GETEGID: u64 = 108;
const GETPPID: u64 = 110;
const RT_SIGPENDING: u64 = 127;
const RT_SIGSUSPEND: u64 = 130;
const SIGALTSTACK: u64 = 131;
const ARCH_PRCTL: u64 = 158;
const GETTID: u64 = 186;
const TKILL: u64 = 200;
const TIME: u64 = 201;
const FUTEX: u64 = 202;
const SCHED_SETAFFINITY: u64 = 203;
const SCHED_GETAFFINITY: u64 = 204;
const GETDENTS64: u64 = 217;
const SET_TID_ADDRESS: u64 = 218;
const CLOCK_GETTIME: u64 = 228;
const CLOCK_GETRES: u64 = 229;
const CLOCK_NANOSLEEP: u64 = 230;
const EXIT_GROUP: u64 = 231;
const TGKILL: u64 = 234;
const OPENAT: u64 = 257;
const NEWFSTATAT: u64 = 262;
const READLINKAT: u64 = 267;
const PPOLL: u64 = 271;
const FACCESSAT: u64 = 269;
const SET_ROBUST_LIST: u64 = 273;
const ACCEPT4: u64 = 288;
const DUP3: u64 = 292;
const PIPE2: u64 = 293;
const PRLIMIT64: u64 = 302;
const GETRANDOM: u64 = 318;
const FACCESSAT2: u64 = 439;

/// Every call the personality answers (published with hito N4.3; hito N7's at the end).
pub const IMPLEMENTED: &[u64] = &[
    READ,
    WRITE,
    OPEN,
    CLOSE,
    STAT,
    FSTAT,
    LSTAT,
    POLL,
    LSEEK,
    MMAP,
    MPROTECT,
    MUNMAP,
    BRK,
    RT_SIGACTION,
    RT_SIGPROCMASK,
    IOCTL,
    PREAD64,
    READV,
    WRITEV,
    ACCESS,
    SCHED_YIELD,
    MADVISE,
    NANOSLEEP,
    GETPID,
    EXIT,
    UNAME,
    FCNTL,
    GETCWD,
    READLINK,
    GETTIMEOFDAY,
    GETRLIMIT,
    GETUID,
    GETGID,
    GETEUID,
    GETEGID,
    GETPPID,
    SIGALTSTACK,
    ARCH_PRCTL,
    GETTID,
    TIME,
    GETDENTS64,
    SET_TID_ADDRESS,
    CLOCK_GETTIME,
    CLOCK_GETRES,
    CLOCK_NANOSLEEP,
    EXIT_GROUP,
    OPENAT,
    NEWFSTATAT,
    READLINKAT,
    FACCESSAT,
    SET_ROBUST_LIST,
    PRLIMIT64,
    GETRANDOM,
    FACCESSAT2,
    RT_SIGRETURN,
    PIPE,
    DUP,
    DUP2,
    CLONE,
    FORK,
    VFORK,
    EXECVE,
    WAIT4,
    KILL,
    RT_SIGPENDING,
    RT_SIGSUSPEND,
    TKILL,
    TGKILL,
    DUP3,
    PIPE2,
    FUTEX,
    SCHED_SETAFFINITY,
    SCHED_GETAFFINITY,
    SOCKET,
    CONNECT,
    ACCEPT,
    SENDTO,
    RECVFROM,
    SENDMSG,
    RECVMSG,
    SHUTDOWN,
    BIND,
    LISTEN,
    GETSOCKNAME,
    GETPEERNAME,
    SOCKETPAIR,
    SETSOCKOPT,
    GETSOCKOPT,
    PPOLL,
    ACCEPT4,
];

// Linux's error numbers, returned negated.
const ENOENT: i64 = 2;
const ESRCH: i64 = 3;
const EINTR: i64 = 4;
const EIO: i64 = 5;
const EBADF: i64 = 9;
const ENOMEM: i64 = 12;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EEXIST: i64 = 17;
const ENODEV: i64 = 19;
const ENOTDIR: i64 = 20;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;
const ENOTTY: i64 = 25;
const ESPIPE: i64 = 29;
const EROFS: i64 = 30;
const EPIPE: i64 = 32;
const ERANGE: i64 = 34;
const ENAMETOOLONG: i64 = 36;
const ENOSYS: i64 = 38;
const ENOTSOCK: i64 = 88;

/// The directory a path is taken from when it does not start with `/` and names no folder:
/// the task's own, `/`.
pub const AT_FDCWD: i32 = -100;
const AT_EMPTY_PATH: u64 = 0x1000;
const O_DIRECTORY: u64 = 0o200000;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;

/// Calls asked for that are not here: (program, number), each told once.
static MISSING: Global<BTreeSet<(&'static str, u64)>> = Global::new(BTreeSet::new());

/// The calls some program asked for and the personality does not have, by number.
pub fn missing() -> Vec<u64> {
    let mut numbers: Vec<u64> = unsafe { (*MISSING.get()).iter().map(|&(_, nr)| nr).collect() };
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// A call's name, as Linux calls it.
pub fn name_of(nr: u64) -> &'static str {
    u16::try_from(nr).ok().and_then(|nr| call_name(Abi::X86_64, nr)).unwrap_or("(not a Linux call)")
}

/// A call (or an operation of one) the personality does not have, for the running task.
pub fn not_here_now(nr: u64) -> i64 {
    not_here(sched::current_name(), nr)
}

/// The tick a timespec at `at` says: from now (relative), or since boot (`absolute`: the
/// clocks all start at boot here).
pub fn deadline(at: u64, absolute: bool) -> Result<u64, i64> {
    let mut ts = [0u8; 16];
    if !copy_from_user(at, &mut ts) {
        return Err(-EFAULT);
    }
    let (s, n) = (u64::from_le_bytes(ts[..8].try_into().unwrap()), u64::from_le_bytes(ts[8..].try_into().unwrap()));
    if n >= 1_000_000_000 || (s as i64) < 0 {
        return Err(-EINVAL);
    }
    let ns = s.saturating_mul(1_000_000_000).saturating_add(n);
    let now = TICKS.load(Ordering::Relaxed);
    Ok(if absolute { ns.div_ceil(NS_PER_TICK) } else { now + ns.div_ceil(NS_PER_TICK) })
}

fn not_here(program: &'static str, nr: u64) -> i64 {
    if unsafe { (*MISSING.get()).insert((program, nr)) }
        && u16::try_from(nr).is_ok_and(|n| call_name(Abi::X86_64, n).is_some())
    {
        kprintln!("HELIX-KERNEL: linux: `{program}` asked for {} ({nr}), not in Hélix yet: ENOSYS", name_of(nr));
    }
    -ENOSYS
}

/// A system call of the running Linux task (from trap.rs). Interrupts are off (as for every
/// call).
#[inline(never)]
#[unsafe(link_section = ".text.hot.1")]
pub fn dispatch(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (id, name) = sched::current_task();
    let nr = f.rax;
    if sched::count_syscall() {
        immune::syscall(id, name, nr, Personality::Linux);
    }
    let Some(p) = sched::linux_task() else { return sched::exit_current(255) };
    let (a, b) = (f.rdi, f.rsi);
    let result = match nr {
        // A call on files: done, or the task waits for the file server's answer (and makes
        // this same call again), tries again later (every transfer slot is in use), or waits
        // for a pipe, which a signal can cut short.
        READ | PREAD64 | READV | WRITE | WRITEV | OPEN | OPENAT | CLOSE | STAT | LSTAT | NEWFSTATAT | FSTAT
        | ACCESS | FACCESSAT | FACCESSAT2 | READLINK | READLINKAT | GETDENTS64 | LSEEK | MMAP => {
            match files(p, id, name, nr, f) {
                Step::Done(result) => result,
                Step::Wait => return signals::wait(frame, false),
                Step::Retry => return signals::wait(frame, true),
                Step::Block => return signals::block(frame, true),
                Step::Wrote(n) => return written_so_far(p, frame, n),
            }
        }
        GETPID => p.pid as i64,
        GETTID => id as i64,
        GETPPID if p.parent == processes::ORPHAN => 0,
        GETPPID => p.parent as i64,
        GETUID | GETGID | GETEUID | GETEGID => UID as i64,
        CLOCK_GETTIME => clock(a, b, false),
        _ => return other(p, id, name, nr, frame),
    };
    f.rax = result as u64;
    // A signal it has to take, on its way back (signals.rs).
    if signals::ready(p) {
        return signals::deliver(frame);
    }
    frame
}

/// The calls that are not on the way of every one (`dispatch` has to stay small, as
/// syscall.rs's): out of line.
#[inline(never)]
fn other(p: &mut Task, id: u64, name: &'static str, nr: u64, frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    let result = match nr {
        POLL | PPOLL => return poll_wait(p, frame, nr),
        SOCKET => sockets::socket(p, a, b, c),
        SOCKETPAIR => sockets::socketpair(p, a, b, c, d),
        BIND => sockets::bind(p, a, b, c),
        LISTEN => sockets::listen(p, a),
        CONNECT => sockets::connect(p, a, b, c),
        SHUTDOWN => sockets::shutdown(p, a, b),
        GETSOCKNAME => sockets::name(p, a, b, c, false),
        GETPEERNAME => sockets::name(p, a, b, c, true),
        SETSOCKOPT => sockets::setsockopt(p, a, b, c),
        GETSOCKOPT => sockets::getsockopt(p, a, b, c, d, f.r8),
        ACCEPT | ACCEPT4 | SENDTO | RECVFROM | SENDMSG | RECVMSG => match net(p, id, nr, f) {
            Step::Done(result) => result,
            Step::Block => return signals::block(frame, true),
            Step::Wrote(n) => return written_so_far(p, frame, n),
            Step::Wait | Step::Retry => -EIO,
        },
        IOCTL => {
            if p.open(a) {
                -ENOTTY
            } else {
                -EBADF
            }
        }
        FCNTL => fcntl(p, a, b, c),
        DUP => dup(p, a, None, false),
        DUP2 => dup(p, a, Some(b), false),
        DUP3 if a == b || c & !O_CLOEXEC != 0 => -EINVAL,
        DUP3 => dup(p, a, Some(b), c & O_CLOEXEC != 0),
        PIPE => pipe(p, a, 0),
        PIPE2 => pipe(p, a, b),
        MPROTECT => mprotect(p, a, b, c),
        MUNMAP => munmap(p, a, b),
        BRK => brk(p, a),
        MADVISE => 0,
        RT_SIGACTION => signals::action(p, a, b, c, d),
        RT_SIGPROCMASK => signals::mask(p, a, b, c, d),
        RT_SIGPENDING => signals::pending(p, a, b),
        RT_SIGSUSPEND => return signals::suspend(frame),
        RT_SIGRETURN => return signals::sigreturn(frame),
        KILL => return signals::kill(frame, id, a, b),
        TKILL => return signals::tgkill(frame, id, None, a, b),
        TGKILL => return signals::tgkill(frame, id, Some(a), b, c),
        CLONE | FORK | VFORK => processes::fork(p, f, nr == CLONE),
        EXECVE => return processes::execve(frame),
        WAIT4 => return processes::wait4(frame),
        SIGALTSTACK => {
            // The old one: none (SS_DISABLE).
            let mut old = [0u8; 24];
            old[8] = 2;
            if b != 0 && !copy_to_user(b, &old) { -EFAULT } else { 0 }
        }
        UNAME => uname(a),
        GETCWD => {
            if b < 2 {
                -ERANGE
            } else if !copy_to_user(a, b"/\0") {
                -EFAULT
            } else {
                2
            }
        }
        SET_TID_ADDRESS => {
            p.clear_tid = a;
            id as i64
        }
        SET_ROBUST_LIST => {
            if b == 24 {
                0
            } else {
                -EINVAL
            }
        }
        ARCH_PRCTL => arch_prctl(a, b),
        GETRLIMIT => limits(0, a, 0, b),
        PRLIMIT64 => limits(a, b, c, d),
        GETRANDOM => random(a, b),
        CLOCK_GETRES => clock(a, b, true),
        GETTIMEOFDAY => {
            let ns = now_ns();
            if a != 0 && !copy_to_user(a, &timespec(ns / 1_000_000_000, ns % 1_000_000_000 / 1000)) {
                -EFAULT
            } else {
                0
            }
        }
        TIME => {
            let seconds = now_ns() / 1_000_000_000;
            if a != 0 && !copy_to_user(a, &seconds.to_le_bytes()) { -EFAULT } else { seconds as i64 }
        }
        NANOSLEEP | CLOCK_NANOSLEEP => return nanosleep(p, frame),
        SCHED_YIELD => {
            f.rax = 0;
            return sched::yield_now(frame);
        }
        EXIT => return processes::exit_thread(a & 0xff),
        EXIT_GROUP => return processes::exit_group(a & 0xff),
        FUTEX => return crate::futex::futex(frame),
        SCHED_SETAFFINITY => 0,
        SCHED_GETAFFINITY => {
            // One CPU, the first.
            if b < 8 {
                -EINVAL
            } else if !copy_to_user(c, &1u64.to_le_bytes()) {
                -EFAULT
            } else {
                8
            }
        }
        _ => not_here(name, nr),
    };
    signals::done(frame, result)
}

/// A pipe write that waits for room has written `n` bytes: a signal cuts it short with that
/// much, if it is something; otherwise it waits, as any.
#[inline(never)]
fn written_so_far(p: &mut Task, frame: *mut TrapFrame, n: u64) -> *mut TrapFrame {
    p.written = n;
    if n > 0 && signals::ready(p) {
        p.written = 0;
        return signals::done(frame, n as i64);
    }
    signals::block(frame, true)
}

/// nanosleep and clock_nanosleep: until the time asked for, or a signal (EINTR, and what was
/// left, for a relative one).
#[inline(never)]
fn nanosleep(p: &mut Task, frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (request, absolute, left) =
        if f.rax == NANOSLEEP { (f.rdi, false, f.rsi) } else { (f.rdx, f.rsi & 1 != 0, f.r10) };
    let now = TICKS.load(Ordering::Relaxed);
    let until = match p.sleep_until {
        Some(until) => until,
        None => {
            let mut ts = [0u8; 16];
            if !copy_from_user(request, &mut ts) {
                return signals::done(frame, -EFAULT);
            }
            let (s, n) =
                (u64::from_le_bytes(ts[..8].try_into().unwrap()), u64::from_le_bytes(ts[8..].try_into().unwrap()));
            if n >= 1_000_000_000 || (s as i64) < 0 {
                return signals::done(frame, -EINVAL);
            }
            let mut ns = s.saturating_mul(1_000_000_000).saturating_add(n);
            if absolute {
                ns = ns.saturating_sub(now_ns());
            }
            let until = now + ns.div_ceil(NS_PER_TICK);
            p.sleep_until = Some(until);
            until
        }
    };
    if now >= until {
        p.sleep_until = None;
        return signals::done(frame, 0);
    }
    if signals::cut_short() {
        p.sleep_until = None;
        let rest = (until - now) * NS_PER_TICK;
        if !absolute && left != 0 {
            copy_to_user(left, &timespec(rest / 1_000_000_000, rest % 1_000_000_000));
        }
        f.rax = (-EINTR) as u64;
        return signals::deliver(frame);
    }
    sched::sleep_restart(until, frame)
}

/// The calls on files: standard input and output, or the disk's, through the file server.
#[inline(never)]
fn files(p: &mut Task, id: u64, name: &'static str, nr: u64, f: &TrapFrame) -> Step {
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    match nr {
        READ => read(p, id, a, &[(b, c)], None),
        WRITE => write(p, id, a, &[(b, c)]),
        WRITEV => match iovecs(b, c) {
            Ok(v) => write(p, id, a, &v),
            Err(e) => Step::Done(e),
        },
        PREAD64 if (d as i64) < 0 => Step::Done(-EINVAL),
        PREAD64 => read(p, id, a, &[(b, c)], Some(d)),
        READV => match iovecs(b, c) {
            Ok(v) => read(p, id, a, &v, None),
            Err(e) => Step::Done(e),
        },
        OPEN => open(p, id, name, AT_FDCWD as u64, a, b),
        OPENAT => open(p, id, name, a, b, c),
        CLOSE => close(p, id, a),
        STAT | LSTAT => stat_path(p, id, AT_FDCWD as u64, a, b),
        NEWFSTATAT => match path(b) {
            Ok(path) if path.is_empty() && d & AT_EMPTY_PATH != 0 => fstat(p, id, a, c),
            Ok(_) => stat_path(p, id, a, b, c),
            Err(e) => Step::Done(e),
        },
        FSTAT => fstat(p, id, a, b),
        ACCESS => access(p, id, AT_FDCWD as u64, a, b),
        FACCESSAT | FACCESSAT2 => access(p, id, a, b, c),
        READLINK => readlink(p, id, AT_FDCWD as u64, a),
        READLINKAT => readlink(p, id, a, b),
        GETDENTS64 => entries(p, id, a, b, c),
        LSEEK => match p.disk(a) {
            Some((handle, _)) => seek(p, id, handle, b, c),
            None if matches!(p.what(a), Some(What::Null(_))) => Step::Done(0),
            None if p.open(a) => Step::Done(-ESPIPE),
            None => Step::Done(-EBADF),
        },
        MMAP => mmap(p, id, a, b, c, d, f.r8, f.r9),
        _ => Step::Done(-ENOSYS),
    }
}

/// The calls on sockets that may wait: accept, and sending and receiving.
#[inline(never)]
fn net(p: &mut Task, id: u64, nr: u64, f: &TrapFrame) -> Step {
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    if nr == ACCEPT || nr == ACCEPT4 {
        return sockets::accept(p, id, a, b, c, if nr == ACCEPT4 { d } else { 0 });
    }
    let Some(open) = p.file(a) else { return Step::Done(-EBADF) };
    let What::Socket(socket) = &open.what else { return Step::Done(-ENOTSOCK) };
    let socket = socket.clone();
    let nonblocking = open.nonblocking.get();
    match nr {
        SENDTO | SENDMSG => {
            let (buffers, flags, extra) = if nr == SENDTO {
                let to = match sockets::destination(f.r8, f.r9) {
                    Ok(to) => to,
                    Err(e) => return Step::Done(e),
                };
                (vec![(b, c)], d, Extra { to, fds: Vec::new() })
            } else {
                let h = match sockets::header(b) {
                    Ok(h) => h,
                    Err(e) => return Step::Done(e),
                };
                let buffers = match iovecs(h.iov, h.iov_len) {
                    Ok(v) => v,
                    Err(e) => return Step::Done(e),
                };
                let to = match sockets::destination(h.name, h.name_len) {
                    Ok(to) => to,
                    Err(e) => return Step::Done(e),
                };
                let fds = match sockets::rights(p, &h) {
                    Ok(fds) => fds,
                    Err(e) => return Step::Done(e),
                };
                (buffers, c, Extra { to, fds })
            };
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let done = p.written;
            match sockets::send(p, id, &socket, nonblocking, &buffers, flags, extra, done) {
                Step::Done(n) => {
                    p.written = 0;
                    Step::Done(n)
                }
                step => step,
            }
        }
        RECVFROM => {
            if !copy_user(b, c, true, |_, _, _| {}) {
                return Step::Done(-EFAULT);
            }
            let mut got = Got { from: None, fds: Vec::new(), truncated: false };
            let step = sockets::recv(id, &socket, nonblocking, &[(b, c)], d, &mut got);
            if let Step::Done(n) = step
                && n >= 0
                && f.r8 != 0
            {
                let mut a = vec![1u8, 0];
                if let Some(name) = &got.from {
                    a.push(0);
                    a.extend_from_slice(name);
                }
                let mut room = [0u8; 4];
                if copy_from_user(f.r9, &mut room) {
                    let k = (u32::from_le_bytes(room) as usize).min(a.len());
                    copy_to_user(f.r8, &a[..k]);
                    copy_to_user(f.r9, &(a.len() as u32).to_le_bytes());
                }
            }
            step
        }
        _ => {
            // RECVMSG
            let h = match sockets::header(b) {
                Ok(h) => h,
                Err(e) => return Step::Done(e),
            };
            let buffers = match iovecs(h.iov, h.iov_len) {
                Ok(v) => v,
                Err(e) => return Step::Done(e),
            };
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let mut got = Got { from: None, fds: Vec::new(), truncated: false };
            match sockets::recv(id, &socket, nonblocking, &buffers, c, &mut got) {
                Step::Done(n) if n >= 0 => match sockets::finish_recvmsg(p, b, &h, got, c) {
                    Ok(()) => Step::Done(n),
                    Err(e) => Step::Done(e),
                },
                step => step,
            }
        }
    }
}

/// (address, length) pairs of an iovec array.
fn iovecs(at: u64, count: u64) -> Result<Vec<(u64, u64)>, i64> {
    if count > 1024 {
        return Err(-EINVAL);
    }
    let mut v = Vec::with_capacity(count as usize);
    for i in 0..count {
        let mut iov = [0u8; 16];
        if !copy_from_user(at + i * 16, &mut iov) {
            return Err(-EFAULT);
        }
        v.push((u64::from_le_bytes(iov[..8].try_into().unwrap()), u64::from_le_bytes(iov[8..].try_into().unwrap())));
    }
    Ok(v)
}

/// read, readv and pread64 (from `at`): standard input, a file of the disk, or a pipe.
#[inline(never)]
fn read(p: &mut Task, id: u64, fd: u64, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    let Some(open) = p.file(fd) else { return Step::Done(-EBADF) };
    let input = match &open.what {
        What::Null(access) if access & 3 != 1 => return Step::Done(0),
        What::Input(_) | What::Reads(_) | What::Socket(_) if at.is_some() => return Step::Done(-ESPIPE),
        What::Socket(socket) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let mut got = Got { from: None, fds: Vec::new(), truncated: false };
            return sockets::recv(id, socket, open.nonblocking.get(), buffers, 0, &mut got);
        }
        What::Input(input) => input,
        What::Disk { handle, .. } => return read_disk(p, id, *handle, buffers, at),
        What::Reads(pipe) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            return pipe.borrow_mut().read(id, buffers, open.nonblocking.get());
        }
        _ => return Step::Done(-EBADF),
    };
    let (bytes, read) = &mut *input.borrow_mut();
    let mut total = 0;
    for &(at, len) in buffers {
        let n = (len as usize).min(bytes.len() - *read);
        if !copy_to_user(at, &bytes[*read..*read + n]) {
            return Step::Done(if total > 0 { total } else { -EFAULT });
        }
        *read += n;
        total += n as i64;
    }
    Step::Done(total)
}

/// write and writev: standard output or error, or a pipe.
#[inline(never)]
fn write(p: &mut Task, id: u64, fd: u64, buffers: &[(u64, u64)]) -> Step {
    let Some(open) = p.file(fd) else { return Step::Done(-EBADF) };
    match &open.what {
        What::Output(sink) => Step::Done(write_out(sink, buffers)),
        What::Socket(socket) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let done = p.written;
            let extra = Extra { to: None, fds: Vec::new() };
            match sockets::send(p, id, socket, open.nonblocking.get(), buffers, 0, extra, done) {
                Step::Done(n) => {
                    p.written = 0;
                    Step::Done(n)
                }
                step => step,
            }
        }
        // /dev/null takes it all, and keeps nothing.
        What::Null(access) if access & 3 != 0 => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            Step::Done(buffers.iter().map(|&(_, len)| len as i64).sum())
        }
        What::Writes(pipe) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            match pipe.borrow_mut().write(id, buffers, p.written, open.nonblocking.get()) {
                Ok(Step::Done(n)) => {
                    p.written = 0;
                    Step::Done(n)
                }
                Ok(step) => step,
                Err(done) => {
                    // Nobody can read it: EPIPE, and SIGPIPE, which ends the writer by default.
                    p.written = 0;
                    signals::send_thread(id, SIGPIPE, Info { code: SI_USER, pid: p.pid as u32, status: 0 });
                    Step::Done(if done > 0 { done as i64 } else { -EPIPE })
                }
            }
        }
        _ => Step::Done(-EBADF),
    }
}

fn write_out(sink: &Sink, buffers: &[(u64, u64)]) -> i64 {
    let out = &mut *sink.borrow_mut();
    let mut total = 0;
    for &(at, len) in buffers {
        if !copy_user(at, len, false, |_, _, _| {}) {
            return if total > 0 { total } else { -EFAULT };
        }
        copy_user(at, len, false, |_, phys, n| {
            let room = OUTPUT_MAX.saturating_sub(out.len()).min(n);
            out.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(phys), room) });
        });
        total += len as i64;
    }
    total
}

/// A path the task names, as bytes (without its ending 0).
pub fn path(at: u64) -> Result<Vec<u8>, i64> {
    let mut path = Vec::new();
    loop {
        let mut byte = [0u8];
        if !copy_from_user(at + path.len() as u64, &mut byte) {
            return Err(-EFAULT);
        }
        if byte[0] == 0 {
            return Ok(path);
        }
        if path.len() == 4095 {
            return Err(-ENAMETOOLONG);
        }
        path.push(byte[0]);
    }
}

// --- Files ---------------------------------------------------------------------------------------
//
// Every call here is out of line (#[inline(never)]), and `dispatch` reaches them through one
// function (`files`): the way of every Linux call goes through `dispatch`, which has to stay
// small (as syscall.rs's).

/// A step of a call that asks the file server, or waits for a pipe or a socket.
pub enum Step {
    Done(i64),
    /// It waits for the file server's answer.
    Wait,
    /// It tries again later (every transfer slot is in use).
    Retry,
    /// It waits for a pipe: a signal can cut it short (signals::block).
    Block,
    /// A pipe write waits for room, with this much of it written.
    Wrote(u64),
}

/// The file server's answer to this very call, if the task asked it before and the answer
/// has come; otherwise the request goes now, and the task waits. Gives (result, slot): the
/// caller frees the slot.
fn ask(p: &mut Task, id: u64, request: Request, path: Option<&[u8]>) -> Result<(i64, u8), Step> {
    if let Some(slot) = p.waiting {
        return match storage::collect(slot) {
            Some(result) => {
                p.waiting = None;
                Ok((result, slot))
            }
            None => Err(Step::Wait),
        };
    }
    match storage::ask(id, request, path) {
        Ok(slot) => {
            p.waiting = Some(slot);
            Err(Step::Wait)
        }
        Err(NotSent::Busy) => Err(Step::Retry),
        Err(NotSent::Down) => Err(Step::Done(-EIO)),
    }
}

fn request(op: u8, handle: u64, position: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position, length, path: 0 }
}

/// The server's errors are the POSIX numbers, the same as Linux's.
fn errno(result: i64) -> i64 {
    result
}

/// `name` as an absolute path, from the folder `dirfd` (or `/`, where every Linux task is,
/// for AT_FDCWD), with `.`, `..` and repeated `/` taken out; and whether it has to be a
/// folder (it ended in `/`).
pub fn absolute(p: &Task, dirfd: u64, name: &[u8]) -> Result<(Vec<u8>, bool), i64> {
    if name.is_empty() {
        return Err(-ENOENT);
    }
    let mut full: Vec<u8> = Vec::with_capacity(name.len() + 8);
    if name[0] != b'/' && dirfd as i32 != AT_FDCWD {
        match p.what(dirfd) {
            Some(What::Disk { path, directory: true, .. }) => full.extend_from_slice(path),
            Some(_) => return Err(-ENOTDIR),
            None => return Err(-EBADF),
        }
    }
    full.push(b'/');
    full.extend_from_slice(name);
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in full.split(|&c| c == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let mut out = Vec::with_capacity(full.len());
    for part in &parts {
        out.push(b'/');
        out.extend_from_slice(part);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    Ok((out, name.last() == Some(&b'/')))
}

/// The path on the disk of `path` (absolute): the same, since the disk is the root (hito N6);
/// none before the disk has started.
fn on_disk(path: &[u8]) -> Option<&[u8]> {
    storage::started().then_some(path)
}

/// open and openat: the law first (it reads it as reading or writing that path); then, under
/// /disk, the file server opens it; anything else is not there.
#[inline(never)]
fn open(p: &mut Task, id: u64, program: &'static str, dirfd: u64, at: u64, flags: u64) -> Step {
    let name = match path(at) {
        Ok(name) => name,
        Err(e) => return Step::Done(e),
    };
    let (full, folder) = match absolute(p, dirfd, &name) {
        Ok(f) => f,
        Err(e) => return Step::Done(e),
    };
    // Writing: opened to write, or to create or empty it.
    let writes = flags & 3 != 0 || flags & (0x40 | 0x200) != 0;
    if let Ok(path) = core::str::from_utf8(&full)
        && p.waiting.is_none()
        && !immune::law_allows_file(id, program, path, writes)
    {
        return Step::Done(-EACCES);
    }
    let Some(disk_path) = on_disk(&full) else { return Step::Done(-ENOENT) };
    // /dev/null, as every Linux program expects it to be there (BusyBox's sh gives it to the
    // commands it runs in the background as their standard input): the personality's own,
    // not the disk's.
    if disk_path == b"/dev/null" {
        if folder || flags & O_DIRECTORY != 0 {
            return Step::Done(-ENOTDIR);
        }
        let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
        p.put(fd, Fd { open: Open::new(What::Null(flags & 3)), cloexec: flags & O_CLOEXEC != 0 });
        return Step::Done(fd as i64);
    }
    if writes {
        return Step::Done(-EROFS); // the disk is read-only (helixfs, version 0)
    }
    let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
    let must_be_folder = (flags & O_DIRECTORY != 0 || folder) as u64;
    let (handle, slot) = match ask(p, id, request(op::OPEN, 0, 0, must_be_folder), Some(disk_path)) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    let attributes = storage::attributes(slot);
    storage::free(slot);
    if handle < 0 {
        return Step::Done(errno(handle));
    }
    let open = Open::new(What::Disk {
        handle: handle as u64,
        path: disk_path.to_vec(),
        directory: attributes.is_directory(),
        inode: attributes.inode,
        size: attributes.size,
    });
    p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
    Step::Done(fd as i64)
}

/// close: the descriptor goes; its file closes when no descriptor of any process has it
/// (a disk file's handle goes back to the server then, without waiting, storage.rs).
#[inline(never)]
fn close(p: &mut Task, _id: u64, fd: u64) -> Step {
    if !p.open(fd) {
        return Step::Done(-EBADF);
    }
    p.fds[fd as usize] = None;
    Step::Done(0)
}

/// dup, dup2 and dup3: descriptor `to` (or the lowest closed one) is `fd`'s open file too.
#[inline(never)]
fn dup(p: &mut Task, fd: u64, to: Option<u64>, cloexec: bool) -> i64 {
    let Some(open) = p.file(fd) else { return -EBADF };
    let to = match to {
        Some(to) if to >= 1024 => return -EBADF,
        Some(to) if to == fd => return to as i64,
        Some(to) => to,
        None => match p.free_fd(0) {
            Some(to) => to,
            None => return -EMFILE,
        },
    };
    p.put(to, Fd { open, cloexec });
    to as i64
}

/// Each pipe's number for fstat.
static PIPES: AtomicU64 = AtomicU64::new(0x1000);

/// pipe and pipe2: a new pipe, its read end and its write end, in the two lowest closed
/// descriptors.
#[inline(never)]
fn pipe(p: &mut Task, at: u64, flags: u64) -> i64 {
    if flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
        return -EINVAL;
    }
    if !copy_user(at, 8, true, |_, _, _| {}) {
        return -EFAULT;
    }
    let Some(r) = p.free_fd(0) else { return -EMFILE };
    let Some(w) = p.free_fd(r + 1) else { return -EMFILE };
    let pipe = Rc::new(RefCell::new(Pipe::new(PIPES.fetch_add(1, Ordering::Relaxed))));
    let (reads, writes) = (Open::new(What::Reads(pipe.clone())), Open::new(What::Writes(pipe)));
    reads.nonblocking.set(flags & O_NONBLOCK != 0);
    writes.nonblocking.set(flags & O_NONBLOCK != 0);
    let cloexec = flags & O_CLOEXEC != 0;
    p.put(r, Fd { open: reads, cloexec });
    p.put(w, Fd { open: writes, cloexec });
    let mut both = [0u8; 8];
    both[..4].copy_from_slice(&(r as i32).to_le_bytes());
    both[4..].copy_from_slice(&(w as i32).to_le_bytes());
    copy_to_user(at, &both);
    0
}

#[inline(never)]
fn read_disk(p: &mut Task, id: u64, handle: u64, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    // The buffers first: a read the task cannot take is not asked for.
    if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
        return Step::Done(-EFAULT);
    }
    let wanted = buffers.iter().map(|&(_, len)| len).sum::<u64>().min(SLOT_DATA as u64);
    if wanted == 0 {
        return Step::Done(0);
    }
    let asked = match at {
        Some(position) => request(op::READ_AT, handle, position, wanted),
        None => request(op::READ, handle, 0, wanted),
    };
    let (n, slot) = match ask(p, id, asked, None) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    if n > 0 {
        let mut data = vec![0u8; n as usize];
        storage::data(slot, 0, &mut data);
        let mut done = 0;
        for &(ptr, len) in buffers {
            let k = (len as usize).min(data.len() - done);
            copy_to_user(ptr, &data[done..done + k]);
            done += k;
        }
    }
    storage::free(slot);
    Step::Done(if n < 0 { errno(n) } else { n })
}

#[inline(never)]
fn seek(p: &mut Task, id: u64, handle: u64, offset: u64, whence: u64) -> Step {
    if whence > 2 {
        return Step::Done(-EINVAL);
    }
    let (result, slot) = match ask(p, id, request(op::SEEK, handle, offset, whence), None) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    storage::free(slot);
    Step::Done(errno(result))
}

/// getdents64: the folder's next entries, in the server's records (the same layout).
#[inline(never)]
fn entries(p: &mut Task, id: u64, fd: u64, at: u64, count: u64) -> Step {
    let handle = match p.disk(fd) {
        Some((handle, true)) => handle,
        Some((_, false)) => return Step::Done(-ENOTDIR),
        None if p.open(fd) => return Step::Done(-ENOTDIR),
        None => return Step::Done(-EBADF),
    };
    if !copy_user(at, count, true, |_, _, _| {}) {
        return Step::Done(-EFAULT);
    }
    let (n, slot) = match ask(p, id, request(op::ENTRIES, handle, 0, count.min(SLOT_DATA as u64)), None) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    if n > 0 {
        let mut data = vec![0u8; n as usize];
        storage::data(slot, 0, &mut data);
        copy_to_user(at, &data);
    }
    storage::free(slot);
    Step::Done(if n < 0 { errno(n) } else { n })
}

/// Linux's struct stat for a file of the disk.
fn stat_of(a: &Attributes) -> [u8; 144] {
    let mut st = [0u8; 144];
    let mut put = |at: usize, v: u64| st[at..at + 8].copy_from_slice(&v.to_le_bytes());
    put(0, DISK_DEVICE); // st_dev
    put(8, a.inode);
    put(16, a.links as u64);
    put(40, 0); // st_rdev
    put(48, a.size);
    put(56, PAGE); // st_blksize
    put(64, a.size.div_ceil(PAGE) * (PAGE / 512)); // st_blocks
    for at in [72, 88, 104] {
        put(at, a.mtime as u64); // access, change and change of status: the same date
        put(at + 8, a.mtime_ns as u64);
    }
    st[24..28].copy_from_slice(&a.mode.to_le_bytes());
    st[28..32].copy_from_slice(&a.uid.to_le_bytes());
    st[32..36].copy_from_slice(&a.gid.to_le_bytes());
    st
}

/// The device number Linux programs see for the disk.
const DISK_DEVICE: u64 = 0x4801;

/// The attributes of the path at `at` (from `dirfd`), from the server; for the caller to
/// use while the slot is held.
fn look_up(p: &mut Task, id: u64, dirfd: u64, at: u64) -> Result<Attributes, Step> {
    let name = path(at).map_err(Step::Done)?;
    let (full, folder) = absolute(p, dirfd, &name).map_err(Step::Done)?;
    let Some(disk_path) = on_disk(&full) else { return Err(Step::Done(-ENOENT)) };
    let (result, slot) = ask(p, id, request(op::LOOK_UP, 0, 0, 0), Some(disk_path))?;
    let attributes = storage::attributes(slot);
    storage::free(slot);
    if result < 0 {
        return Err(Step::Done(errno(result)));
    }
    if folder && !attributes.is_directory() {
        return Err(Step::Done(-ENOTDIR));
    }
    Ok(attributes)
}

/// stat, lstat and newfstatat: what the server says of the path. There are no links on the
/// disk, so lstat is stat.
#[inline(never)]
fn stat_path(p: &mut Task, id: u64, dirfd: u64, at: u64, out: u64) -> Step {
    match look_up(p, id, dirfd, at) {
        Ok(a) => Step::Done(if copy_to_user(out, &stat_of(&a)) { 0 } else { -EFAULT }),
        Err(step) => step,
    }
}

/// Standard input, output and error look like pipes, as they are on Linux when a program's
/// output is taken, and pipes are; a file of the disk is what the server says.
#[inline(never)]
fn fstat(p: &mut Task, id: u64, fd: u64, at: u64) -> Step {
    if let Some((handle, _)) = p.disk(fd) {
        let (result, slot) = match ask(p, id, request(op::ATTRIBUTES, handle, 0, 0), None) {
            Ok(answer) => answer,
            Err(step) => return step,
        };
        let attributes = storage::attributes(slot);
        storage::free(slot);
        if result < 0 {
            return Step::Done(errno(result));
        }
        return Step::Done(if copy_to_user(at, &stat_of(&attributes)) { 0 } else { -EFAULT });
    }
    let Some(what) = p.what(fd) else { return Step::Done(-EBADF) };
    if let What::Null(_) = what {
        // A character device, rw-rw-rw-, number 1:3, as Linux's /dev/null.
        let mut st = [0u8; 144];
        st[8..16].copy_from_slice(&4u64.to_le_bytes()); // st_ino
        st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
        st[24..28].copy_from_slice(&0o020666u32.to_le_bytes()); // st_mode
        st[40..48].copy_from_slice(&0x103u64.to_le_bytes()); // st_rdev
        st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
        return Step::Done(if copy_to_user(at, &st) { 0 } else { -EFAULT });
    }
    let (inode, mode) = match what {
        What::Reads(pipe) | What::Writes(pipe) => (pipe.borrow().number, 0o010600u32),
        What::Socket(socket) => (socket.borrow().number, 0o140777), // a socket, rwxrwxrwx
        _ => (fd + 1, 0o010600),
    };
    let mut st = [0u8; 144];
    st[8..16].copy_from_slice(&inode.to_le_bytes()); // st_ino
    st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
    st[24..28].copy_from_slice(&mode.to_le_bytes()); // st_mode: a pipe, rw-------, or a socket
    st[28..32].copy_from_slice(&(UID as u32).to_le_bytes());
    st[32..36].copy_from_slice(&(UID as u32).to_le_bytes());
    st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
    Step::Done(if copy_to_user(at, &st) { 0 } else { -EFAULT })
}

/// access and faccessat: whether the task may read (4), write (2) or run (1) the path, by
/// its owner's bits (every Linux task is its owner, 1000). Nothing on the disk can be
/// written.
#[inline(never)]
fn access(p: &mut Task, id: u64, dirfd: u64, at: u64, mode: u64) -> Step {
    if mode > 7 {
        return Step::Done(-EINVAL);
    }
    match look_up(p, id, dirfd, at) {
        Ok(_) if mode & 2 != 0 => Step::Done(-EROFS),
        Ok(a) => {
            let own = if a.uid as u64 == UID { (a.mode >> 6) & 7 } else { a.mode & 7 } as u64;
            Step::Done(if own & mode == mode { 0 } else { -EACCES })
        }
        Err(step) => step,
    }
}

/// readlink and readlinkat: there are no links on the disk.
#[inline(never)]
fn readlink(p: &mut Task, id: u64, dirfd: u64, at: u64) -> Step {
    match look_up(p, id, dirfd, at) {
        Ok(_) => Step::Done(-EINVAL),
        Err(step) => step,
    }
}

/// poll(fds, n, timeout) and ppoll(fds, n, timeout, mask, size): what is ready now; if
/// nothing, the thread waits (hito N8) until something is, its time runs out, or a signal
/// cuts it short (EINTR). ppoll's mask is the thread's while it waits.
#[inline(never)]
fn poll_wait(p: &mut Task, frame: *mut TrapFrame, nr: u64) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (at, count) = (f.rdi, f.rsi);
    let now = TICKS.load(Ordering::Relaxed);
    let masked = nr == PPOLL && f.r10 != 0;
    let until = match p.poll_until {
        Some(until) => until,
        None => {
            let until = if nr == POLL {
                let ms = f.rdx as i32;
                (ms >= 0).then(|| now + (ms as u64 * 1_000_000).div_ceil(NS_PER_TICK))
            } else if f.rdx == 0 {
                None
            } else {
                match deadline(f.rdx, false) {
                    Ok(until) => Some(until),
                    Err(e) => return signals::done(frame, e),
                }
            };
            if masked {
                let mut m = [0u8; 8];
                if f.r8 != 8 {
                    return signals::done(frame, -EINVAL);
                }
                if !copy_from_user(f.r10, &mut m) {
                    return signals::done(frame, -EFAULT);
                }
                signals::swap_mask(p, u64::from_le_bytes(m));
            }
            p.poll_until = Some(until);
            until
        }
    };
    let ready = poll(p, at, count);
    let finish = |p: &mut Task, frame: *mut TrapFrame, result: i64| {
        p.poll_until = None;
        if masked {
            signals::restore_mask(p);
        }
        signals::done(frame, result)
    };
    if ready != 0 || until.is_some_and(|u| now >= u) {
        return finish(p, frame, ready);
    }
    if signals::cut_short() {
        p.poll_until = None;
        return signals::interrupted(frame, false);
    }
    // Woken by any of them when it changes.
    let id = sched::current_task().0;
    for i in 0..count.min(64) {
        let mut pfd = [0u8; 8];
        if !copy_from_user(at + i * 8, &mut pfd) {
            break;
        }
        let fd = i32::from_le_bytes(pfd[..4].try_into().unwrap());
        match p.what(fd as u64) {
            Some(What::Reads(pipe) | What::Writes(pipe)) => pipe.borrow_mut().wait(id),
            Some(What::Socket(socket)) => socket.borrow_mut().wait(id),
            _ => {}
        }
    }
    match until {
        Some(until) => sched::wait_until(until, frame),
        None => sched::wait_for_answer(frame),
    }
}

fn poll(p: &Task, at: u64, count: u64) -> i64 {
    if count > 64 {
        return -EINVAL;
    }
    let mut ready = 0;
    for i in 0..count {
        let mut pfd = [0u8; 8];
        if !copy_from_user(at + i * 8, &mut pfd) {
            return -EFAULT;
        }
        let fd = i32::from_le_bytes(pfd[..4].try_into().unwrap());
        let events = u16::from_le_bytes(pfd[4..6].try_into().unwrap());
        let revents: u16 = match p.what(fd as u64) {
            _ if fd < 0 => 0,
            None => 0x20,                          // POLLNVAL
            Some(What::Input(_)) => events & 1,    // POLLIN: what is left, or its end, is always there
            Some(What::Disk { .. }) => events & 5, // a file is always ready, as on Linux
            Some(What::Output(_)) => events & 4,   // POLLOUT
            Some(What::Null(_)) => events & 5,     // always ready, as on Linux
            Some(What::Socket(socket)) => socket.borrow().events(events),
            // A pipe, as Linux says: POLLIN with bytes, POLLHUP with no writers; POLLOUT with
            // room, POLLERR with no readers.
            Some(What::Reads(pipe)) => {
                let pipe = pipe.borrow();
                (if pipe.len() > 0 { events & 1 } else { 0 }) | if pipe.writers() == 0 { 0x10 } else { 0 }
            }
            Some(What::Writes(pipe)) => {
                let pipe = pipe.borrow();
                (if pipe.len() < crate::pipes::SIZE { events & 4 } else { 0 }) | if pipe.readers() == 0 { 8 } else { 0 }
            }
        };
        pfd[6..8].copy_from_slice(&revents.to_le_bytes());
        if !copy_to_user(at + i * 8, &pfd) {
            return -EFAULT;
        }
        ready += (revents != 0) as i64;
    }
    ready
}

#[inline(never)]
fn fcntl(p: &mut Task, fd: u64, cmd: u64, arg: u64) -> i64 {
    let Some(open) = p.file(fd) else { return -EBADF };
    match cmd {
        // F_DUPFD and F_DUPFD_CLOEXEC: the lowest closed descriptor from `arg`.
        0 | 1030 => {
            if arg >= 1024 {
                return -EINVAL;
            }
            match p.free_fd(arg) {
                Some(to) => {
                    p.put(to, Fd { open, cloexec: cmd == 1030 });
                    to as i64
                }
                None => -EMFILE,
            }
        }
        // F_GETFD and F_SETFD: FD_CLOEXEC.
        1 => p.fds[fd as usize].as_ref().is_some_and(|f| f.cloexec) as i64,
        2 => {
            if let Some(f) = p.fds[fd as usize].as_mut() {
                f.cloexec = arg & 1 != 0;
            }
            0
        }
        // F_GETFL: O_RDONLY for standard input and a pipe's read end, O_WRONLY for output,
        // error and a pipe's write end, and O_RDONLY | O_LARGEFILE for a file of the disk;
        // with O_NONBLOCK if it is set.
        3 => {
            let mode = match &open.what {
                What::Input(_) | What::Reads(_) => 0,
                What::Disk { .. } => 0o100000,
                What::Null(access) => (*access as i64) | 0o100000,
                What::Socket(_) => 2, // O_RDWR
                What::Output(_) | What::Writes(_) => 1,
            };
            mode | if open.nonblocking.get() { O_NONBLOCK as i64 } else { 0 }
        }
        // F_SETFL: only O_NONBLOCK changes anything here.
        4 => {
            open.nonblocking.set(arg & O_NONBLOCK != 0);
            0
        }
        _ => -EINVAL,
    }
}

fn uname(at: u64) -> i64 {
    let mut u = [0u8; 6 * 65];
    for (i, field) in
        [&b"Linux"[..], b"helix", b"6.8.0-helix", b"#1 SMP Helix", b"x86_64", b"(none)"].iter().enumerate()
    {
        u[i * 65..i * 65 + field.len()].copy_from_slice(field);
    }
    if copy_to_user(at, &u) { 0 } else { -EFAULT }
}

fn arch_prctl(code: u64, addr: u64) -> i64 {
    match code {
        0x1002 => {
            // ARCH_SET_FS: anywhere in the task's own half.
            if addr >= USER_END {
                return -1; // EPERM
            }
            sched::set_fs_base(addr);
            0
        }
        0x1003 => {
            if copy_to_user(addr, &sched::fs_base().to_le_bytes()) {
                0
            } else {
                -EFAULT
            }
        }
        _ => -EINVAL,
    }
}

/// getrlimit and prlimit64 (of itself only): the stack is 8 MiB, as Linux gives, and
/// anything else unlimited. New limits are taken and change nothing.
fn limits(pid: u64, resource: u64, _new: u64, old: u64) -> i64 {
    if pid != 0 && pid != sched::current_task().0 {
        return -ESRCH;
    }
    if resource > 15 {
        return -EINVAL;
    }
    let (cur, max) = match resource {
        3 => (8 << 20, u64::MAX), // RLIMIT_STACK
        7 => (1024, 1024),        // RLIMIT_NOFILE
        _ => (u64::MAX, u64::MAX),
    };
    let mut r = [0u8; 16];
    r[..8].copy_from_slice(&u64::to_le_bytes(cur));
    r[8..].copy_from_slice(&u64::to_le_bytes(max));
    if old != 0 && !copy_to_user(old, &r) { -EFAULT } else { 0 }
}

fn random(at: u64, len: u64) -> i64 {
    let len = len.min(1 << 25);
    let mut done = 0;
    while done < len {
        let bytes = crate::arch::random().to_le_bytes();
        let n = (len - done).min(8);
        if !copy_to_user(at + done, &bytes[..n as usize]) {
            return if done > 0 { done as i64 } else { -EFAULT };
        }
        done += n;
    }
    len as i64
}

/// Time since boot. There is no real-time clock yet: the wall clock starts at 1970 too.
fn now_ns() -> u64 {
    TICKS.load(Ordering::Relaxed) * NS_PER_TICK
}

fn timespec(seconds: u64, fraction: u64) -> [u8; 16] {
    let mut t = [0u8; 16];
    t[..8].copy_from_slice(&seconds.to_le_bytes());
    t[8..].copy_from_slice(&fraction.to_le_bytes());
    t
}

fn clock(clock: u64, at: u64, resolution: bool) -> i64 {
    if clock > 11 {
        return -EINVAL;
    }
    let ns = if resolution { NS_PER_TICK } else { now_ns() };
    if at != 0 && !copy_to_user(at, &timespec(ns / 1_000_000_000, ns % 1_000_000_000)) { -EFAULT } else { 0 }
}

// --- Memory --------------------------------------------------------------------------------------

const PROT_READ: u64 = 1;
const PROT_WRITE: u64 = 2;
const PROT_EXEC: u64 = 4;

/// The page flags `prot` asks for; none for PROT_NONE (the page is the kernel's to touch
/// only). Writable and executable at once is never given.
fn page_flags(prot: u64) -> u64 {
    if prot & (PROT_READ | PROT_WRITE | PROT_EXEC) == 0 {
        return NO_EXECUTE;
    }
    USER | if prot & PROT_WRITE != 0 { WRITABLE } else { 0 } | if prot & PROT_EXEC != 0 { 0 } else { NO_EXECUTE }
}

fn fresh(root: u64, at: u64, flags: u64) -> bool {
    let Some(frame) = memory::alloc_frame() else { return false };
    unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
    memory::map(root, at, frame, flags);
    true
}

fn release(root: u64, at: u64) {
    memory::release(root, at);
}

/// The protection of the region mmap gave that `at` is in, if any.
fn region_prot(p: &Task, at: u64) -> Option<u64> {
    p.regions.iter().find(|&&(start, end, _)| (start..end).contains(&at)).map(|&(_, _, prot)| prot)
}

fn in_regions(p: &Task, at: u64) -> bool {
    region_prot(p, at).is_some()
}

/// Takes [start, end) out of the regions mmap gave.
fn forget(p: &mut Task, start: u64, end: u64) {
    let mut kept = Vec::with_capacity(p.regions.len() + 1);
    for &(s, e, prot) in &p.regions {
        if e <= start || s >= end {
            kept.push((s, e, prot));
            continue;
        }
        if s < start {
            kept.push((s, start, prot));
        }
        if e > end {
            kept.push((end, e, prot));
        }
    }
    p.regions = kept;
}

/// The parts of [start, end) in regions mmap gave have protection `prot` from now on.
fn set_prot(p: &mut Task, start: u64, end: u64, prot: u64) {
    let inside: Vec<(u64, u64)> = p
        .regions
        .iter()
        .filter(|&&(s, e, _)| s < end && e > start)
        .map(|&(s, e, _)| (s.max(start), e.min(end)))
        .collect();
    for (s, e) in inside {
        forget(p, s, e);
        p.regions.push((s, e, prot));
    }
}

/// A page of the running Linux task's memory at `at` that is not there yet, to be read (or
/// written, `write`): a fresh zero page if a region mmap gave allows it, or the stack growing
/// to it (hito N8: anonymous memory, thread stacks included, gets its pages when first
/// touched, by the task or by the kernel for it). Whether it is there now.
pub fn demand(at: u64, write: bool) -> bool {
    if sched::current_personality() != Personality::Linux {
        return false;
    }
    let Some(p) = sched::linux_task() else { return false };
    let page = at & !(PAGE - 1);
    let root = sched::current_root();
    if memory::page(root, page).is_some() {
        return false;
    }
    match region_prot(p, page) {
        Some(prot) if prot & (PROT_READ | PROT_WRITE | PROT_EXEC) != 0 && (!write || prot & PROT_WRITE != 0) => {
            fresh(root, page, page_flags(prot))
        }
        Some(_) => false,
        None => grow_stack(page, 0),
    }
}

/// A page fault of the running task at `address` (`error` as the CPU gave it): a Linux task's
/// page that is not there yet but may be (`demand`). Whether it goes on.
pub fn fault(address: u64, error: u64) -> bool {
    if error & 1 != 0 {
        return false; // the page is there: what it did is not allowed
    }
    if error & 0x10 != 0
        && let Some(p) = sched::linux_task()
        && region_prot(p, address).is_some_and(|prot| prot & PROT_EXEC == 0)
    {
        return false; // running what is not code
    }
    demand(address, error & 2 != 0)
}

/// Page-aligned [start, end) of a call's address and length, inside the task's half.
fn span(at: u64, len: u64) -> Option<(u64, u64)> {
    let end = at.checked_add(len)?.checked_add(PAGE - 1)? & !(PAGE - 1);
    (at % PAGE == 0 && len > 0 && at >= PAGE && end <= USER_END).then_some((at, end))
}

const MAP_SHARED: u64 = 1;
const MAP_PRIVATE: u64 = 2;
const MAP_FIXED: u64 = 0x10;
const MAP_ANONYMOUS: u64 = 0x20;
const MAP_FIXED_NOREPLACE: u64 = 0x10_0000;

/// mmap: memory of its own (anonymous), or a private copy of a file of the disk.
#[allow(clippy::too_many_arguments)]
fn mmap(p: &mut Task, id: u64, hint: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> Step {
    if p.filling.is_some() {
        return map_file(p, id, hint, len, prot, flags, fd, offset); // a fill this same call began
    }
    if prot & !7 != 0 || flags & (MAP_SHARED | MAP_PRIVATE) == 0 || len == 0 {
        return Step::Done(-EINVAL);
    }
    if prot & PROT_WRITE != 0 && prot & PROT_EXEC != 0 {
        return Step::Done(-EACCES); // W^X
    }
    if flags & MAP_ANONYMOUS == 0 {
        return map_file(p, id, hint, len, prot, flags, fd, offset);
    }
    let start = match place(p, hint, len, flags) {
        Ok(start) => start,
        Err(e) => return Step::Done(e),
    };
    Step::Done(reserve(p, start, len, prot))
}

/// Where a mapping of `len` bytes goes, as `flags` say: at `hint` (fixed; what was there goes),
/// or the next place down that nothing has (a fixed mapping may have taken some).
fn place(p: &mut Task, hint: u64, len: u64, flags: u64) -> Result<u64, i64> {
    let size = len.checked_add(PAGE - 1).map(|l| l & !(PAGE - 1)).ok_or(-ENOMEM)?;
    let root = sched::current_root();
    if flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0 {
        let (start, end) = span(hint, size).ok_or(-EINVAL)?;
        if end > STACK_GUARD && start < STACK_TOP {
            return Err(-ENOMEM); // the stack's place
        }
        let taken = (start..end).step_by(PAGE as usize).any(|a| memory::page(root, a).is_some() || in_regions(p, a));
        if taken && flags & MAP_FIXED_NOREPLACE != 0 {
            return Err(-EEXIST);
        }
        for a in (start..end).step_by(PAGE as usize) {
            release(root, a);
        }
        forget(p, start, end);
        return Ok(start);
    }
    loop {
        let start = p.mmap_next.checked_sub(size).ok_or(-ENOMEM)?;
        if start < p.brk_start + BRK_MAX {
            return Err(-ENOMEM);
        }
        p.mmap_next = start;
        if !(start..start + size).step_by(PAGE as usize).any(|a| memory::page(root, a).is_some() || in_regions(p, a)) {
            return Ok(start);
        }
    }
}

/// [start, start + len) is the task's from now on, with `prot`: its pages are fresh zero pages,
/// each given when first touched (`demand`). Gives `start`.
fn reserve(p: &mut Task, start: u64, len: u64, prot: u64) -> i64 {
    let end = start + len.div_ceil(PAGE) * PAGE;
    p.regions.push((start, end, prot));
    start as i64
}

/// mmap of a file of the disk (hito N6, mejora 6). Its pages come from what the kernel keeps
/// (storage.rs): until they are all kept, the server is asked to fill the next run of them,
/// at most LOAN_SIZE a request, and the task waits and makes this same call again, which
/// goes on where it was (`p.filling`). Then a read-only mapping maps the kept pages, shared
/// and never written (`BORROWED` makes mprotect copy them first); a writable one gets a copy.
/// Pages wholly past the end of the file are fresh zero pages, not kept.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn map_file(p: &mut Task, id: u64, hint: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> Step {
    let (handle, inode, file_size) = match p.what(fd) {
        Some(What::Disk { handle, directory: false, inode, size, .. }) => (*handle, *inode, *size),
        Some(_) => return Step::Done(-ENODEV), // a folder, standard input, output and error, a pipe
        None => return Step::Done(-EBADF),
    };
    let fill = match p.filling {
        Some(fill) => fill,
        None => {
            // The disk is read-only: a shared mapping to write could never reach the file.
            if flags & MAP_SHARED != 0 && prot & PROT_WRITE != 0 {
                return Step::Done(-EACCES);
            }
            if offset % PAGE != 0 {
                return Step::Done(-EINVAL);
            }
            let start = match place(p, hint, len, flags) {
                Ok(start) => start,
                Err(e) => return Step::Done(e),
            };
            if prot == 0 {
                return Step::Done(reserve(p, start, len, 0));
            }
            Fill { start, size: len.div_ceil(PAGE) * PAGE, offset }
        }
    };
    // The answer for the run asked last time.
    if let Some(slot) = p.waiting {
        let Some(n) = storage::collect(slot) else { return Step::Wait };
        p.waiting = None;
        storage::free(slot);
        if n < 0 {
            p.filling = None;
            return Step::Done(errno(n));
        }
    }
    let first = fill.offset / PAGE;
    // The pages of the file in it: up to its last page, the one the end of the file is in.
    let in_file = file_size.div_ceil(PAGE).saturating_sub(first).min(fill.size / PAGE);
    match storage::pages(inode, first, in_file) {
        Pages::Missing { first, count } => match storage::fill(id, handle, inode, first, count) {
            Ok(slot) => {
                p.waiting = Some(slot);
                p.filling = Some(fill);
                Step::Wait
            }
            Err(NotSent::Busy) => {
                p.filling = Some(fill);
                Step::Retry
            }
            Err(NotSent::Down) => {
                p.filling = None;
                Step::Done(-EIO)
            }
        },
        // Someone else asked for them first: they are on their way.
        Pages::Filling => {
            p.filling = Some(fill);
            Step::Retry
        }
        Pages::Ready => {
            p.filling = None;
            Step::Done(map_kept(p, fill, prot, inode, first, in_file))
        }
    }
}

/// Maps a file mapping whose pages are all kept: shared if read-only, copied if writable, and
/// fresh zero pages past the file. Gives its start, or ENOMEM.
fn map_kept(p: &mut Task, fill: Fill, prot: u64, inode: u64, first: u64, in_file: u64) -> i64 {
    let root = sched::current_root();
    let flags = page_flags(prot);
    let writable = prot & PROT_WRITE != 0;
    for i in 0..fill.size / PAGE {
        let at = fill.start + i * PAGE;
        let kept = if i < in_file { storage::take_page(inode, first + i) } else { None };
        let mapped = match kept {
            Some(frame) if !writable => {
                memory::map(root, at, frame, flags | memory::SHARED | BORROWED);
                FILE_PAGES_SHARED.fetch_add(1, Ordering::Relaxed);
                true
            }
            Some(frame) => {
                let copied = fresh(root, at, flags);
                if copied {
                    let (copy, _) = memory::page(root, at).expect("just mapped");
                    unsafe { core::ptr::copy_nonoverlapping(memory::virt(frame), memory::virt(copy), PAGE as usize) };
                    FILE_PAGES_COPIED.fetch_add(1, Ordering::Relaxed);
                }
                memory::let_go(frame);
                copied
            }
            None => fresh(root, at, flags),
        };
        if !mapped {
            for b in (fill.start..at).step_by(PAGE as usize) {
                release(root, b);
            }
            return -ENOMEM;
        }
    }
    p.regions.push((fill.start, fill.start + fill.size, prot));
    fill.start as i64
}

fn mprotect(p: &mut Task, at: u64, len: u64, prot: u64) -> i64 {
    if prot & !7 != 0 || at % PAGE != 0 {
        return -EINVAL;
    }
    if prot & PROT_WRITE != 0 && prot & PROT_EXEC != 0 {
        return -EACCES; // W^X
    }
    if len == 0 {
        return 0;
    }
    let Some((start, end)) = span(at, len) else { return -ENOMEM };
    let root = sched::current_root();
    // All of it has to be the task's, as on Linux.
    for a in (start..end).step_by(PAGE as usize) {
        let stack = (STACK_LOWEST..STACK_TOP).contains(&a);
        if memory::page(root, a).is_none() && !in_regions(p, a) && !stack {
            return -ENOMEM;
        }
    }
    let flags = page_flags(prot);
    for a in (start..end).step_by(PAGE as usize) {
        match memory::page(root, a) {
            // A borrowed page asked to be writable becomes the task's own copy.
            Some((frame, old)) if old & BORROWED != 0 && prot & PROT_WRITE != 0 => {
                let Some(copy) = memory::alloc_frame() else { return -ENOMEM };
                unsafe { core::ptr::copy_nonoverlapping(memory::virt(frame), memory::virt(copy), PAGE as usize) };
                memory::remap(root, a, copy, flags);
                if old & memory::SHARED != 0 {
                    memory::let_go(frame); // a kept page of a file: this task holds it no more
                }
            }
            Some((frame, old)) => {
                memory::remap(root, a, frame, flags | (old & (BORROWED | memory::SHARED)));
            }
            // Not touched yet: it gets its page, with `prot`, when it is.
            None => {}
        }
    }
    set_prot(p, start, end, prot);
    0
}

fn munmap(p: &mut Task, at: u64, len: u64) -> i64 {
    let Some((start, end)) = span(at, len) else { return -EINVAL };
    let root = sched::current_root();
    for a in (start..end).step_by(PAGE as usize) {
        release(root, a);
    }
    forget(p, start, end);
    0
}

/// The program break: brk(0), or one it cannot have, says where it is.
fn brk(p: &mut Task, to: u64) -> i64 {
    if to < p.brk_start || to > p.brk_start + BRK_MAX {
        return p.brk as i64;
    }
    let root = sched::current_root();
    let (old_end, new_end) = (p.brk.div_ceil(PAGE) * PAGE, to.div_ceil(PAGE) * PAGE);
    if new_end > old_end {
        if (old_end..new_end).step_by(PAGE as usize).any(|a| memory::page(root, a).is_some()) {
            return p.brk as i64;
        }
        for a in (old_end..new_end).step_by(PAGE as usize) {
            if !fresh(root, a, USER | WRITABLE | NO_EXECUTE) {
                for b in (old_end..a).step_by(PAGE as usize) {
                    release(root, b);
                }
                return p.brk as i64;
            }
        }
    }
    for a in (new_end..old_end).step_by(PAGE as usize) {
        release(root, a);
    }
    p.brk = to;
    to as i64
}

/// The running task touched `address` (`error` as the CPU gave it): if it is a Linux task
/// touching the page below its stack, within 8 MiB, the stack grows to it and the task goes
/// on.
fn grow_stack(address: u64, error: u64) -> bool {
    if sched::current_personality() != Personality::Linux || error & 1 != 0 {
        return false;
    }
    let Some(p) = sched::linux_task() else { return false };
    if !(STACK_LOWEST..p.stack_low).contains(&address) {
        return false;
    }
    let root = sched::current_root();
    let page = address & !(PAGE - 1);
    for a in (page..p.stack_low).step_by(PAGE as usize) {
        if memory::page(root, a).is_none() && !fresh(root, a, USER | WRITABLE | NO_EXECUTE) {
            return false;
        }
    }
    p.stack_low = page;
    true
}
