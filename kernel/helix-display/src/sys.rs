//! The Linux calls the standard library does not give: memory maps, poll, ioctl, descriptors
//! passed over a socket (SCM_RIGHTS) and memfd_create. Raw, as in helix-launch.

use std::arch::asm;
use std::collections::VecDeque;
use std::os::fd::RawFd;

const READ: u64 = 0;
const CLOSE: u64 = 3;
const POLL: u64 = 7;
const MMAP: u64 = 9;
const MUNMAP: u64 = 11;
const IOCTL: u64 = 16;
const SENDMSG: u64 = 46;
const RECVMSG: u64 = 47;
const CLOCK_GETTIME: u64 = 228;
const MEMFD_CREATE: u64 = 319;

pub const EAGAIN: i64 = 11;
pub const EINTR: i64 = 4;

const PROT_READ: u64 = 1;
const PROT_WRITE: u64 = 2;
const MAP_SHARED: u64 = 1;
const MSG_DONTWAIT: u64 = 0x40;
const MSG_NOSIGNAL: u64 = 0x4000;
const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;
const SOL_SOCKET: i32 = 1;
const SCM_RIGHTS: i32 = 1;
const CLOCK_MONOTONIC: u64 = 1;

/// The most descriptors one message carries (libwayland's MAX_FDS_OUT).
pub const MAX_FDS: usize = 28;

const RT_SIGACTION: u64 = 13;
const SIGTERM: u64 = 15;

/// SIGTERM came: the windows close, and the server ends.
pub static TERM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_term(_: i32) {
    TERM.store(true, std::sync::atomic::Ordering::SeqCst);
}

// Where a handler returns: rt_sigreturn, as a C library's restorer (as helix-launch's).
std::arch::global_asm!(".globl display_restorer", "display_restorer:", "mov eax, 15", "syscall", "ud2");
unsafe extern "C" {
    fn display_restorer();
}

/// SIGTERM sets TERM (and cuts a poll short).
pub fn on_sigterm() {
    let action =
        [on_term as *const () as u64, 0x0400_0000 /* SA_RESTORER */, display_restorer as *const () as u64, 0];
    unsafe { syscall(RT_SIGACTION, SIGTERM, action.as_ptr() as u64, 0, 8, 0, 0) };
}

pub unsafe fn syscall(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             in("r8") e, in("r9") f, out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

/// A region of memory mapped from a descriptor, shared with whoever else maps it.
pub struct Mapped {
    pub ptr: *mut u8,
    pub len: usize,
}

impl Mapped {
    pub fn new(fd: RawFd, len: usize, writable: bool) -> Result<Mapped, i64> {
        if len == 0 {
            return Err(22);
        }
        let prot = if writable { PROT_READ | PROT_WRITE } else { PROT_READ };
        let r = unsafe { syscall(MMAP, 0, len as u64, prot, MAP_SHARED, fd as u64, 0) };
        if (-4095..0).contains(&r) { Err(-r) } else { Ok(Mapped { ptr: r as *mut u8, len }) }
    }

    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        unsafe { syscall(MUNMAP, self.ptr as u64, self.len as u64, 0, 0, 0, 0) };
    }
}

pub fn close(fd: RawFd) {
    unsafe { syscall(CLOSE, fd as u64, 0, 0, 0, 0, 0) };
}

pub fn read(fd: RawFd, buf: &mut [u8]) -> i64 {
    unsafe { syscall(READ, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0, 0) }
}

pub fn ioctl(fd: RawFd, request: u64, arg: *mut u8) -> i64 {
    unsafe { syscall(IOCTL, fd as u64, request, arg as u64, 0, 0, 0) }
}

/// poll(2) on `fds` (descriptor, events), for at most `timeout` ms (-1: no limit): what each
/// one got back.
pub fn poll(fds: &[(RawFd, i16)], timeout: i32) -> Vec<i16> {
    let mut raw: Vec<u64> = fds.iter().map(|&(fd, ev)| (fd as u32 as u64) | ((ev as u16 as u64) << 32)).collect();
    let r = unsafe { syscall(POLL, raw.as_mut_ptr() as u64, raw.len() as u64, timeout as i64 as u64, 0, 0, 0) };
    if r < 0 {
        return vec![0; fds.len()];
    }
    raw.iter().map(|&w| (w >> 48) as u16 as i16).collect()
}

