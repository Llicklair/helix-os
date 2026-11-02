//! The modes of hito N9 (docs/nucleo.md): what Wine asks of Linux, with Rust's standard
//! library on musl, and raw system calls where it has nothing. `shared`, `altstack`, `gs`,
//! `unixpath` and `spawn` say one line per test, with no process numbers, addresses or times,
//! so that Hélix and Linux say the same; the others are for Hélix's boot test.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use super::{cycles, helix_restorer, syscall, yes};

const MMAP: u64 = 9;
const MUNMAP: u64 = 11;
const RT_SIGACTION: u64 = 13;
const PREAD64: u64 = 17;
const NANOSLEEP: u64 = 35;
const GETPID: u64 = 39;
const FORK: u64 = 57;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const FCNTL: u64 = 72;
const READLINK: u64 = 89;
const SIGALTSTACK: u64 = 131;
const ARCH_PRCTL: u64 = 158;
const ARCH_SET_GS: u64 = 0x1001;
const ARCH_GET_GS: u64 = 0x1004;
const F_SETLK: u64 = 6;
const F_WRLCK: i16 = 1;
const F_UNLCK: i16 = 2;
const PROT_RW: u64 = 1 | 2;
const PROT_RWX: u64 = 1 | 2 | 4;
const MAP_SHARED: u64 = 1;
const MAP_PRIVATE_ANONYMOUS: u64 = 0x22;
const SA_SIGINFO: u64 = 4;
const SA_ONSTACK: u64 = 0x0800_0000;
const SA_RESTORER: u64 = 0x0400_0000;
const SS_ONSTACK: i32 = 1;
const SIGUSR1: u64 = 10;
const SIGSEGV: u64 = 11;
const EAGAIN: i64 = -11;
const EACCES: i64 = -13;

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

fn fork() -> i64 {
    sys(FORK, 0, 0, 0)
}

fn exit(code: u64) -> ! {
    sys(EXIT, code, 0, 0);
    unreachable!()
}

/// Waits for child `pid`: its exit code (or 256 and more if something else ended it).
fn wait(pid: i64) -> i32 {
    let mut status = 0i32;
    sys(WAIT4, pid as u64, &mut status as *mut i32 as u64, 0);
    if status & 0x7f == 0 { (status >> 8) & 0xff } else { 256 + (status & 0x7f) }
}

