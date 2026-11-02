//! The Linux personality (docs/nucleo.md, hito N4). A task that runs a program built for
//! Linux makes Linux's system calls: the same `syscall` instruction, Linux's x86_64
//! numbers and its registers, and the kernel answers them with its own means. Written from
//! what is published (the manual pages, the System V ABI for x86_64) and checked against
//! Linux itself, byte for byte (kernel/run.sh).
//!
//! What a static program's C library needs is here: memory (brk, mmap, munmap, mprotect),
//! its thread pointer (arch_prctl), standard input, output and error, the time, exit.
//! Signals are not delivered yet: handlers are accepted, never called. Any other call is
//! ENOSYS, told the first time each program asks for it.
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
//! Coming from Linux gives a program nothing a Hélix task does not have: its memory is
//! never writable and executable at once (W^X), and the law and the immune system see it
//! as any other task.

use alloc::collections::BTreeSet;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use helix_immune::Abi;
use helix_immune::syscalls::name as call_name;

use crate::arch::Global;
use crate::immune;
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, USER, USER_END, WRITABLE};
use crate::sched::{self, Personality};
use crate::storage::protocol::{Attributes, Request, SLOT_DATA, op};
use crate::storage::{self, NotSent, Pages};
use crate::syscall::{copy_from_user, copy_to_user, copy_user};
use crate::task::STACK_TOP;
use crate::trap::{TICKS, TrapFrame};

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

/// What a file descriptor of a Linux task is.
enum Fd {
    Stdin,
    Stdout,
    Stderr,
    /// A file or folder of the disk: the file server's handle, its path, and the inode and
    /// size the server gave when it was opened.
    Disk {
        handle: u64,
        path: Vec<u8>,
        directory: bool,
        inode: u64,
        size: u64,
    },
}

/// What a Linux task has besides what every task has.
pub struct Process {
    pub stdin: Vec<u8>,
    stdin_at: usize,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// The program break: where it starts (the page after the program) and where it is.
    brk_start: u64,
    brk: u64,
    /// What mmap gave out and has not been taken back (start, end), and where it goes next.
    regions: Vec<(u64, u64)>,
    mmap_next: u64,
    /// The lowest page of its stack mapped so far.
    stack_low: u64,
    /// Its file descriptors, by number; `None` is a closed one.
    fds: Vec<Option<Fd>>,
    /// The transfer slot of the file request it waits for (storage.rs).
    waiting: Option<u8>,
    used_disk: bool,
    /// The file mapping the server is filling for it (`map_file`).
    filling: Option<Fill>,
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

impl Process {
    pub fn new(stdin: Vec<u8>, program_end: u64, stack_low: u64) -> Self {
        let brk_start = program_end.div_ceil(PAGE) * PAGE;
        Process {
            stdin,
            stdin_at: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
            brk_start,
            brk: brk_start,
            regions: Vec::new(),
            mmap_next: MMAP_TOP,
            stack_low,
            fds: vec![Some(Fd::Stdin), Some(Fd::Stdout), Some(Fd::Stderr)],
            waiting: None,
            used_disk: false,
            filling: None,
        }
    }

    fn fd(&self, fd: u64) -> Option<&Fd> {
        self.fds.get(fd as usize)?.as_ref()
    }

    fn open(&self, fd: u64) -> bool {
        self.fd(fd).is_some()
    }

    /// The disk handle of `fd`, if it is a file or folder of the disk.
    fn disk(&self, fd: u64) -> Option<(u64, bool)> {
        match self.fd(fd)? {
            Fd::Disk { handle, directory, .. } => Some((*handle, *directory)),
            _ => None,
        }
    }