/// Milliseconds of the monotonic clock: the `time` of input events.
pub fn now_ms() -> u32 {
    now_us().wrapping_div(1000) as u32
}

pub fn now_us() -> u64 {
    let mut ts = [0u64; 2];
    unsafe { syscall(CLOCK_GETTIME, CLOCK_MONOTONIC, ts.as_mut_ptr() as u64, 0, 0, 0, 0) };
    ts[0] * 1_000_000 + ts[1] / 1000
}

/// An anonymous file in memory (memfd_create), or, where there is none, a file made and
/// unlinked in `dir`.
pub fn anonymous_file(name: &str, dir: &str) -> std::io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;
    let c = format!("{name}\0");
    let r = unsafe { syscall(MEMFD_CREATE, c.as_ptr() as u64, 1, 0, 0, 0, 0) }; // MFD_CLOEXEC
    if r >= 0 {
        return Ok(unsafe { std::fs::File::from_raw_fd(r as RawFd) });
    }
    let path = format!("{dir}/{name}-{}", std::process::id());
    let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(f)
}

/// Reads what is waiting on a socket, without blocking: the bytes go after `buf`'s, the
/// descriptors after `fds`'. 0: the peer closed it.
pub fn recv(fd: RawFd, buf: &mut Vec<u8>, fds: &mut VecDeque<RawFd>) -> i64 {
    let mut data = [0u8; 4096];
    let mut control = [0u64; (16 + 4 * MAX_FDS) / 8 + 1];
    let iov = [data.as_mut_ptr() as u64, data.len() as u64];
    let mut msg = [0u64; 7];
    msg[2] = iov.as_ptr() as u64;
    msg[3] = 1;
    msg[4] = control.as_mut_ptr() as u64;
    msg[5] = std::mem::size_of_val(&control) as u64;
    let r = unsafe { syscall(RECVMSG, fd as u64, msg.as_mut_ptr() as u64, MSG_DONTWAIT | MSG_CMSG_CLOEXEC, 0, 0, 0) };
    if r < 0 {
        return r;
    }
    buf.extend_from_slice(&data[..r as usize]);
    let controllen = msg[5] as usize;
    let bytes = unsafe { std::slice::from_raw_parts(control.as_ptr() as *const u8, controllen) };
    let mut at = 0;
    while at + 16 <= bytes.len() {
        let len = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
        let level = i32::from_le_bytes(bytes[at + 8..at + 12].try_into().unwrap());
        let kind = i32::from_le_bytes(bytes[at + 12..at + 16].try_into().unwrap());
        if len < 16 || at + len > bytes.len() {
            break;
        }
        if level == SOL_SOCKET && kind == SCM_RIGHTS {
            for c in bytes[at + 16..at + len].chunks_exact(4) {
                fds.push_back(i32::from_le_bytes(c.try_into().unwrap()));
            }
        }
        at += (len + 7) & !7;
    }
    r
}

/// Writes `bytes` to a socket, with `fds` along. Returns what sendmsg returned.
pub fn send(fd: RawFd, bytes: &[u8], fds: &[RawFd]) -> i64 {
    let iov = [bytes.as_ptr() as u64, bytes.len() as u64];
    let mut words = [0u64; (16 + 4 * MAX_FDS) / 8 + 1];
    let control =
        unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, std::mem::size_of_val(&words)) };
    let mut msg = [0u64; 7];
    msg[2] = iov.as_ptr() as u64;
    msg[3] = 1;
    if !fds.is_empty() {
        let len = 16 + 4 * fds.len();
        control[..8].copy_from_slice(&(len as u64).to_le_bytes());
        control[8..12].copy_from_slice(&SOL_SOCKET.to_le_bytes());
        control[12..16].copy_from_slice(&SCM_RIGHTS.to_le_bytes());
        for (i, f) in fds.iter().enumerate() {
            control[16 + 4 * i..20 + 4 * i].copy_from_slice(&f.to_le_bytes());
        }
        msg[4] = control.as_ptr() as u64;
        msg[5] = ((len + 7) & !7) as u64;
    }
    unsafe { syscall(SENDMSG, fd as u64, msg.as_ptr() as u64, MSG_DONTWAIT | MSG_NOSIGNAL, 0, 0, 0) }
}