/// One test's line, and the count of those that went wrong.
struct Lines(&'static str, u32);

impl Lines {
    fn say(&mut self, ok: bool, what: std::fmt::Arguments) {
        println!("{}: {what} ({})", self.0, yes(ok));
        self.1 += !ok as u32;
    }

    fn end(self) -> ! {
        std::process::exit(if self.1 == 0 { 0 } else { 1 })
    }
}

/// A whole-file lock of `fd` (F_SETLK): `kind` is F_WRLCK, or F_UNLCK to let it go.
fn lock(fd: i32, kind: i16) -> i64 {
    let mut flock = [0u8; 32];
    flock[..2].copy_from_slice(&kind.to_le_bytes()); // l_type; l_whence SEEK_SET, from 0, all of it
    sys(FCNTL, fd as u64, F_SETLK, flock.as_ptr() as u64)
}

fn map_shared(fd: i32) -> *mut u8 {
    unsafe { syscall(MMAP, 0, 4096, PROT_RW, MAP_SHARED, fd as u64, 0) as *mut u8 }
}

/// Two processes map the same file of /tmp with MAP_SHARED: what one writes in its map the
/// other sees in its own, and with read. And a write lock (F_SETLK): another process that asks
/// for it gets EAGAIN, and gets it once it is let go.
pub fn shared() -> ! {
    let mut l = Lines("shared", 0);
    let path = "/tmp/compartido";
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).expect("open");
    file.set_len(4096).expect("ftruncate");
    let fd = file.as_raw_fd();
    let map = map_shared(fd);
    let mapped = (map as i64) > 0;
    l.say(mapped, format_args!("a file of /tmp, 4096 bytes, mapped with MAP_SHARED"));
    if !mapped {
        l.end();
    }
    let from_parent = b"del padre";
    unsafe { std::ptr::copy_nonoverlapping(from_parent.as_ptr(), map.add(2048), from_parent.len()) };
    let locked = lock(fd, F_WRLCK);
    // A pipe each way: the child says it asked for the lock, the parent says it let it go.
    let (mut to_parent, mut to_child) = ([0i32; 2], [0i32; 2]);
    sys(22, to_parent.as_mut_ptr() as u64, 0, 0);
    sys(22, to_child.as_mut_ptr() as u64, 0, 0);
    let child = fork();
    if child == 0 {
        let mut code = 0;
        let own = std::fs::OpenOptions::new().read(true).write(true).open(path).expect("open");
        let theirs = map_shared(own.as_raw_fd());
        if (theirs as i64) <= 0 {
            exit(64);
        }
        let seen = unsafe { std::slice::from_raw_parts(theirs.add(2048), from_parent.len()) };
        if seen != from_parent {
            code |= 1;
        }
        let from_child = b"hola desde el hijo";
        unsafe { std::ptr::copy_nonoverlapping(from_child.as_ptr(), theirs, from_child.len()) };
        if lock(own.as_raw_fd(), F_WRLCK) != EAGAIN {
            code |= 2;
        }
        let mut byte = [0u8];
        sys(1, to_parent[1] as u64, byte.as_ptr() as u64, 1);
        sys(0, to_child[0] as u64, byte.as_mut_ptr() as u64, 1);
        if lock(own.as_raw_fd(), F_WRLCK) != 0 {
            code |= 4;
        }
        exit(code);
    }
    let mut byte = [0u8];
    sys(0, to_parent[0] as u64, byte.as_mut_ptr() as u64, 1);
    let unlocked = lock(fd, F_UNLCK);
    sys(1, to_child[1] as u64, byte.as_ptr() as u64, 1);
    let code = wait(child);
    let expected = b"hola desde el hijo";
    let in_map = unsafe { std::slice::from_raw_parts(map, expected.len()) } == expected;
    let mut read = vec![0u8; expected.len()];
    let n = sys(PREAD64, fd as u64, read.as_mut_ptr() as u64, read.len() as u64);
    l.say(
        code & 1 == 0 && code < 64,
        format_args!("what the parent wrote in its map before, the child saw in its own"),
    );
    l.say(in_map, format_args!("what the child wrote in its map, the parent saw in its own"));
    l.say(n == expected.len() as i64 && read == expected, format_args!("and read it with read"));
    l.say(
        locked == 0 && code & 2 == 0,
        format_args!("a write lock (F_SETLK): the other process that asked for it got EAGAIN"),
    );
    l.say(unlocked == 0 && code & 4 == 0, format_args!("let go, the other process took it"));
    sys(MUNMAP, map as u64, 4096, 0);
    drop(file);
    l.say(std::fs::remove_file(path).is_ok(), format_args!("the file removed"));
    l.end()
}

/// The alternate stack the SIGSEGV handler runs on, and what the handler saw.
static mut ALT: [u8; 65536] = [0; 65536];
static RESUME: AtomicU64 = AtomicU64::new(0);
static ON_ALT: AtomicBool = AtomicBool::new(false);
static SAID_ONSTACK: AtomicBool = AtomicBool::new(false);
static UC_STACK: AtomicBool = AtomicBool::new(false);
static FAULTS: AtomicU64 = AtomicU64::new(0);

fn alt_range() -> (u64, u64) {
    let at = &raw const ALT as u64;
    (at, at + 65536)
}

/// The SIGSEGV handler: where it runs, what sigaltstack says there, and the ucontext's
/// uc_stack; then it moves rip past the instruction that failed.
extern "C" fn on_segv(_sig: i32, _info: *const u8, context: *mut u8) {
    let here = 0u8;
    let sp = &here as *const u8 as u64;
    let (low, high) = alt_range();
    ON_ALT.store((low..high).contains(&sp), Ordering::SeqCst);
    let mut old = [0u8; 24];
    sys(SIGALTSTACK, 0, old.as_mut_ptr() as u64, 0);
    SAID_ONSTACK.store(i32::from_le_bytes(old[8..12].try_into().unwrap()) & SS_ONSTACK != 0, Ordering::SeqCst);
    unsafe {
        // uc_stack is at 16 (ss_sp, ss_flags, ss_size); rip, in uc_mcontext (at 40), is the 17th.
        let ss_sp = *(context.add(16) as *const u64);
        let ss_size = *(context.add(32) as *const u64);
        UC_STACK.store(ss_sp == low && ss_size == 65536, Ordering::SeqCst);
        *(context.add(40 + 16 * 8) as *mut u64) = RESUME.load(Ordering::SeqCst);
    }
    FAULTS.fetch_add(1, Ordering::SeqCst);
}

