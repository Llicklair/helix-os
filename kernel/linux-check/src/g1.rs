//! G1 (docs/ampliacion.md), on Hélix and on Linux, by kernel/both.sh: `grupos`, process groups
//! and sessions, kill to a group, and processes stopped and continued. It forks a leader that
//! makes a session of its own (the program itself may lead a group already, as Hélix starts it),
//! and the leader does everything, with children that tell it what they see through pipes. Its
//! lines start with "G1 ", and are the same on both.

use std::ffi::CString;
use std::io::Write;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::time::Duration;

use crate::syscall;

const READ: u64 = 0;
const WRITE: u64 = 1;
const RT_SIGACTION: u64 = 13;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const FORK: u64 = 57;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const SETPGID: u64 = 109;
const GETPGRP: u64 = 111;
const SETSID: u64 = 112;
const GETPGID: u64 = 121;
const GETSID: u64 = 124;
const PIPE2: u64 = 293;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
const SA_SIGINFO: u64 = 4;
const SA_RESTORER: u64 = 0x0400_0000;
const WUNTRACED: u64 = 2;
const WCONTINUED: u64 = 8;
const WNOHANG: u64 = 1;
const SIGKILL: u64 = 9;
const SIGUSR1: u64 = 10;
const SIGUSR2: u64 = 12;
const SIGCHLD: u64 = 17;
const SIGCONT: u64 = 18;
const SIGSTOP: u64 = 19;
const SIGTSTP: u64 = 20;

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

/// Where the children's handlers say what came: the write end of a pipe.
static TELL: AtomicI32 = AtomicI32::new(-1);
/// What the leader's SIGCHLD handler saw last: si_code and si_status.
static CHLD_CODE: AtomicU64 = AtomicU64::new(0);
static CHLD_STATUS: AtomicU64 = AtomicU64::new(0);
/// The leader's own SIGUSR2.
static GOT_USR2: AtomicU64 = AtomicU64::new(0);

extern "C" fn tell(sig: i32, _info: *const u8, _context: *const u8) {
    let b = [sig as u8];
    sys(WRITE, TELL.load(Ordering::SeqCst) as u64, b.as_ptr() as u64, 1);
}

extern "C" fn on_chld(_sig: i32, info: *const u8, _context: *const u8) {
    unsafe {
        CHLD_CODE.store(*(info.add(8) as *const i32) as u64, Ordering::SeqCst);
        CHLD_STATUS.store(*(info.add(24) as *const i32) as u64, Ordering::SeqCst);
    }
}

extern "C" fn on_usr2(sig: i32, _info: *const u8, _context: *const u8) {
    GOT_USR2.store(sig as u64, Ordering::SeqCst);
}

fn handle(sig: u64, f: extern "C" fn(i32, *const u8, *const u8)) {
    let action = [f as *const () as u64, SA_SIGINFO | SA_RESTORER, crate::helix_restorer as *const () as u64, 0];
    // rt_sigaction's fourth argument is the mask's size.
    unsafe { syscall(RT_SIGACTION, sig, action.as_ptr() as u64, 0, 8, 0, 0) };
}

fn pipe(flags: u64) -> (i32, i32) {
    let mut fds = [0i32; 2];
    sys(PIPE2, fds.as_mut_ptr() as u64, flags, 0);
    (fds[0], fds[1])
}

fn put(fd: i32, b: &[u8]) {
    sys(WRITE, fd as u64, b.as_ptr() as u64, b.len() as u64);
}

