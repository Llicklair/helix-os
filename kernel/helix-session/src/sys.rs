//! The Linux calls the standard library does not give, raw, as in helix-launch and helix-term:
//! fork and execve, setsid, kill, wait4, dup and dup2, fcntl, poll, and descriptors passed on a
//! socket (SCM_RIGHTS, sendmsg and recvmsg).

use std::arch::asm;
use std::ffi::CString;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};

const READ: u64 = 0;
const WRITE: u64 = 1;
const OPEN: u64 = 2;
const CLOSE: u64 = 3;
const POLL: u64 = 7;
const RT_SIGACTION: u64 = 13;
const DUP: u64 = 32;
const DUP2: u64 = 33;
const SENDMSG: u64 = 46;
const RECVMSG: u64 = 47;
const FORK: u64 = 57;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const FCNTL: u64 = 72;
const GETUID: u64 = 102;
const SETSID: u64 = 112;

pub const O_WRONLY: u64 = 1;
pub const O_CREAT: u64 = 0o100;
pub const O_APPEND: u64 = 0o2000;
pub const POLLIN: i16 = 1;
pub const SIGKILL: u64 = 9;
pub const SIGTERM: u64 = 15;
pub const EACCES: i64 = 13;
const F_SETFD: u64 = 2;
const WNOHANG: u64 = 1;
const SOL_SOCKET: i32 = 1;
const SCM_RIGHTS: i32 = 1;
const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;

pub unsafe fn syscall(n: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0) }
}

pub fn open(path: &str, flags: u64, mode: u64) -> i64 {
    let c = CString::new(path).unwrap();
    sys(OPEN, c.as_ptr() as u64, flags, mode)
}

pub fn write(fd: RawFd, bytes: &[u8]) -> i64 {
    sys(WRITE, fd as u64, bytes.as_ptr() as u64, bytes.len() as u64)
}

pub fn read(fd: RawFd, buf: &mut [u8]) -> i64 {
    sys(READ, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64)
}

pub fn close(fd: RawFd) {
    sys(CLOSE, fd as u64, 0, 0);
}

/// A copy of `fd` that a program started now inherits (no FD_CLOEXEC).
pub fn dup(fd: RawFd) -> RawFd {
    sys(DUP, fd as u64, 0, 0) as RawFd
}

/// A copy of `fd` at `min` or above, closed on exec.
pub fn dup_above(fd: RawFd, min: RawFd) -> RawFd {
    sys(FCNTL, fd as u64, 1030, min as u64) as RawFd // F_DUPFD_CLOEXEC
}

/// Whether `fd` is closed on exec.
pub fn cloexec(fd: RawFd, on: bool) {
    sys(FCNTL, fd as u64, F_SETFD, on as u64);
}

/// `fd` at `to`, kept through execve.
pub fn dup2_kept(fd: RawFd, to: RawFd) {
    if fd != to {
        sys(DUP2, fd as u64, to as u64, 0);
    }
    sys(FCNTL, to as u64, F_SETFD, 0);
}

pub fn fork() -> i64 {
    sys(FORK, 0, 0, 0)
}

pub fn setsid() -> i64 {
    sys(SETSID, 0, 0, 0)
}

pub fn getuid() -> u32 {
    sys(GETUID, 0, 0, 0) as u32
}

/// O1: umask(2), for the session bus's socket.
pub fn umask(mask: u32) -> u32 {
    sys(95, mask as u64, 0, 0) as u32
}

pub fn kill(pid: i64, sig: u64) -> i64 {
    sys(KILL, pid as u64, sig, 0)
}

pub fn exit(code: u64) -> ! {
    sys(EXIT, code, 0, 0);
    unreachable!()
}

/// execve of `path` with `argv` and `envp` (made before fork); only comes back if it failed.
pub fn execve(path: &CString, argv: &[CString], envp: &[CString]) -> i64 {
    let mut a: Vec<*const i8> = argv.iter().map(|s| s.as_ptr()).collect();
    a.push(std::ptr::null());
    let mut e: Vec<*const i8> = envp.iter().map(|s| s.as_ptr()).collect();
    e.push(std::ptr::null());
    sys(EXECVE, path.as_ptr() as u64, a.as_ptr() as u64, e.as_ptr() as u64)
}