/// A SIGSEGV taken on the alternate stack (sigaltstack, SA_ONSTACK): the handler checks it runs
/// there, and moves the ucontext's rip past the instruction that failed; the program goes on.
pub fn altstack() -> ! {
    let mut l = Lines("altstack", 0);
    let (low, _) = alt_range();
    let mut stack = [0u8; 24];
    stack[..8].copy_from_slice(&low.to_le_bytes());
    stack[16..].copy_from_slice(&65536u64.to_le_bytes());
    let set = sys(SIGALTSTACK, stack.as_ptr() as u64, 0, 0);
    let action =
        [on_segv as *const () as u64, SA_SIGINFO | SA_ONSTACK | SA_RESTORER, helix_restorer as *const () as u64, 0];
    let handled = unsafe { syscall(RT_SIGACTION, SIGSEGV, action.as_ptr() as u64, 0, 8, 0, 0) };
    l.say(
        set == 0 && handled == 0,
        format_args!("an alternate stack of 64 KiB, and a SIGSEGV handler with SA_ONSTACK"),
    );
    unsafe {
        std::arch::asm!(
            "lea {r}, [rip + 2f]",
            "mov [{resume}], {r}",
            "mov byte ptr [{bad}], 1",
            "2:",
            r = out(reg) _,
            resume = in(reg) RESUME.as_ptr(),
            bad = in(reg) 8u64,
        );
    }
    l.say(
        ON_ALT.load(Ordering::SeqCst),
        format_args!("a write to address 8: the SIGSEGV handler ran on the alternate stack"),
    );
    l.say(
        SAID_ONSTACK.load(Ordering::SeqCst) && UC_STACK.load(Ordering::SeqCst),
        format_args!("in the handler, sigaltstack said SS_ONSTACK, and the ucontext's uc_stack was that stack"),
    );
    l.say(
        FAULTS.load(Ordering::SeqCst) == 1,
        format_args!("the handler moved rip past the instruction that failed, and the program went on"),
    );
    let mut now = [0u8; 24];
    sys(SIGALTSTACK, 0, now.as_mut_ptr() as u64, 0);
    let flags = i32::from_le_bytes(now[8..12].try_into().unwrap());
    l.say(flags == 0, format_args!("after it, sigaltstack said the stack is not in use"));
    l.end()
}

/// ARCH_SET_GS in two threads, each to its own: each reads its own value at %gs:0, and its own
/// base with ARCH_GET_GS, after the other has set its own.
pub fn gs() -> ! {
    let mut l = Lines("gs", 0);
    let barrier = Arc::new(Barrier::new(2));
    let threads: Vec<_> = (0..2u64)
        .map(|i| {
            let barrier = barrier.clone();
            thread::spawn(move || {
                let mine: &'static u64 = Box::leak(Box::new(0x4845_4c49_5800 + i));
                let base = mine as *const u64 as u64;
                let set = sys(ARCH_PRCTL, ARCH_SET_GS, base, 0);
                barrier.wait();
                let pause = [0u64, 5_000_000];
                sys(NANOSLEEP, pause.as_ptr() as u64, 0, 0);
                barrier.wait();
                let value: u64;
                unsafe { std::arch::asm!("mov {v}, gs:[0]", v = out(reg) value, options(nostack, readonly)) };
                let mut got = 0u64;
                let asked = sys(ARCH_PRCTL, ARCH_GET_GS, &mut got as *mut u64 as u64, 0);
                (set == 0 && value == *mine, asked == 0 && got == base)
            })
        })
        .collect();
    let seen: Vec<(bool, bool)> = threads.into_iter().map(|t| t.join().unwrap_or((false, false))).collect();
    l.say(
        seen.iter().all(|s| s.0),
        format_args!("two threads set GS with ARCH_SET_GS, each to its own; each read its own value at %gs:0"),
    );
    l.say(seen.iter().all(|s| s.1), format_args!("ARCH_GET_GS gave each thread its own base"));
    l.end()
}

