//! Mejora 9 (docs/nucleo.md): services for helix-launch, and their client.
//! - `eco`: takes its socket as systemd hands it (LISTEN_FDS=1, LISTEN_PID, descriptor 3),
//!   answers each connection's line with its process number, and leaves after 2 s with none;
//! - `mira`: the same, but answers what reading /disk/etc/os-release gives it;
//! - `latido <file>`: a line to the file every 100 ms, forever;
//! - `cae`: ends with 1 as soon as it starts;
//! - `pide <socket> <text>`: the client: the text and a new line to the socket, and what comes
//!   back, with what it took in cycles.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::net::{UnixListener, UnixStream};

use super::{cycles, syscall};

/// The socket, as systemd's socket activation hands it: what was said of it.
fn activated() -> Option<(UnixListener, String)> {
    let me = std::process::id();
    let fds = std::env::var("LISTEN_FDS").ok()?;
    let pid = std::env::var("LISTEN_PID").ok()?;
    let mine = pid.parse::<u32>().ok() == Some(me);
    if fds != "1" || !mine {
        return None;
    }
    let listener = unsafe { UnixListener::from_raw_fd(3) };
    Some((listener, format!("LISTEN_FDS={fds}, LISTEN_PID={pid} (ok), fd 3")))
}

/// Whether something to read waits on descriptor `fd` within `ms` (POLLIN; not an error, or a
/// descriptor that is not open).
fn waits_on(fd: i32, ms: i32) -> bool {
    let mut pfd = [fd, 1]; // struct pollfd: the fd, then events (POLLIN) and revents, 16 bits each
    let n = unsafe { syscall(7, pfd.as_mut_ptr() as u64, 1, ms as u64, 0, 0, 0) };
    n > 0 && (pfd[1] >> 16) & 1 != 0
}

/// Whether a connection waits on descriptor 3 within `ms`.
fn waits(ms: i32) -> bool {
    waits_on(3, ms)
}

/// Serves each connection with `answer` for its line, until 2 s pass with none.
fn serve(name: &str, answer: impl Fn(&str, &str) -> String) {
    let Some((listener, how)) = activated() else {
        eprintln!("{name}: not started with a socket (LISTEN_FDS=1, LISTEN_PID, fd 3)");
        std::process::exit(2);
    };
    while waits(2000) {
        let Ok((stream, _)) = listener.accept() else { continue };
        let mut line = String::new();
        let mut reader = BufReader::new(&stream);
        let _ = reader.read_line(&mut line);
        let mut stream = &stream;
        let _ = stream.write_all(answer(line.trim_end(), &how).as_bytes());
    }
}

pub fn eco() {
    let me = std::process::id();
    serve("eco", |line, how| format!("eco {me} {line}; socket: {how}\n"));
}

pub fn mira() {
    let me = std::process::id();
    serve("mira", |_, _| match std::fs::read("/disk/etc/os-release") {
        Ok(bytes) => format!("mira {me}: /disk/etc/os-release: {} bytes\n", bytes.len()),
        Err(e) => format!("mira {me}: /disk/etc/os-release: {e}\n"),
    });
}

pub fn latido(file: &str) {
    let me = std::process::id();
    for n in 0u64.. {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = writeln!(f, "{me} {n}");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

pub fn cae() {
    std::process::exit(1);
}

pub fn pide(socket: &str, text: &str) {
    let t0 = cycles();
    let answer = UnixStream::connect(socket).and_then(|mut s| {
        s.write_all(format!("{text}\n").as_bytes())?;
        if !waits_on(s.as_raw_fd(), 10_000) {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "no answer in 10 s"));
        }
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line)?;
        Ok(line)
    });
    let spent = cycles() - t0;
    match answer {
        Ok(line) => println!("{} ({spent} cycles)", line.trim_end()),
        Err(e) => {
            println!("pide: {socket}: {e} ({spent} cycles)");
            std::process::exit(1);
        }
    }
}