/// A child that ended, without waiting (`pid` -1: any): its process and its code (128 and the
/// signal if a signal ended it).
pub fn reaped(pid: i64) -> Option<(i64, i64)> {
    let mut status = 0i32;
    let got = sys(WAIT4, pid as u64, &mut status as *mut i32 as u64, WNOHANG);
    if got <= 0 {
        return None;
    }
    let code = if status & 0x7f == 0 { ((status >> 8) & 0xff) as i64 } else { 128 + (status & 0x7f) as i64 };
    Some((got, code))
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

/// A struct msghdr of x86_64 Linux, with one iovec and room for one descriptor.
#[repr(C)]
struct MsgHdr {
    name: u64,
    namelen: u32,
    _pad: u32,
    iov: *mut [u64; 2],
    iovlen: u64,
    control: *mut u8,
    controllen: u64,
    flags: i32,
    _pad2: i32,
}

/// Sends `bytes` on socket `sock`, with descriptor `fd` (SCM_RIGHTS).
pub fn send_fd(sock: RawFd, bytes: &[u8], fd: RawFd) -> i64 {
    let mut iov = [bytes.as_ptr() as u64, bytes.len() as u64];
    let mut control = [0u8; 24];
    control[0..8].copy_from_slice(&20u64.to_le_bytes()); // CMSG_LEN(sizeof(int))
    control[8..12].copy_from_slice(&SOL_SOCKET.to_le_bytes());
    control[12..16].copy_from_slice(&SCM_RIGHTS.to_le_bytes());
    control[16..20].copy_from_slice(&fd.to_le_bytes());
    let msg = MsgHdr {
        name: 0,
        namelen: 0,
        _pad: 0,
        iov: &mut iov,
        iovlen: 1,
        control: control.as_mut_ptr(),
        controllen: 24,
        flags: 0,
        _pad2: 0,
    };
    sys(SENDMSG, sock as u64, &msg as *const MsgHdr as u64, 0)
}

/// Receives up to `buf.len()` bytes on socket `sock`, and the descriptor that came with them, if
/// one did (close-on-exec).
pub fn recv_fd(sock: RawFd, buf: &mut [u8]) -> (i64, Option<RawFd>) {
    let mut iov = [buf.as_mut_ptr() as u64, buf.len() as u64];
    let mut control = [0u8; 64];
    let mut msg = MsgHdr {
        name: 0,
        namelen: 0,
        _pad: 0,
        iov: &mut iov,
        iovlen: 1,
        control: control.as_mut_ptr(),
        controllen: 64,
        flags: 0,
        _pad2: 0,
    };
    let n = sys(RECVMSG, sock as u64, &mut msg as *mut MsgHdr as u64, MSG_CMSG_CLOEXEC);
    let len = (msg.controllen as usize).min(64);
    let fd = (len >= 20
        && i32::from_le_bytes(control[8..12].try_into().unwrap()) == SOL_SOCKET
        && i32::from_le_bytes(control[12..16].try_into().unwrap()) == SCM_RIGHTS)
        .then(|| i32::from_le_bytes(control[16..20].try_into().unwrap()));
    (n, fd)
}

/// Set when SIGTERM came.
pub static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: i32) {
    TERM.store(true, Ordering::SeqCst);
}

// Where a handler returns: rt_sigreturn, as a C library's restorer.
std::arch::global_asm!(".globl session_restorer", "session_restorer:", "mov eax, 15", "syscall", "ud2");
unsafe extern "C" {
    fn session_restorer();
}

/// SIGTERM sets TERM, and the calls it cuts are made again (SA_RESTART).
pub fn on_sigterm() {
    let action = [
        on_term as *const () as u64,
        0x0400_0000 | 0x1000_0000, // SA_RESTORER | SA_RESTART
        session_restorer as *const () as u64,
        0,
    ];
    unsafe { syscall(RT_SIGACTION, SIGTERM, action.as_ptr() as u64, 0, 8) };
}

/// `n` random bytes of /dev/urandom, in hex.
pub fn random_hex(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    let fd = open("/dev/urandom", 0, 0);
    if fd >= 0 {
        read(fd as RawFd, &mut bytes);
        close(fd as RawFd);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