/// A server AF_UNIX with a name in /tmp serves 3 clients; a second bind of that name is
/// EADDRINUSE, and with the name removed, connect is ENOENT.
pub fn unixpath() -> ! {
    let mut l = Lines("unixpath", 0);
    let path = "/tmp/servidor";
    let listener = UnixListener::bind(path).expect("bind");
    let children: Vec<i64> = (0..3)
        .map(|k| {
            let child = fork();
            if child == 0 {
                let ok = UnixStream::connect(path).ok().is_some_and(|mut s| {
                    let said = format!("hola {k}");
                    let mut back = vec![0u8; said.len()];
                    s.write_all(said.as_bytes()).is_ok() && s.read_exact(&mut back).is_ok() && back == said.as_bytes()
                });
                exit(if ok { 0 } else { 1 });
            }
            child
        })
        .collect();
    for _ in 0..3 {
        if let Ok((mut s, _)) = listener.accept() {
            let mut buf = [0u8; 16];
            let n = s.read(&mut buf).unwrap_or(0);
            s.write_all(&buf[..n]).ok();
        }
    }
    let served = children.iter().filter(|&&c| wait(c) == 0).count();
    l.say(served == 3, format_args!("a server with a name in /tmp accepted 3 clients, and echoed each ({served})"));
    let local = listener.local_addr().ok();
    let named = local.as_ref().and_then(|a| a.as_pathname()).map(|p| p.to_path_buf());
    l.say(named.as_deref() == Some(std::path::Path::new(path)), format_args!("getsockname gave the path back"));
    let socket = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket());
    l.say(socket, format_args!("in the folder, the name is a socket"));
    let again = UnixListener::bind(path);
    l.say(
        again.as_ref().err().map(|e| e.kind()) == Some(std::io::ErrorKind::AddrInUse),
        format_args!("a second bind of the same path: EADDRINUSE"),
    );
    let removed = std::fs::remove_file(path).is_ok();
    let gone = UnixStream::connect(path);
    l.say(
        removed && gone.as_ref().err().map(|e| e.kind()) == Some(std::io::ErrorKind::NotFound),
        format_args!("with the name removed, connect: ENOENT"),
    );
    l.end()
}

/// std::process::Command (posix_spawn, with CLONE_VFORK in musl) runs /usr/bin/linux-check
/// with arguments, and takes its output and its exit code.
pub fn spawn() -> ! {
    let mut l = Lines("spawn", 0);
    let out = Command::new("/usr/bin/linux-check").args(["uno", "dos"]).output();
    match out {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            let first = text.lines().next().unwrap_or("");
            let code = out.status.code().unwrap_or(-1);
            l.say(
                code == 3 && text.lines().count() == 7 && out.stderr.is_empty(),
                format_args!(
                    "/usr/bin/linux-check uno dos: exit {code}, {} lines out, the first `{first}`",
                    text.lines().count()
                ),
            );
        }
        Err(e) => l.say(false, format_args!("/usr/bin/linux-check uno dos: {:?}", e.kind())),
    }
    let status = Command::new("/usr/bin/linux-check").arg("nada").stdout(std::process::Stdio::null()).status();
    l.say(
        status.as_ref().ok().and_then(|s| s.code()) == Some(3),
        format_args!("again, its output to /dev/null: exit {:?}", status.ok().and_then(|s| s.code())),
    );
    let missing = Command::new("/usr/bin/no-such-program").status();
    l.say(
        missing.as_ref().err().map(|e| e.kind()) == Some(std::io::ErrorKind::NotFound),
        format_args!("a program that is not there: ENOENT, back from the child"),
    );
    l.end()
}

/// readlink("/proc/self/exe"): the program's own path.
pub fn procexe() -> ! {
    let mut buf = [0u8; 256];
    let n = sys(READLINK, c"/proc/self/exe".as_ptr() as u64, buf.as_mut_ptr() as u64, buf.len() as u64);
    let path = if n > 0 { String::from_utf8_lossy(&buf[..n as usize]).into_owned() } else { format!("error {n}") };
    println!("procexe: {path}");
    std::process::exit(if path.starts_with("/usr/bin/linux-check") { 0 } else { 1 })
}

