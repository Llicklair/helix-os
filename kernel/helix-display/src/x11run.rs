//! `helix-display x11 [--] PROGRAM [ARGUMENTS...]` (docs/ampliacion.md, X1): a program of X11
//! with an X server of its own. Run by whoever opens the program (ui/serve_windows.py's
//! `POST /launch`, or a person's script), as that person:
//!
//! 1. the display number N, the first free from 1, kept by binding the abstract name
//!    `@/tmp/.X11-unix/XN` to a socket that never listens (nobody else takes the name, and a
//!    connection there is refused, so libxcb goes on to the path);
//! 2. the socket, in the person's folder (`$XDG_RUNTIME_DIR/x11/XN`, the folder 0700), and
//!    `/tmp/.X11-unix/XN` a link to it;
//! 3. the program, with `DISPLAY=:N` and without Wayland (its connection waits until the
//!    window manager is ready); if the kernel does not let it run (A1), it says so and ends;
//! 4. two socket pairs, one end of each to helix-display on its control connection
//!    (`xwayland :N`, the descriptors beside it; in a session the one the session handed over,
//!    `HELIX_DISPLAY_CTL_FD`);
//! 5. Xwayland, rootless, on the other ends (`WAYLAND_SOCKET`, `-wm`) and the socket (`-listenfd`);
//! 6. when the program ends, Xwayland too (SIGTERM, SIGKILL 5 s after), and the socket and the
//!    link go. It exits as the program did.
//!
//! What it says goes to its standard error; with `HELIX_X11_STATUS_FD`, also a line there once
//! the program runs: `x11 :N`, `denied PATH` (A1) or `error WHY`.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Stdio};

use crate::sys;

const SOCKET: u64 = 41;
const BIND: u64 = 49;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const FCNTL: u64 = 72;
const NANOSLEEP: u64 = 35;
const AF_UNIX: u64 = 1;
const SOCK_STREAM_CLOEXEC: u64 = 1 | 0o2000000;
const F_SETFD: u64 = 2;
const WNOHANG: u64 = 1;
const SIGKILL: u64 = 9;
const SIGTERM: u64 = 15;
const EADDRINUSE: i64 = 98;
const EINTR: i64 = 4;

/// The display numbers it tries.
const DISPLAYS: std::ops::RangeInclusive<u32> = 1..=63;

fn say(what: &str) {
    eprintln!("helix-display x11: {what}");
}

/// A display number, held: the abstract name, the listening socket, and the link.
struct Display {
    n: u32,
    held: RawFd,
    listener: UnixListener,
    path: String,
    link: String,
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if std::fs::read_link(&self.link).is_ok_and(|to| to.to_str() == Some(self.path.as_str())) {
            let _ = std::fs::remove_file(&self.link);
        }
        sys::close(self.held);
    }
}

/// A socket bound to the abstract `name`, not listening: the descriptor, or the error.
fn hold_abstract(name: &str) -> Result<RawFd, i64> {
    let fd = unsafe { sys::syscall(SOCKET, AF_UNIX, SOCK_STREAM_CLOEXEC, 0, 0, 0, 0) };
    if fd < 0 {
        return Err(-fd);
    }
    let mut addr = vec![1u8, 0, 0];
    addr.extend_from_slice(name.as_bytes());
    let r = unsafe { sys::syscall(BIND, fd as u64, addr.as_ptr() as u64, addr.len() as u64, 0, 0, 0) };
    if r < 0 {
        sys::close(fd as RawFd);
        return Err(-r);
    }
    Ok(fd as RawFd)
}