/// What a pipe has now (its read end is non-blocking).
fn drain(fd: i32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        let n = sys(READ, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64);
        if n <= 0 {
            return out;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
}

/// Waits up to a second for something on a non-blocking pipe.
fn wait_for(fd: i32) -> Vec<u8> {
    for _ in 0..100 {
        let got = drain(fd);
        if !got.is_empty() {
            return got;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Vec::new()
}

fn fork() -> i64 {
    let _ = std::io::stdout().flush();
    sys(FORK, 0, 0, 0)
}

fn wait(pid: i64, options: u64) -> (i64, i32) {
    let mut status = 0i32;
    let got = sys(WAIT4, pid as u64, &mut status as *mut i32 as u64, options);
    (got, status)
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// A child that says "r" once ready, then sleeps forever, its handlers telling `tell`.
fn child(tell_fd: i32, signals: &[u64]) -> i64 {
    let pid = fork();
    if pid == 0 {
        TELL.store(tell_fd, Ordering::SeqCst);
        for &s in signals {
            handle(s, self::tell);
        }
        put(tell_fd, b"r");
        loop {
            sleep_ms(1000);
        }
    }
    pid
}

/// A child that writes a byte to `fd` every 20 ms, forever; in a group of its own if `own`
/// (both it and its parent say so, as a shell does, so that it is so whoever runs first).
fn writer(fd: i32, own: bool) -> i64 {
    let pid = fork();
    if pid == 0 {
        if own {
            sys(SETPGID, 0, 0, 0);
        }
        loop {
            put(fd, b"w");
            sleep_ms(20);
        }
    }
    if own {
        sys(SETPGID, pid as u64, pid as u64, 0);
    }
    pid
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

pub fn grupos() {
    let leader = fork();
    if leader != 0 {
        let (_, status) = wait(leader, 0);
        std::process::exit(if status == 0 { 0 } else { 1 });
    }
    lead();
    sys(EXIT, 0, 0, 0);
}

fn lead() {
    let me = std::process::id() as i64;
    // A session of its own.
    let sid = sys(SETSID, 0, 0, 0);
    println!("G1 setsid: {}", yes(sid == me));
    println!(
        "G1 its session and its group are its number: {}",
        yes(sys(GETSID, 0, 0, 0) == me && sys(GETPGRP, 0, 0, 0) == me && sys(GETPGID, 0, 0, 0) == me)
    );
    println!("G1 a second setsid: {}", sys(SETSID, 0, 0, 0));

    // A child in its group, then in one of its own; kill to a group.
    let (told, tell_fd) = pipe(O_NONBLOCK);
    let a = child(tell_fd, &[SIGUSR1, SIGUSR2]);
    let ready = wait_for(told) == b"r";
    println!("G1 a child is in its parent's group: {}", yes(ready && sys(GETPGID, a as u64, 0, 0) == me));
    println!("G1 setpgid(child, 0): {}", sys(SETPGID, a as u64, 0, 0));
    println!("G1 the child's group is its number: {}", yes(sys(GETPGID, a as u64, 0, 0) == a));
    println!("G1 setpgid to a group that is not there: {}", sys(SETPGID, 0, 99_999, 0));
    println!("G1 getpgid of nobody: {}", sys(GETPGID, 99_999, 0, 0));
    sys(KILL, (-a) as u64, SIGUSR1, 0);
    println!("G1 kill(-g, SIGUSR1) reached the child of group g: {:?}", wait_for(told));
    let (told_b, tell_b) = pipe(O_NONBLOCK);
    let bb = child(tell_b, &[SIGUSR2]);
    let ready_b = wait_for(told_b) == b"r";
    handle(SIGUSR2, on_usr2);
    sys(KILL, 0, SIGUSR2, 0);
    sleep_ms(50);
    println!(
        "G1 kill(0, SIGUSR2): the sender got it {}, its child in the group {:?}",
        yes(ready_b && GOT_USR2.load(Ordering::SeqCst) == SIGUSR2),
        wait_for(told_b)
    );
    sleep_ms(200);
    println!("G1 the child of another group did not get it: {}", yes(drain(told).is_empty()));

    // After its execve, the child's group is not its parent's to change.
    let (gone, gone_w) = pipe(O_CLOEXEC);
    let e = fork();
    if e == 0 {
        let path = CString::new("/usr/bin/busybox").unwrap();
        let args = [CString::new("sleep").unwrap(), CString::new("30").unwrap()];
        let argv = [args[0].as_ptr(), args[1].as_ptr(), std::ptr::null()];
        let envp = [std::ptr::null::<i8>()];
        sys(EXECVE, path.as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64);
        put(gone_w, b"x");
        sys(EXIT, 1, 0, 0);
    }
    unsafe { syscall(3, gone_w as u64, 0, 0, 0, 0, 0) };
    let mut b = [0u8; 1];
    let execed = sys(READ, gone as u64, b.as_mut_ptr() as u64, 1) == 0;
    println!("G1 the child ran another program: {}", yes(execed));
    println!("G1 setpgid on it after its execve: {}", sys(SETPGID, e as u64, e as u64, 0));
    sys(KILL, e as u64, SIGKILL, 0);
    wait(e, 0);

    // Stopped, and on again: a child in a group of its own, which is not orphaned (its parent is
    // in another group of the same session). The leader's own group is: its parent is in
    // another session, so SIGTSTP would not stop one of its processes.
    handle(SIGCHLD, on_chld);
    let (wrote, write_fd) = pipe(O_NONBLOCK);
    let w = writer(write_fd, true);
    sleep_ms(100);
    sys(KILL, w as u64, SIGSTOP, 0);
    let (got, status) = wait(w, WUNTRACED);
    sleep_ms(50);
    println!("G1 SIGSTOP: wait4(WUNTRACED) gives the child: {}, status {status:#x}", yes(got == w));
    println!(
        "G1 its SIGCHLD: code {}, status {}",
        CHLD_CODE.load(Ordering::SeqCst),
        CHLD_STATUS.load(Ordering::SeqCst)
    );
    sleep_ms(50);
    drain(wrote);
    sleep_ms(300);
    println!("G1 stopped, it wrote nothing in 300 ms: {}", yes(drain(wrote).is_empty()));
    println!("G1 wait4(WUNTRACED) again, at once: {}", wait(w, WUNTRACED | WNOHANG).0);
    sys(KILL, w as u64, SIGCONT, 0);
    let (got, status) = wait(w, WCONTINUED);
    sleep_ms(50);
    println!("G1 SIGCONT: wait4(WCONTINUED) gives the child: {}, status {status:#x}", yes(got == w));
    println!(
        "G1 its SIGCHLD: code {}, status {}",
        CHLD_CODE.load(Ordering::SeqCst),
        CHLD_STATUS.load(Ordering::SeqCst)
    );
    sleep_ms(200);
    println!("G1 on again, it writes: {}", yes(!drain(wrote).is_empty()));
    sys(KILL, w as u64, SIGTSTP, 0);
    let (_, status) = wait(w, WUNTRACED);
    println!("G1 SIGTSTP stops it too: status {status:#x}");
    sys(KILL, w as u64, SIGCONT, 0);
    wait(w, WCONTINUED);

    // With a handler, SIGTSTP runs it, and nothing stops.
    let (told_h, tell_h) = pipe(O_NONBLOCK);
    let h = child(tell_h, &[SIGTSTP]);
    let ready_h = wait_for(told_h) == b"r";
    sys(KILL, h as u64, SIGTSTP, 0);
    let ran = wait_for(told_h);
    println!(
        "G1 with a handler, SIGTSTP runs it {:?} and the child goes on: {}",
        ran,
        yes(ready_h && wait(h, WUNTRACED | WNOHANG).0 == 0)
    );

    // SIGKILL ends one that is stopped.
    sys(KILL, w as u64, SIGSTOP, 0);
    wait(w, WUNTRACED);
    sys(KILL, w as u64, SIGKILL, 0);
    let (_, status) = wait(w, 0);
    println!("G1 SIGKILL while stopped: status {status:#x}");

    // An orphaned group: its process is not stopped by SIGTSTP.
    let (orphan, orphan_w) = pipe(O_NONBLOCK);
    let (said, say) = pipe(O_NONBLOCK);
    let c = fork();
    if c == 0 {
        sys(SETPGID, 0, 0, 0);
        let d = writer(orphan_w, false);
        put(say, &d.to_le_bytes());
        sys(EXIT, 0, 0, 0);
    }
    wait(c, 0);
    let d = wait_for(said);
    let d = if d.len() == 8 { i64::from_le_bytes(d.try_into().unwrap()) } else { 0 };
    sleep_ms(100);
    sys(KILL, d as u64, SIGTSTP, 0);
    sleep_ms(50);
    drain(orphan);
    sleep_ms(300);
    println!("G1 in an orphaned group, SIGTSTP did not stop it: {}", yes(d > 0 && !drain(orphan).is_empty()));
    sys(KILL, d as u64, SIGKILL, 0);

    for pid in [a, bb, h] {
        sys(KILL, pid as u64, SIGKILL, 0);
        wait(pid, 0);
    }
    println!("G1 end");
}