/// A page asked for writable and executable at once: code written there, run, written again
/// and run again. Without leave to alternate (hito N9) the kernel says EACCES, as N4.
pub fn wxflip() -> ! {
    let page = unsafe { syscall(MMAP, 0, 4096, PROT_RWX, MAP_PRIVATE_ANONYMOUS, u64::MAX, 0) };
    if page == EACCES {
        println!("wxflip: mmap writable and executable: EACCES");
        std::process::exit(2)
    }
    if page < 0 {
        println!("wxflip: mmap writable and executable: {page}");
        std::process::exit(3)
    }
    let code = page as *mut u8;
    let run = |value: u8| -> u32 {
        let body = [0xb8, value, 0, 0, 0, 0xc3]; // mov eax, value; ret
        unsafe { std::ptr::copy_nonoverlapping(body.as_ptr(), code, body.len()) };
        let call: extern "C" fn() -> u32 = unsafe { std::mem::transmute(code) };
        call()
    };
    let first = run(1);
    let second = run(2);
    println!("wxflip: wrote code, ran it ({first}), wrote it again, ran it again ({second})");
    std::process::exit(if first == 1 && second == 2 { 0 } else { 1 })
}

/// `n` times: a file in /tmp made, 64 KiB written, read back and removed (hito N9.4).
pub fn churn(n: u32) -> ! {
    let path = "/tmp/vaiven";
    let data: Vec<u8> = (0..65536u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let mut same = 0;
    for _ in 0..n {
        let ok = std::fs::write(path, &data).is_ok()
            && std::fs::read(path).is_ok_and(|back| back == data)
            && std::fs::remove_file(path).is_ok();
        same += ok as u32;
    }
    println!("churn: {same} of {n} times, 64 KiB written, read back the same, and removed");
    std::process::exit(if same == n { 0 } else { 1 })
}

static SIGNALS: AtomicU64 = AtomicU64::new(0);

extern "C" fn on_usr1(_sig: i32) {
    SIGNALS.fetch_add(1, Ordering::Relaxed);
}

/// Hito N9.5: a file of 1 MiB in /tmp made, written, read and removed (the average of 100,
/// after 10); and a signal to itself with its handler, there and back (of 10 000).
pub fn measure() -> ! {
    let path = "/tmp/medida";
    let data = vec![0x5au8; 1 << 20];
    let mut back = vec![0u8; 1 << 20];
    let mut wrong = 0;
    let mut once = || {
        let mut f = std::fs::File::create(path).expect("create");
        f.write_all(&data).expect("write");
        drop(f);
        let mut f = std::fs::File::open(path).expect("open");
        f.read_exact(&mut back).expect("read");
        drop(f);
        std::fs::remove_file(path).expect("remove");
        wrong += (back != data) as u32;
    };
    for _ in 0..10 {
        once();
    }
    let t0 = cycles();
    for _ in 0..100 {
        once();
    }
    let file = (cycles() - t0) / 100;
    let action = [on_usr1 as *const () as u64, SA_RESTORER, helix_restorer as *const () as u64, 0];
    unsafe { syscall(RT_SIGACTION, SIGUSR1, action.as_ptr() as u64, 0, 8, 0, 0) };
    let me = sys(GETPID, 0, 0, 0) as u64;
    for _ in 0..1000 {
        sys(KILL, me, SIGUSR1, 0);
    }
    let t0 = cycles();
    for _ in 0..10_000 {
        sys(KILL, me, SIGUSR1, 0);
    }
    let signal = (cycles() - t0) / 10_000;
    let handled = SIGNALS.load(Ordering::Relaxed);
    println!(
        "measure-files: a file of 1 MiB in /tmp made, written, read and removed {file} cycles (average of 100, {}); a signal to itself and its handler, there and back, {signal} cycles (average of 10 000, {handled} handled)",
        if wrong == 0 { "all read back the same" } else { "SOME READ BACK WRONG" }
    );
    std::process::exit(if wrong == 0 && handled == 11_000 { 0 } else { 1 })
}