/// The first free display, held, with its socket in `run/x11` and its link in /tmp/.X11-unix.
fn take_display(run: &str) -> Result<Display, String> {
    let mine = format!("{run}/x11");
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&mine);
    if !std::path::Path::new("/tmp/.X11-unix").is_dir() {
        let _ = std::fs::DirBuilder::new().mode(0o1777).create("/tmp/.X11-unix");
        let _ = std::fs::set_permissions("/tmp/.X11-unix", std::fs::Permissions::from_mode(0o1777));
    }
    for n in DISPLAYS {
        let held = match hold_abstract(&format!("/tmp/.X11-unix/X{n}")) {
            Ok(fd) => fd,
            Err(EADDRINUSE) => continue,
            Err(e) => return Err(format!("the abstract name of :{n}: error {e}")),
        };
        let link = format!("/tmp/.X11-unix/X{n}");
        if let Ok(m) = std::fs::symlink_metadata(&link) {
            // A link to no live socket is left from before: it goes. Anything else is taken.
            if !m.file_type().is_symlink() || UnixStream::connect(&link).is_ok() {
                sys::close(held);
                continue;
            }
            let _ = std::fs::remove_file(&link);
        }
        let path = format!("{mine}/X{n}");
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => {
                sys::close(held);
                return Err(format!("{path}: {e}"));
            }
        };
        if std::os::unix::fs::symlink(&path, &link).is_err() {
            drop(listener);
            let _ = std::fs::remove_file(&path);
            sys::close(held);
            continue;
        }
        return Ok(Display { n, held, listener, path, link });
    }
    Err("no display number is free".into())
}

/// The descriptor stays open in the programs it starts (FD_CLOEXEC off), or not.
fn inherit(fd: RawFd, on: bool) {
    unsafe { sys::syscall(FCNTL, fd as u64, F_SETFD, if on { 0 } else { 1 }, 0, 0, 0) };
}

/// Where `program` is, along PATH (for what A1 proposes).
fn resolve(program: &str) -> String {
    if program.contains('/') {
        return program.to_string();
    }
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    for dir in path.split(':') {
        let p = format!("{dir}/{program}");
        if std::path::Path::new(&p).is_file() {
            return std::fs::canonicalize(&p).map(|c| c.to_string_lossy().into_owned()).unwrap_or(p);
        }
    }
    program.to_string()
}

/// waitpid: the status, or None while it runs (with `hang` false). A SIGTERM to this helper
/// meanwhile goes on to `pid`.
fn wait(pid: u32, hang: bool) -> Option<i32> {
    loop {
        let mut status = 0i32;
        let r = unsafe {
            sys::syscall(WAIT4, pid as u64, &mut status as *mut i32 as u64, if hang { 0 } else { WNOHANG }, 0, 0, 0)
        };
        if r == -EINTR {
            if sys::TERM.swap(false, std::sync::atomic::Ordering::SeqCst) {
                unsafe { sys::syscall(KILL, pid as u64, SIGTERM, 0, 0, 0, 0) };
            }
            continue;
        }
        if r == 0 {
            return None;
        }
        if r < 0 {
            return Some(127);
        }
        // Exited: its code; killed by a signal: 128 and the signal.
        return Some(if status & 0x7f == 0 { (status >> 8) & 0xff } else { 128 + (status & 0x7f) });
    }
}

fn sleep_ms(ms: u64) {
    let ts = [ms / 1000, (ms % 1000) * 1_000_000];
    unsafe { sys::syscall(NANOSLEEP, ts.as_ptr() as u64, 0, 0, 0, 0, 0) };
}

/// The status line for whoever opened the program, if it asked for one.
struct Status(Option<std::fs::File>);

impl Status {
    fn tell(&mut self, line: &str) {
        if let Some(mut f) = self.0.take() {
            let _ = f.write_all(format!("{line}\n").as_bytes());
        }
    }
}

/// helix-display's answer to `xwayland :N`, with the two descriptors beside it.
fn hand_over(display: u32, wayland: RawFd, wm: RawFd) -> Result<(), String> {
    let run = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let mut ctl = match std::env::var("HELIX_DISPLAY_CTL_FD").ok().and_then(|v| v.parse::<RawFd>().ok()) {
        Some(fd) => {
            inherit(fd, false);
            unsafe { UnixStream::from_raw_fd(fd) }
        }
        None => UnixStream::connect(format!("{run}/helix-display.ctl"))
            .map_err(|e| format!("helix-display's control socket: {e}"))?,
    };
    let order = format!("xwayland :{display}\n");
    if sys::send(ctl.as_raw_fd(), order.as_bytes(), &[wayland, wm]) != order.len() as i64 {
        return Err("the order did not go to helix-display".into());
    }
    let _ = ctl.set_read_timeout(Some(std::time::Duration::from_secs(20)));
    let mut answer = Vec::new();
    let mut b = [0u8; 256];
    while !answer.contains(&b'\n') {
        match ctl.read(&mut b) {
            Ok(0) | Err(_) => break,
            Ok(n) => answer.extend_from_slice(&b[..n]),
        }
    }
    let line = String::from_utf8_lossy(&answer).lines().next().unwrap_or("").to_string();
    if line == "ok" { Ok(()) } else { Err(format!("helix-display said: {line}")) }
}

