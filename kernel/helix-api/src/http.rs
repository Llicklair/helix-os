//! HTTP/1.1, as much as a local API needs: one request a connection, the answer, and the
//! connection closed. The socket comes from helix-launch, as systemd's socket activation hands
//! it (LISTEN_FDS=1, LISTEN_PID, descriptor 3): a path's (AF_UNIX) or 127.0.0.1's (TCP).

use std::arch::asm;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::net::{UnixListener, UnixStream};

/// How long the service waits for another connection before it leaves (helix-launch starts it
/// again with the next one).
const IDLE_MS: i32 = 30_000;
/// The longest request taken: its head and its body.
const HEAD_MAX: usize = 16 << 10;
const BODY_MAX: usize = 1 << 20;

pub struct Request {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

pub struct Answer {
    pub status: u16,
    pub kind: &'static str,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn json(status: u16, body: String) -> Answer {
        Answer { status, kind: "application/json", body: body.into_bytes() }
    }
}

unsafe fn syscall3(n: u64, a: u64, b: u64, c: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

/// Whether something to read waits on descriptor `fd` within `ms`.
pub fn readable(fd: i32, ms: i32) -> bool {
    let mut pfd = [fd, 1]; // struct pollfd: the fd, then events (POLLIN) and revents
    let n = unsafe { syscall3(7, pfd.as_mut_ptr() as u64, 1, ms as u64) };
    n > 0 && (pfd[1] >> 16) & 1 != 0
}

enum Listener {
    Unix(UnixListener),
    Tcp(TcpListener),
}

trait Stream: Read + Write {}
impl Stream for UnixStream {}
impl Stream for TcpStream {}

/// The socket helix-launch handed it, if it handed one.
fn activated() -> Option<Listener> {
    let fds = std::env::var("LISTEN_FDS").ok()?;
    let pid: u32 = std::env::var("LISTEN_PID").ok()?.parse().ok()?;
    if fds != "1" || pid != std::process::id() {
        return None;
    }
    let unix = unsafe { UnixListener::from_raw_fd(3) };
    if unix.local_addr().is_ok() {
        return Some(Listener::Unix(unix));
    }
    std::mem::forget(unix); // the same descriptor, as TCP
    Some(Listener::Tcp(unsafe { TcpListener::from_raw_fd(3) }))
}

fn read_request(stream: &mut dyn Stream, fd: i32) -> Result<Request, (u16, &'static str)> {
    let mut data: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if data.len() > HEAD_MAX {
            return Err((431, "the request's head is too long"));
        }
        if !readable(fd, 5000) {
            return Err((408, "no request"));
        }
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return Err((400, "the request ended before its head did")),
            Ok(k) => data.extend_from_slice(&buf[..k]),
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
    let [method, path, version] = first.as_slice() else { return Err((400, "not an HTTP request")) };
    if !version.starts_with("HTTP/1.") {
        return Err((505, "only HTTP/1.x"));
    }
    let length = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if length > BODY_MAX {
        return Err((413, "the body is too long"));
    }
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        if !readable(fd, 5000) {
            return Err((408, "the body did not come"));
        }
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return Err((400, "the body ended early")),
            Ok(k) => body.extend_from_slice(&buf[..k]),
        }
    }
    body.truncate(length);
    Ok(Request { method: method.to_string(), path: path.to_string(), body })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        505 => "HTTP Version Not Supported",
        _ => "",
    }
}

fn send(stream: &mut dyn Stream, a: &Answer) {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        a.status,
        reason(a.status),
        a.kind,
        a.body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&a.body);
}

/// Serves the activated socket with `handle`, one request a connection, until IDLE_MS pass
/// with none. Says false if there was no socket to serve.
pub fn serve(name: &str, handle: impl Fn(&Request) -> Answer) -> bool {
    let Some(listener) = activated() else {
        eprintln!("{name}: not started with a socket (LISTEN_FDS=1, LISTEN_PID, fd 3)");
        return false;
    };
    let fd = match &listener {
        Listener::Unix(l) => l.as_raw_fd(),
        Listener::Tcp(l) => l.as_raw_fd(),
    };
    while readable(fd, IDLE_MS) {
        let accepted: Option<(Box<dyn Stream>, i32)> = match &listener {
            Listener::Unix(l) => l.accept().ok().map(|(s, _)| {
                let fd = s.as_raw_fd();
                (Box::new(s) as Box<dyn Stream>, fd)
            }),
            Listener::Tcp(l) => l.accept().ok().map(|(s, _)| {
                let fd = s.as_raw_fd();
                (Box::new(s) as Box<dyn Stream>, fd)
            }),
        };
        let Some((mut stream, sfd)) = accepted else { continue };
        let answer = match read_request(stream.as_mut(), sfd) {
            Ok(request) => handle(&request),
            Err((status, why)) => Answer::json(status, crate::error_json(why)),
        };
        send(stream.as_mut(), &answer);
    }
    true
}
