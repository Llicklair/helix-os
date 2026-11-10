//! The Linux calls the standard library does not give: memory maps, poll, ioctl, fork, setsid
//! and the rest a terminal needs to start its shell. Raw, as in helix-display.

use std::arch::asm;
use std::ffi::CString;
use std::os::fd::RawFd;

const READ: u64 = 0;
const WRITE: u64 = 1;
const OPEN: u64 = 2;
const CLOSE: u64 = 3;
const POLL: u64 = 7;
const MMAP: u64 = 9;
const IOCTL: u64 = 16;
const DUP2: u64 = 33;
const FORK: u64 = 57;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const SETSID: u64 = 112;
const CLOCK_GETTIME: u64 = 228;

pub const O_RDWR: u64 = 2;
pub const O_NOCTTY: u64 = 0o400;
pub const O_NONBLOCK: u64 = 0o4000;
pub const O_CLOEXEC: u64 = 0o2000000;
pub const POLLIN: i16 = 1;
const WNOHANG: u64 = 1;

pub unsafe fn syscall(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             in("r8") e, in("r9") f, out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

pub fn open(path: &str, flags: u64) -> i64 {
    let c = CString::new(path).unwrap();
    sys(OPEN, c.as_ptr() as u64, flags, 0)
}

pub fn read(fd: RawFd, buf: &mut [u8]) -> i64 {
    sys(READ, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// Writes all of `bytes` (a terminal's master takes them at once).
pub fn write(fd: RawFd, bytes: &[u8]) {
    let mut at = 0;
    while at < bytes.len() {
        let n = sys(WRITE, fd as u64, bytes[at..].as_ptr() as u64, (bytes.len() - at) as u64);
        if n <= 0 {
            return;
        }
        at += n as usize;
    }
}

pub fn ioctl(fd: RawFd, request: u64, arg: *mut u8) -> i64 {
    sys(IOCTL, fd as u64, request, arg as u64)
}

/// poll(2) on `fds` (descriptor, events), for at most `timeout` ms: what each one got back.
pub fn poll(fds: &[(RawFd, i16)], timeout: i32) -> Vec<i16> {
    let mut raw: Vec<u64> = fds.iter().map(|&(fd, ev)| (fd as u32 as u64) | ((ev as u16 as u64) << 32)).collect();
    let r = sys(POLL, raw.as_mut_ptr() as u64, raw.len() as u64, timeout as i64 as u64);
    if r < 0 {
        return vec![0; fds.len()];
    }
    raw.iter().map(|&w| (w >> 48) as u16 as i16).collect()
}

/// The screen's pixels, mapped (MAP_SHARED, read and write).
pub fn map(fd: RawFd, len: usize) -> Result<*mut u8, i64> {
    let r = unsafe { syscall(MMAP, 0, len as u64, 3, 1, fd as u64, 0) };
    if (-4095..0).contains(&r) { Err(-r) } else { Ok(r as *mut u8) }
}

pub fn now_ms() -> u64 {
    let mut ts = [0u64; 2];
    sys(CLOCK_GETTIME, 1, ts.as_mut_ptr() as u64, 0);
    ts[0] * 1000 + ts[1] / 1_000_000
}

/// A shell (`program` and its arguments, with `env`) leading a session of its own, the slave at
/// `slave` its terminal of control and its standard input, output and error: its process.
pub fn spawn_shell(slave: &str, program: &str, args: &[&str], env: &[&str]) -> i64 {
    let path = CString::new(program).unwrap();
    let args: Vec<CString> = args.iter().map(|a| CString::new(*a).unwrap()).collect();
    let env: Vec<CString> = env.iter().map(|e| CString::new(*e).unwrap()).collect();
    let mut argv: Vec<*const i8> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    let mut envp: Vec<*const i8> = env.iter().map(|e| e.as_ptr()).collect();
    envp.push(std::ptr::null());
    let slave = CString::new(slave).unwrap();
    let pid = sys(FORK, 0, 0, 0);
    if pid == 0 {
        sys(SETSID, 0, 0, 0);
        let s = sys(OPEN, slave.as_ptr() as u64, O_RDWR, 0);
        for fd in 0..3 {
            sys(DUP2, s as u64, fd, 0);
        }
        if s > 2 {
            sys(CLOSE, s as u64, 0, 0);
        }
        sys(EXECVE, path.as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64);
        sys(EXIT, 127, 0, 0);
    }
    pid
}

/// Whether process `pid` (a child) has ended, without waiting.
pub fn ended(pid: i64) -> bool {
    let mut status = 0i32;
    sys(WAIT4, pid as u64, &mut status as *mut i32 as u64, WNOHANG) == pid
}