pub fn main(words: &[String]) -> i32 {
    let words = if words.first().is_some_and(|w| w == "--") { &words[1..] } else { words };
    let Some(program) = words.first() else {
        say("usage: helix-display x11 [--] PROGRAM [ARGUMENTS...]");
        return 2;
    };
    let mut status = Status(
        std::env::var("HELIX_X11_STATUS_FD")
            .ok()
            .and_then(|v| v.parse::<RawFd>().ok())
            .map(|fd| unsafe { std::fs::File::from_raw_fd(fd) }),
    );
    if let Some(f) = status.0.as_ref() {
        inherit(f.as_raw_fd(), false);
    }
    let run = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let display = match take_display(&run) {
        Ok(d) => d,
        Err(e) => {
            say(&e);
            status.tell(&format!("error {e}"));
            return 1;
        }
    };
    let n = display.n;
    sys::on_sigterm();
    // The program first: its connection waits in the socket's queue until Xwayland takes it.
    let spawned = Command::new(program)
        .args(&words[1..])
        .env("DISPLAY", format!(":{n}"))
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("HELIX_DISPLAY_CTL_FD")
        .env_remove("HELIX_X11_STATUS_FD")
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            let path = resolve(program);
            say(&format!("{path}: {e}"));
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                status.tell(&format!("denied {path}"));
                return 126;
            }
            status.tell(&format!("error {path}: {e}"));
            return 127;
        }
    };
    let pid = child.id();
    let (Ok((wl_ours, wl_theirs)), Ok((wm_ours, wm_theirs))) = (UnixStream::pair(), UnixStream::pair()) else {
        say("socketpair failed");
        let _ = child.kill();
        let _ = child.wait();
        status.tell("error socketpair");
        return 1;
    };
    if let Err(e) = hand_over(n, wl_ours.as_raw_fd(), wm_ours.as_raw_fd()) {
        say(&e);
        status.tell(&format!("error {e}"));
        let _ = child.kill();
        let _ = child.wait();
        return 1;
    }
    drop(wl_ours);
    drop(wm_ours);
    let (listen, wm, wayland) = (display.listener.as_raw_fd(), wm_theirs.as_raw_fd(), wl_theirs.as_raw_fd());
    for fd in [listen, wm, wayland] {
        inherit(fd, true);
    }
    let server = Command::new("Xwayland")
        .args([&format!(":{n}"), "-rootless", "-shm", "-terminate", "-extension", "GLX"])
        .args(["-listenfd", &listen.to_string(), "-wm", &wm.to_string()])
        .env("WAYLAND_SOCKET", wayland.to_string())
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env_remove("HELIX_DISPLAY_CTL_FD")
        .env_remove("HELIX_X11_STATUS_FD")
        .stdin(Stdio::null())
        .spawn();
    for fd in [listen, wm, wayland] {
        inherit(fd, false);
    }
    drop(wm_theirs);
    drop(wl_theirs);
    let xwayland = match server {
        Ok(s) => s,
        Err(e) => {
            say(&format!("Xwayland: {e}"));
            status.tell(&format!("error Xwayland: {e}"));
            let _ = child.kill();
            let _ = child.wait();
            return 1;
        }
    };
    say(&format!(":{n}: {program} (pid {pid}), Xwayland (pid {})", xwayland.id()));
    status.tell(&format!("x11 :{n}"));
    let code = wait(pid, true).unwrap_or(127);
    // The program ended: its server too.
    let xpid = xwayland.id();
    unsafe { sys::syscall(KILL, xpid as u64, SIGTERM, 0, 0, 0, 0) };
    let mut gone = false;
    for _ in 0..100 {
        if wait(xpid, false).is_some() {
            gone = true;
            break;
        }
        sleep_ms(50);
    }
    if !gone {
        unsafe { sys::syscall(KILL, xpid as u64, SIGKILL, 0, 0, 0, 0) };
        wait(xpid, true);
    }
    say(&format!(":{n}: {program} ended ({code}), and its Xwayland"));
    drop(display);
    code
}