    /// Whether it ever opened something of the disk (its handles are closed when it ends).
    pub fn used_disk(&self) -> bool {
        self.used_disk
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
const IOCTL: u64 = 16;
const PREAD64: u64 = 17;
const READV: u64 = 19;
const WRITEV: u64 = 20;
const ACCESS: u64 = 21;
const SCHED_YIELD: u64 = 24;
const MADVISE: u64 = 28;
const NANOSLEEP: u64 = 35;
const GETPID: u64 = 39;
const EXIT: u64 = 60;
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
const SIGALTSTACK: u64 = 131;
const ARCH_PRCTL: u64 = 158;
const GETTID: u64 = 186;
const TIME: u64 = 201;
const GETDENTS64: u64 = 217;
const SET_TID_ADDRESS: u64 = 218;
const CLOCK_GETTIME: u64 = 228;
const CLOCK_GETRES: u64 = 229;
const CLOCK_NANOSLEEP: u64 = 230;
const EXIT_GROUP: u64 = 231;
const OPENAT: u64 = 257;
const NEWFSTATAT: u64 = 262;
const READLINKAT: u64 = 267;
const FACCESSAT: u64 = 269;
const SET_ROBUST_LIST: u64 = 273;
const PRLIMIT64: u64 = 302;
const GETRANDOM: u64 = 318;
const FACCESSAT2: u64 = 439;

/// Every call the personality answers (published with hito N4.3).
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
];

// Linux's error numbers, returned negated.
const ENOENT: i64 = 2;
const ESRCH: i64 = 3;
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
const ERANGE: i64 = 34;
const ENAMETOOLONG: i64 = 36;
const ENOSYS: i64 = 38;

/// The directory a path is taken from when it does not start with `/` and names no folder:
/// the task's own, `/`.
const AT_FDCWD: i32 = -100;
const AT_EMPTY_PATH: u64 = 0x1000;
const O_DIRECTORY: u64 = 0o200000;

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

fn not_here(program: &'static str, nr: u64) -> i64 {
    if unsafe { (*MISSING.get()).insert((program, nr)) }
        && u16::try_from(nr).is_ok_and(|n| call_name(Abi::X86_64, n).is_some())
    {
        kprintln!("HELIX-KERNEL: linux: `{program}` asked for {} ({nr}), not in Hélix yet: ENOSYS", name_of(nr));
    }
    -ENOSYS
}

/// A system call of the running Linux task. Interrupts are off (as for every call).
#[unsafe(link_section = ".text.warm")]
pub fn dispatch(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (id, name) = sched::current_task();
    let nr = f.rax;
    if sched::count_syscall() {
        immune::syscall(id, name, nr, Personality::Linux);
    }
    let Some(p) = sched::linux_process() else { return sched::exit_current(255) };
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    let result = match nr {
        // A call that may ask the file server: done, or the task waits for the answer (and
        // makes this same call again), or tries again later (every transfer slot is in use).
        READ | PREAD64 | READV | OPEN | OPENAT | CLOSE | STAT | LSTAT | NEWFSTATAT | FSTAT | ACCESS | FACCESSAT
        | FACCESSAT2 | READLINK | READLINKAT | GETDENTS64 | LSEEK | MMAP => match files(p, id, name, nr, f) {
            Step::Done(result) => result,
            Step::Wait => return sched::wait_for_answer(frame),
            Step::Retry => return sched::retry_later(frame),
        },
        WRITE => write(p, a, &[(b, c)]),
        WRITEV => match iovecs(b, c) {
            Ok(v) => write(p, a, &v),
            Err(e) => e,
        },
        POLL => poll(p, a, b),
        IOCTL => {
            if p.open(a) {
                -ENOTTY
            } else {
                -EBADF
            }
        }
        FCNTL => fcntl(p, a, b),
        MPROTECT => mprotect(p, a, b, c),
        MUNMAP => munmap(p, a, b),
        BRK => brk(p, a),
        MADVISE => 0,
        RT_SIGACTION => {
            // No signal is delivered yet: the handler is accepted, the old one was the default.
            if a == 0 || a > 64 || (b != 0 && (a == 9 || a == 19)) {
                -EINVAL
            } else if c != 0 && !copy_to_user(c, &[0; 32]) {
                -EFAULT
            } else {
                0
            }
        }
        RT_SIGPROCMASK => {
            if b != 0 && a > 2 {
                -EINVAL
            } else if c != 0 && !copy_to_user(c, &[0; 8]) {
                -EFAULT
            } else {
                0
            }
        }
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
        GETPID | GETTID | SET_TID_ADDRESS => id as i64,
        GETPPID => 0,
        GETUID | GETGID | GETEUID | GETEGID => UID as i64,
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
        CLOCK_GETTIME => clock(a, b, false),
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
        NANOSLEEP | CLOCK_NANOSLEEP => {
            let (request, absolute) = if nr == NANOSLEEP { (a, false) } else { (c, b & 1 != 0) };
            let mut ts = [0u8; 16];
            if !copy_from_user(request, &mut ts) {
                -EFAULT
            } else {
                let (s, n) =
                    (u64::from_le_bytes(ts[..8].try_into().unwrap()), u64::from_le_bytes(ts[8..].try_into().unwrap()));
                let mut ns = s.saturating_mul(1_000_000_000).saturating_add(n);
                if absolute {
                    ns = ns.saturating_sub(now_ns());
                }
                f.rax = 0;
                return sched::sleep_current(ns.div_ceil(NS_PER_TICK), frame);
            }
        }
        SCHED_YIELD => {
            f.rax = 0;
            return sched::yield_now(frame);
        }
        EXIT | EXIT_GROUP => return sched::exit_current(a & 0xff),
        _ => not_here(name, nr),
    };
    f.rax = result as u64;
    frame
}

/// The calls on files: standard input and output, or the disk's, through the file server.
#[inline(never)]
fn files(p: &mut Process, id: u64, name: &'static str, nr: u64, f: &TrapFrame) -> Step {
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    match nr {
        READ => read(p, id, a, &[(b, c)], None),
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
            None if p.open(a) => Step::Done(-ESPIPE),
            None => Step::Done(-EBADF),
        },
        MMAP => mmap(p, id, a, b, c, d, f.r8, f.r9),
        _ => Step::Done(-ENOSYS),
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

/// read, readv and pread64 (from `at`): standard input, or a file of the disk.
#[inline(never)]
fn read(p: &mut Process, id: u64, fd: u64, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    match p.fd(fd) {
        Some(Fd::Stdin) if at.is_none() => {}
        Some(Fd::Stdin) => return Step::Done(-ESPIPE),
        Some(Fd::Disk { handle, .. }) => return read_disk(p, id, *handle, buffers, at),
        _ => return Step::Done(-EBADF),
    }
    let mut total = 0;
    for &(at, len) in buffers {
        let n = (len as usize).min(p.stdin.len() - p.stdin_at);
        if !copy_to_user(at, &p.stdin[p.stdin_at..p.stdin_at + n]) {
            return Step::Done(if total > 0 { total } else { -EFAULT });
        }
        p.stdin_at += n;
        total += n as i64;
    }
    Step::Done(total)
}

fn write(p: &mut Process, fd: u64, buffers: &[(u64, u64)]) -> i64 {
    if !matches!(p.fd(fd), Some(Fd::Stdout | Fd::Stderr)) {
        return -EBADF;
    }
    let out = if fd == 1 { &mut p.stdout } else { &mut p.stderr };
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
fn path(at: u64) -> Result<Vec<u8>, i64> {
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

/// A step of a call that asks the file server.
enum Step {
    Done(i64),
    Wait,
    Retry,
}

/// The file server's answer to this very call, if the task asked it before and the answer
/// has come; otherwise the request goes now, and the task waits. Gives (result, slot): the
/// caller frees the slot.
fn ask(p: &mut Process, id: u64, request: Request, path: Option<&[u8]>) -> Result<(i64, u8), Step> {
    if let Some(slot) = p.waiting {
        return match storage::collect(slot) {
            Some(result) => {
                p.waiting = None;
                Ok((result, slot))
            }
            None => Err(Step::Wait),
        };
    }
    p.used_disk = true;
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
fn absolute(p: &Process, dirfd: u64, name: &[u8]) -> Result<(Vec<u8>, bool), i64> {
    if name.is_empty() {
        return Err(-ENOENT);
    }
    let mut full: Vec<u8> = Vec::with_capacity(name.len() + 8);
    if name[0] != b'/' && dirfd as i32 != AT_FDCWD {
        match p.fd(dirfd) {
            Some(Fd::Disk { path, directory: true, .. }) => full.extend_from_slice(path),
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
fn open(p: &mut Process, id: u64, program: &'static str, dirfd: u64, at: u64, flags: u64) -> Step {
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
    if writes {
        return Step::Done(-EROFS); // the disk is read-only (helixfs, version 0)
    }
    let Some(fd) = (0..1024).find(|&n| !p.open(n)) else { return Step::Done(-EMFILE) };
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
    let entry = Some(Fd::Disk {
        handle: handle as u64,
        path: disk_path.to_vec(),
        directory: attributes.is_directory(),
        inode: attributes.inode,
        size: attributes.size,
    });
    if fd as usize >= p.fds.len() {
        p.fds.resize_with(fd as usize + 1, || None);
    }
    p.fds[fd as usize] = entry;
    Step::Done(fd as i64)
}

#[inline(never)]
fn close(p: &mut Process, id: u64, fd: u64) -> Step {
    let handle = match p.fd(fd) {
        None => return Step::Done(-EBADF),
        Some(Fd::Disk { handle, .. }) => *handle,
        Some(_) => {
            p.fds[fd as usize] = None;
            return Step::Done(0);
        }
    };
    let (result, slot) = match ask(p, id, request(op::CLOSE, handle, 0, 0), None) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    storage::free(slot);
    p.fds[fd as usize] = None;
    Step::Done(if result < 0 { errno(result) } else { 0 })
}

#[inline(never)]
fn read_disk(p: &mut Process, id: u64, handle: u64, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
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
fn seek(p: &mut Process, id: u64, handle: u64, offset: u64, whence: u64) -> Step {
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
fn entries(p: &mut Process, id: u64, fd: u64, at: u64, count: u64) -> Step {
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
fn look_up(p: &mut Process, id: u64, dirfd: u64, at: u64) -> Result<Attributes, Step> {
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
fn stat_path(p: &mut Process, id: u64, dirfd: u64, at: u64, out: u64) -> Step {
    match look_up(p, id, dirfd, at) {
        Ok(a) => Step::Done(if copy_to_user(out, &stat_of(&a)) { 0 } else { -EFAULT }),
        Err(step) => step,
    }
}

/// Standard input, output and error look like pipes, as they are on Linux when a program's
/// output is taken; a file of the disk is what the server says.
#[inline(never)]
fn fstat(p: &mut Process, id: u64, fd: u64, at: u64) -> Step {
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
    if !p.open(fd) {
        return Step::Done(-EBADF);
    }
    let mut st = [0u8; 144];
    st[8..16].copy_from_slice(&(fd + 1).to_le_bytes()); // st_ino
    st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
    st[24..28].copy_from_slice(&0o010600u32.to_le_bytes()); // st_mode: a pipe, rw-------
    st[28..32].copy_from_slice(&(UID as u32).to_le_bytes());
    st[32..36].copy_from_slice(&(UID as u32).to_le_bytes());
    st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
    Step::Done(if copy_to_user(at, &st) { 0 } else { -EFAULT })
}

/// access and faccessat: whether the task may read (4), write (2) or run (1) the path, by
/// its owner's bits (every Linux task is its owner, 1000). Nothing on the disk can be
/// written.
#[inline(never)]
fn access(p: &mut Process, id: u64, dirfd: u64, at: u64, mode: u64) -> Step {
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
fn readlink(p: &mut Process, id: u64, dirfd: u64, at: u64) -> Step {
    match look_up(p, id, dirfd, at) {
        Ok(_) => Step::Done(-EINVAL),
        Err(step) => step,
    }
}

fn poll(p: &Process, at: u64, count: u64) -> i64 {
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
        let revents: u16 = if fd < 0 {
            0
        } else if !p.open(fd as u64) {
            0x20 // POLLNVAL
        } else if fd == 0 {
            events & 1 // POLLIN: what is left, or its end, is always there
        } else if p.disk(fd as u64).is_some() {
            events & 5 // a file is always ready, as on Linux
        } else {
            events & 4 // POLLOUT
        };
        pfd[6..8].copy_from_slice(&revents.to_le_bytes());
        if !copy_to_user(at + i * 8, &pfd) {
            return -EFAULT;
        }
        ready += (revents != 0) as i64;
    }
    ready
}

fn fcntl(p: &Process, fd: u64, cmd: u64) -> i64 {
    if !p.open(fd) {
        return -EBADF;
    }
    match cmd {
        1 | 2 | 4 => 0, // F_GETFD, F_SETFD, F_SETFL
        // F_GETFL: O_RDONLY for standard input, O_WRONLY for output and error, and
        // O_RDONLY | O_LARGEFILE for a file of the disk.
        3 => match p.fd(fd) {
            Some(Fd::Stdin) => 0,
            Some(Fd::Disk { .. }) => 0o100000,
            _ => 1,
        },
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

fn in_regions(p: &Process, at: u64) -> bool {
    p.regions.iter().any(|&(start, end)| (start..end).contains(&at))
}

/// Takes [start, end) out of the regions mmap gave.
fn forget(p: &mut Process, start: u64, end: u64) {
    let mut kept = Vec::with_capacity(p.regions.len() + 1);
    for &(s, e) in &p.regions {
        if e <= start || s >= end {
            kept.push((s, e));
            continue;
        }
        if s < start {
            kept.push((s, start));
        }
        if e > end {
            kept.push((end, e));
        }
    }
    p.regions = kept;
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
fn mmap(p: &mut Process, id: u64, hint: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> Step {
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
    Step::Done(fill_fresh(p, start, len, prot, 0))
}

/// Where a mapping of `len` bytes goes, as `flags` say: at `hint` (fixed; what was there goes),
/// or the next place down that nothing has (a fixed mapping may have taken some).
fn place(p: &mut Process, hint: u64, len: u64, flags: u64) -> Result<u64, i64> {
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

/// Fresh zeroed pages for [start, start + len), with `prot` (none for PROT_NONE) and `extra`
/// flags; the region is the task's from now on. Gives `start`, or ENOMEM.
fn fill_fresh(p: &mut Process, start: u64, len: u64, prot: u64, extra: u64) -> i64 {
    let root = sched::current_root();
    let end = start + len.div_ceil(PAGE) * PAGE;
    if prot != 0 {
        for a in (start..end).step_by(PAGE as usize) {
            if !fresh(root, a, page_flags(prot) | extra) {
                for b in (start..a).step_by(PAGE as usize) {
                    release(root, b);
                }
                return -ENOMEM;
            }
        }
    }
    p.regions.push((start, end));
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
fn map_file(p: &mut Process, id: u64, hint: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> Step {
    let (handle, inode, file_size) = match p.fd(fd) {
        Some(Fd::Disk { handle, directory: false, inode, size, .. }) => (*handle, *inode, *size),
        Some(Fd::Disk { .. }) => return Step::Done(-ENODEV),
        Some(_) => return Step::Done(-ENODEV), // standard input, output and error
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
                return Step::Done(fill_fresh(p, start, len, 0, 0));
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
        Pages::Missing { first, count } => {
            p.used_disk = true;
            match storage::fill(id, handle, inode, first, count) {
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
            }
        }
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
fn map_kept(p: &mut Process, fill: Fill, prot: u64, inode: u64, first: u64, in_file: u64) -> i64 {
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
    p.regions.push((fill.start, fill.start + fill.size));
    fill.start as i64
}

fn mprotect(p: &mut Process, at: u64, len: u64, prot: u64) -> i64 {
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
            None if prot != 0 => {
                if !fresh(root, a, flags) {
                    return -ENOMEM;
                }
            }
            None => {}
        }
    }
    0
}

fn munmap(p: &mut Process, at: u64, len: u64) -> i64 {
    let Some((start, end)) = span(at, len) else { return -EINVAL };
    let root = sched::current_root();
    for a in (start..end).step_by(PAGE as usize) {
        release(root, a);
    }
    forget(p, start, end);
    0
}

/// The program break: brk(0), or one it cannot have, says where it is.
fn brk(p: &mut Process, to: u64) -> i64 {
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

/// A page fault of the running task at `address` (`error` as the CPU gave it): if it is a
/// Linux task touching the page below its stack, within 8 MiB, the stack grows to it and
/// the task goes on.
pub fn grow_stack(address: u64, error: u64) -> bool {
    if sched::current_personality() != Personality::Linux || error & 1 != 0 {
        return false;
    }
    let Some(p) = sched::linux_process() else { return false };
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
