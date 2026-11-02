//! The Linux personality (docs/nucleo.md, hito N4). A task that runs a program built for
//! Linux makes Linux's system calls: the same `syscall` instruction, Linux's x86_64
//! numbers and its registers, and the kernel answers them with its own means. Written from
//! what is published (the manual pages, the System V ABI for x86_64) and checked against
//! Linux itself, byte for byte (kernel/run.sh).
//!
//! What a static program's C library needs is here: memory (brk, mmap, munmap, mprotect),
//! its thread pointer (arch_prctl), standard input, output and error, the time, exit.
//! There is no file system yet (N5): opening any file is ENOENT, unless the law forbids it,
//! which is EACCES. Signals are not delivered yet: handlers are accepted, never called.
//! Any other call is ENOSYS, told the first time each program asks for it.
//!
//! Coming from Linux gives a program nothing a Hélix task does not have: its memory is
//! never writable and executable at once (W^X), and the law and the immune system see it
//! as any other task.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use helix_immune::Abi;
use helix_immune::syscalls::name as call_name;

use crate::arch::Global;
use crate::immune;
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, USER, USER_END, WRITABLE};
use crate::sched::{self, Personality};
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
    /// Standard input, output and error, closed.
    closed: [bool; 3],
}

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
            closed: [false; 3],
        }
    }

    fn open(&self, fd: u64) -> bool {
        fd < 3 && !self.closed[fd as usize]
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
const EBADF: i64 = 9;
const ENOMEM: i64 = 12;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EEXIST: i64 = 17;
const ENODEV: i64 = 19;
const EINVAL: i64 = 22;
const ENOTTY: i64 = 25;
const ESPIPE: i64 = 29;
const ERANGE: i64 = 34;
const ENAMETOOLONG: i64 = 36;
const ENOSYS: i64 = 38;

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
        READ => read(p, a, &[(b, c)]),
        WRITE => write(p, a, &[(b, c)]),
        READV => match iovecs(b, c) {
            Ok(v) => read(p, a, &v),
            Err(e) => e,
        },
        WRITEV => match iovecs(b, c) {
            Ok(v) => write(p, a, &v),
            Err(e) => e,
        },
        OPEN => open(id, name, a, b),
        OPENAT => open(id, name, b, c),
        CLOSE => {
            if p.open(a) {
                p.closed[a as usize] = true;
                0
            } else {
                -EBADF
            }
        }
        STAT | LSTAT | ACCESS | READLINK => path_absent(a),
        FACCESSAT | FACCESSAT2 | READLINKAT => path_absent(b),
        FSTAT => fstat(p, a, b),
        NEWFSTATAT => match path(b) {
            Ok(path) if path.is_empty() && d & 0x1000 != 0 => fstat(p, a, c), // AT_EMPTY_PATH
            Ok(_) => -ENOENT,
            Err(e) => e,
        },
        POLL => poll(p, a, b),
        LSEEK => {
            if p.open(a) {
                -ESPIPE
            } else {
                -EBADF
            }
        }
        IOCTL => {
            if p.open(a) {
                -ENOTTY
            } else {
                -EBADF
            }
        }
        FCNTL => fcntl(p, a, b),
        MMAP => mmap(p, a, b, c, d, f.r8),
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

fn read(p: &mut Process, fd: u64, buffers: &[(u64, u64)]) -> i64 {
    if fd != 0 || !p.open(0) {
        return -EBADF;
    }
    let mut total = 0;
    for &(at, len) in buffers {
        let n = (len as usize).min(p.stdin.len() - p.stdin_at);
        if !copy_to_user(at, &p.stdin[p.stdin_at..p.stdin_at + n]) {
            return if total > 0 { total } else { -EFAULT };
        }
        p.stdin_at += n;
        total += n as i64;
    }
    total
}

fn write(p: &mut Process, fd: u64, buffers: &[(u64, u64)]) -> i64 {
    if !(fd == 1 || fd == 2) || !p.open(fd) {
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

/// There are no files yet: anything named is not there.
fn path_absent(at: u64) -> i64 {
    match path(at) {
        Ok(_) => -ENOENT,
        Err(e) => e,
    }
}

/// open and openat: the law first (it reads it as reading or writing that path, from `/`,
/// where every Linux task is), then there is nothing to open.
fn open(id: u64, program: &'static str, at: u64, flags: u64) -> i64 {
    let name = match path(at) {
        Ok(name) => name,
        Err(e) => return e,
    };
    let mut full = Vec::with_capacity(name.len() + 1);
    if name.first() != Some(&b'/') {
        full.push(b'/');
    }
    full.extend_from_slice(&name);
    // Writing: opened to write, or to create or empty it.
    let writes = flags & 3 != 0 || flags & (0x40 | 0x200) != 0;
    if let Ok(path) = core::str::from_utf8(&full)
        && !immune::law_allows_file(id, program, path, writes)
    {
        return -EACCES;
    }
    -ENOENT
}

/// Standard input, output and error look like pipes, as they are on Linux when a program's
/// output is taken.
fn fstat(p: &Process, fd: u64, at: u64) -> i64 {
    if !p.open(fd) {
        return -EBADF;
    }
    let mut st = [0u8; 144];
    st[8..16].copy_from_slice(&(fd + 1).to_le_bytes()); // st_ino
    st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
    st[24..28].copy_from_slice(&0o010600u32.to_le_bytes()); // st_mode: a pipe, rw-------
    st[28..32].copy_from_slice(&(UID as u32).to_le_bytes());
    st[32..36].copy_from_slice(&(UID as u32).to_le_bytes());
    st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
    if copy_to_user(at, &st) { 0 } else { -EFAULT }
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
        3 => {
            if fd == 0 {
                0
            } else {
                1
            }
        } // F_GETFL: O_RDONLY, O_WRONLY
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
    if let Some((frame, borrowed)) = memory::unmap_page(root, at)
        && !borrowed
    {
        memory::free_frame(frame);
    }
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

fn mmap(p: &mut Process, hint: u64, len: u64, prot: u64, flags: u64, fd: u64) -> i64 {
    const SHARED: u64 = 1;
    const PRIVATE: u64 = 2;
    const FIXED: u64 = 0x10;
    const ANONYMOUS: u64 = 0x20;
    const FIXED_NOREPLACE: u64 = 0x10_0000;
    if prot & !7 != 0 || flags & (SHARED | PRIVATE) == 0 || len == 0 {
        return -EINVAL;
    }
    if flags & ANONYMOUS == 0 {
        return if p.open(fd) { -ENODEV } else { -EBADF }; // there are no files to map
    }
    if prot & PROT_WRITE != 0 && prot & PROT_EXEC != 0 {
        return -EACCES; // W^X
    }
    let Some(size) = len.checked_add(PAGE - 1).map(|l| l & !(PAGE - 1)) else { return -ENOMEM };
    let root = sched::current_root();
    let start = if flags & (FIXED | FIXED_NOREPLACE) != 0 {
        let Some((start, end)) = span(hint, size) else { return -EINVAL };
        if end > STACK_GUARD && start < STACK_TOP {
            return -ENOMEM; // the stack's place
        }
        let taken = (start..end).step_by(PAGE as usize).any(|a| memory::page(root, a).is_some() || in_regions(p, a));
        if taken && flags & FIXED_NOREPLACE != 0 {
            return -EEXIST;
        }
        for a in (start..end).step_by(PAGE as usize) {
            release(root, a);
        }
        forget(p, start, end);
        start
    } else {
        // The next place down that nothing has (a fixed mapping may have taken some).
        loop {
            let Some(start) = p.mmap_next.checked_sub(size) else { return -ENOMEM };
            if start < p.brk_start + BRK_MAX {
                return -ENOMEM;
            }
            p.mmap_next = start;
            if !(start..start + size)
                .step_by(PAGE as usize)
                .any(|a| memory::page(root, a).is_some() || in_regions(p, a))
            {
                break start;
            }
        }
    };
    let end = start + size;
    if prot != 0 {
        for a in (start..end).step_by(PAGE as usize) {
            if !fresh(root, a, page_flags(prot)) {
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
            }
            Some((frame, old)) => {
                memory::remap(root, a, frame, flags | (old & BORROWED));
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
