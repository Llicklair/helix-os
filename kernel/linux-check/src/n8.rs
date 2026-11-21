//! The modes of hito N8 (docs/nucleo.md): threads and local sockets, with Rust's standard
//! library on musl, and raw system calls where it has nothing. `threads` and `sockets` say one
//! line per test, with no process numbers and no times, so that Hélix and Linux say the same;
//! the others are for Hélix's boot test.

use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram, UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex, mpsc};
use std::thread;

use super::{cycles, helix_restorer, syscall, yes};

const GETPID: u64 = 39;
const GETTID: u64 = 186;
const GETPPID: u64 = 110;
const FORK: u64 = 57;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const EXIT: u64 = 60;
const FUTEX: u64 = 202;
const TGKILL: u64 = 234;
const RT_SIGACTION: u64 = 13;
const NANOSLEEP: u64 = 35;
const SOCKET: u64 = 41;
const SOCKETPAIR: u64 = 53;
const SENDMSG: u64 = 46;
const RECVMSG: u64 = 47;
const POLL: u64 = 7;
const PIPE: u64 = 22;
const OPEN: u64 = 2;
const FUTEX_WAIT_PRIVATE: u64 = 128;
const FUTEX_WAKE_PRIVATE: u64 = 129;
const ETIMEDOUT: i64 = -110;
const EAFNOSUPPORT: i64 = -97;
const EACCES: i64 = -13;
const SIGUSR1: u64 = 10;
const SIGTERM: u64 = 15;

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

fn sleep_ms(ms: u64) {
    let ts = [ms / 1000, (ms % 1000) * 1_000_000];
    sys(NANOSLEEP, ts.as_ptr() as u64, 0, 0);
}

fn fork() -> i64 {
    sys(FORK, 0, 0, 0)
}

/// Waits for child `pid`: its raw wait status.
fn wait(pid: i64) -> i32 {
    let mut status = 0i32;
    sys(WAIT4, pid as u64, &mut status as *mut i32 as u64, 0);
    status
}

fn exit(code: u64) -> ! {
    unsafe { syscall(EXIT, code, 0, 0, 0, 0, 0) };
    unreachable!()
}

/// One test's line, and the count of those that went wrong.
struct Lines(&'static str, u32);

impl Lines {
    fn say(&mut self, ok: bool, what: std::fmt::Arguments) {
        println!("{}: {what} ({})", self.0, yes(ok));
        self.1 += !ok as u32;
    }
}

static TID_SEEN: AtomicU64 = AtomicU64::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
static SPINS: AtomicU64 = AtomicU64::new(0);

extern "C" fn record_tid(_sig: i32) {
    TID_SEEN.store(sys(GETTID, 0, 0, 0) as u64, Ordering::SeqCst);
}

thread_local! {
    static MINE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Threads: what N8.1 and N8.2 run (case 4).
pub fn threads() -> ! {
    let mut l = Lines("threads", 0);

    let handles: Vec<_> =
        (0..8u64).map(|k| thread::spawn(move || (k * 100_000..(k + 1) * 100_000).sum::<u64>())).collect();
    let total: u64 = handles.into_iter().map(|h| h.join().unwrap()).sum();
    l.say(total == 319_999_600_000, format_args!("8 threads summed their parts: {total}"));

    let counter = Arc::new(Mutex::new(0u64));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let counter = counter.clone();
            thread::spawn(move || {
                for _ in 0..10_000 {
                    *counter.lock().unwrap() += 1;
                }
            })
        })
        .collect();
    handles.into_iter().for_each(|h| h.join().unwrap());
    let counted = *counter.lock().unwrap();
    l.say(counted == 80_000, format_args!("a mutex counted {counted} from 8 threads"));

    // A token goes round 8 threads 100 times, each waiting for its turn.
    let turn = Arc::new((Mutex::new(0usize), Condvar::new()));
    let handles: Vec<_> = (0..8usize)
        .map(|k| {
            let turn = turn.clone();
            thread::spawn(move || {
                let (lock, cv) = &*turn;
                let mut passes = 0;
                for _ in 0..100 {
                    let mut t = lock.lock().unwrap();
                    while *t % 8 != k {
                        t = cv.wait(t).unwrap();
                    }
                    *t += 1;
                    passes += 1;
                    cv.notify_all();
                }
                passes
            })
        })
        .collect();
    let passes: u32 = handles.into_iter().map(|h| h.join().unwrap()).sum();
    let at = *turn.0.lock().unwrap();
    l.say(passes == 800 && at == 800, format_args!("a condvar passed a token round 8 threads {} times", at / 8));

    let barrier = Arc::new(Barrier::new(4));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let barrier = barrier.clone();
            thread::spawn(move || (0..50).filter(|_| barrier.wait().is_leader()).count())
        })
        .collect();
    let leaders: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
    l.say(leaders == 50, format_args!("a barrier held 4 threads 50 times, one leader each time"));

    let (send, receive) = mpsc::channel::<u64>();
    let handles: Vec<_> = (0..4u64)
        .map(|k| {
            let send = send.clone();
            thread::spawn(move || {
                for i in 0..2500 {
                    send.send(k * 2500 + i).unwrap();
                }
            })
        })
        .collect();
    drop(send);
    let (count, sum) = receive.iter().fold((0u64, 0u64), |(c, s), v| (c + 1, s + v));
    handles.into_iter().for_each(|h| h.join().unwrap());
    l.say(count == 10_000 && sum == 49_995_000, format_args!("a channel carried {count} messages from 4 threads"));

    let handles: Vec<_> = (1..=6u64)
        .map(|k| {
            thread::spawn(move || {
                MINE.with(|m| m.set(k));
                thread::yield_now();
                sleep_ms(1);
                MINE.with(|m| m.get()) == k
            })
        })
        .collect();
    let own = handles.into_iter().map(|h| h.join().unwrap()).fold(true, |all, ok| all && ok);
    l.say(own && MINE.with(|m| m.get()) == 0, format_args!("each thread's thread-local was its own"));

    let word = AtomicU32::new(0);
    let limit = [0u64, 20_000_000];
    let r = unsafe { syscall(FUTEX, word.as_ptr() as u64, FUTEX_WAIT_PRIVATE, 0, limit.as_ptr() as u64, 0, 0) };
    l.say(r == ETIMEDOUT, format_args!("a futex wait with a time limit came back ETIMEDOUT"));

    // tgkill to one thread: its handler runs on that thread.
    let action = [record_tid as *const () as u64, 0x0400_0000, helix_restorer as *const () as u64, 0];
    unsafe { syscall(RT_SIGACTION, SIGUSR1, action.as_ptr() as u64, 0, 8, 0, 0) };
    let target = Arc::new(AtomicU64::new(0));
    let t2 = target.clone();
    let h = thread::spawn(move || {
        t2.store(sys(GETTID, 0, 0, 0) as u64, Ordering::SeqCst);
        while TID_SEEN.load(Ordering::SeqCst) == 0 {
            sleep_ms(1);
        }
    });
    while target.load(Ordering::SeqCst) == 0 {
        thread::yield_now();
    }
    let tid = target.load(Ordering::SeqCst);
    sys(TGKILL, sys(GETPID, 0, 0, 0) as u64, tid, SIGUSR1);
    h.join().unwrap();
    l.say(TID_SEEN.load(Ordering::SeqCst) == tid, format_args!("tgkill to a thread ran its handler on that thread"));

    // fork from a thread, while another one spins: the child goes alone.
    let spinner = thread::spawn(|| {
        while !STOP.load(Ordering::SeqCst) {
            SPINS.fetch_add(1, Ordering::SeqCst);
            thread::yield_now();
        }
    });
    while SPINS.load(Ordering::SeqCst) == 0 {
        thread::yield_now();
    }
    let forker = thread::spawn(|| {
        let child = fork();
        if child == 0 {
            let a = SPINS.load(Ordering::SeqCst);
            sleep_ms(20);
            let b = SPINS.load(Ordering::SeqCst);
            exit(if a == b { 0 } else { 1 });
        }
        wait(child)
    });
    let status = forker.join().unwrap();
    STOP.store(true, Ordering::SeqCst);
    spinner.join().unwrap();
    l.say(status == 0, format_args!("fork from a thread: the child went alone, with one thread"));

    // exit_group from a thread ends the process with its code.
    let child = fork();
    if child == 0 {
        for _ in 0..3 {
            thread::spawn(|| {
                loop {
                    sleep_ms(1000)
                }
            });
        }
        thread::spawn(|| {
            sleep_ms(10);
            std::process::exit(7)
        })
        .join()
        .ok();
        exit(99);
    }
    let status = wait(child);
    l.say(
        status == 7 << 8,
        format_args!("exit_group from a thread ended its process of 5 threads: exit {}", (status >> 8) & 0xff),
    );

    // SIGTERM to a process with 4 threads ends them all.
    let child = fork();
    if child == 0 {
        for _ in 0..3 {
            thread::spawn(|| {
                loop {
                    sleep_ms(1000)
                }
            });
        }
        loop {
            sleep_ms(1000);
        }
    }
    sleep_ms(20);
    sys(KILL, child as u64, SIGTERM, 0);
    let status = wait(child);
    l.say(status & 0x7f == 15, format_args!("SIGTERM ended a process of 4 threads: signal {}", status & 0x7f));

    std::process::exit(l.1 as i32)
}

const AF_UNIX: u64 = 1;
const AF_INET: u64 = 2;
const SOCK_STREAM: u64 = 1;
const CLOSE: u64 = 3;
const POLLIN: i16 = 1;

/// sendmsg of `data` with descriptor `fd` (SCM_RIGHTS) on socket `sock`.
fn send_fd(sock: i32, data: &[u8], fd: i32) -> i64 {
    let iov = [data.as_ptr() as u64, data.len() as u64];
    let mut control = [0u8; 24];
    control[..8].copy_from_slice(&20u64.to_le_bytes());
    control[8..12].copy_from_slice(&1i32.to_le_bytes()); // SOL_SOCKET
    control[12..16].copy_from_slice(&1i32.to_le_bytes()); // SCM_RIGHTS
    control[16..20].copy_from_slice(&fd.to_le_bytes());
    let mut msg = [0u64; 7];
    msg[2] = iov.as_ptr() as u64;
    msg[3] = 1;
    msg[4] = control.as_ptr() as u64;
    msg[5] = 24;
    sys(SENDMSG, sock as u64, msg.as_ptr() as u64, 0)
}

/// recvmsg on `sock` into `buf`: how many bytes, and the descriptor that came, if one did.
fn recv_fd(sock: i32, buf: &mut [u8]) -> (i64, Option<i32>) {
    let iov = [buf.as_mut_ptr() as u64, buf.len() as u64];
    let mut control = [0u8; 64];
    let mut msg = [0u64; 7];
    msg[2] = iov.as_ptr() as u64;
    msg[3] = 1;
    msg[4] = control.as_mut_ptr() as u64;
    msg[5] = 64;
    let n = sys(RECVMSG, sock as u64, msg.as_mut_ptr() as u64, 0);
    let used = msg[5] as usize;
    let fd = (used >= 20 && i32::from_le_bytes(control[12..16].try_into().unwrap()) == 1)
        .then(|| i32::from_le_bytes(control[16..20].try_into().unwrap()));
    (n, fd)
}

fn raw_pair() -> (i32, i32) {
    let mut sv = [0i32; 2];
    unsafe { syscall(SOCKETPAIR, AF_UNIX, SOCK_STREAM, 0, sv.as_mut_ptr() as u64, 0, 0) };
    (sv[0], sv[1])
}

/// Local sockets: what N8.3 runs (case 5).
pub fn sockets() -> ! {
    let mut l = Lines("sockets", 0);

    let (mut a, mut b) = UnixStream::pair().expect("socketpair");
    let pattern: Vec<u8> = (0..1u32 << 20).map(|i| (i * 7 + i / 251) as u8).collect();
    let sent = pattern.clone();
    let writer = thread::spawn(move || a.write_all(&sent).is_ok());
    let mut got = Vec::new();
    b.read_to_end(&mut got).ok();
    let wrote = writer.join().unwrap();
    l.say(wrote && got == pattern, format_args!("a stream socketpair carried 1 MiB between two threads, the same"));

    let (a, b) = UnixDatagram::pair().expect("socketpair");
    for n in [1usize, 10, 100] {
        a.send(&vec![n as u8; n]).ok();
    }
    let mut sizes = Vec::new();
    let mut buf = [0u8; 256];
    for _ in 0..3 {
        sizes.push(b.recv(&mut buf).unwrap_or(0));
    }
    l.say(sizes == [1, 10, 100], format_args!("a datagram socketpair kept 3 messages apart: {sizes:?} bytes"));

    let name = SocketAddr::from_abstract_name(b"helix-n8").unwrap();
    let listener = UnixListener::bind_addr(&name).expect("bind");
    let children: Vec<i64> = (0..3)
        .map(|k| {
            let child = fork();
            if child == 0 {
                let ok = UnixStream::connect_addr(&name).ok().is_some_and(|mut s| {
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
    l.say(served == 3, format_args!("a server with an abstract name accepted 3 clients, and echoed each ({served})"));

    let local = listener.local_addr().ok();
    let back = local.as_ref().and_then(|a| a.as_abstract_name()).map(|n| n.to_vec());
    l.say(back.as_deref() == Some(b"helix-n8"), format_args!("getsockname gave the name back"));

    let again = UnixListener::bind_addr(&name);
    l.say(
        again.as_ref().err().map(|e| e.kind()) == Some(std::io::ErrorKind::AddrInUse),
        format_args!("a second bind of the same name: EADDRINUSE"),
    );

    let nobody = SocketAddr::from_abstract_name(b"helix-n8-nobody").unwrap();
    let refused = UnixStream::connect_addr(&nobody);
    l.say(
        refused.as_ref().err().map(|e| e.kind()) == Some(std::io::ErrorKind::ConnectionRefused),
        format_args!("connecting to a name nobody listens on: ECONNREFUSED"),
    );

    // SCM_RIGHTS: a pipe's read end, sent to another process, which reads from it.
    let mut pipe = [0i32; 2];
    sys(PIPE, pipe.as_mut_ptr() as u64, 0, 0);
    let (s1, s2) = raw_pair();
    let child = fork();
    if child == 0 {
        // Its copies of the pipe go: the end it reads from comes by the socket.
        sys(3, pipe[0] as u64, 0, 0);
        sys(3, pipe[1] as u64, 0, 0);
        let mut buf = [0u8; 8];
        let (_, fd) = recv_fd(s2, &mut buf);
        let ok = fd.is_some_and(|fd| {
            let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
            let mut text = String::new();
            f.read_to_string(&mut text).is_ok() && text == "hola"
        });
        exit(if ok { 0 } else { 1 });
    }
    send_fd(s1, b"fd", pipe[0]);
    let mut w = unsafe { std::fs::File::from_raw_fd(pipe[1]) };
    w.write_all(b"hola").ok();
    drop(w);
    unsafe {
        drop(OwnedFd::from_raw_fd(pipe[0]));
    }
    l.say(
        wait(child) == 0,
        format_args!("SCM_RIGHTS: a pipe's read end, sent to another process, read \"hola\" there"),
    );

    // poll waits for the other end to write.
    let (p1, p2) = raw_pair();
    let child = fork();
    if child == 0 {
        sleep_ms(20);
        let mut s = unsafe { std::fs::File::from_raw_fd(p2) };
        s.write_all(b"x").ok();
        exit(0);
    }
    let mut pfd = [0u8; 8];
    pfd[..4].copy_from_slice(&p1.to_le_bytes());
    pfd[4..6].copy_from_slice(&POLLIN.to_le_bytes());
    let ready = sys(POLL, pfd.as_mut_ptr() as u64, 1, u64::MAX);
    let revents = i16::from_le_bytes([pfd[6], pfd[7]]);
    let mut s = unsafe { std::fs::File::from_raw_fd(p1) };
    let mut one = [0u8; 1];
    let read = s.read(&mut one).unwrap_or(0);
    wait(child);
    l.say(
        ready == 1 && revents & POLLIN != 0 && read == 1 && one[0] == b'x',
        format_args!("poll waited for the other end to write"),
    );

    let (mut a, mut b) = UnixStream::pair().expect("socketpair");
    a.write_all(b"fin").ok();
    a.shutdown(std::net::Shutdown::Write).ok();
    let mut got = Vec::new();
    b.read_to_end(&mut got).ok();
    l.say(got == b"fin", format_args!("shutdown of writing: the other end read to the end"));

    let (mut a, b) = UnixStream::pair().expect("socketpair");
    drop(b);
    let broken = a.write(b"x");
    l.say(
        broken.as_ref().err().map(|e| e.kind()) == Some(std::io::ErrorKind::BrokenPipe),
        format_args!("writing to a socket whose other end is gone: EPIPE"),
    );

    // SO_RCVTIMEO (docs/nucleo.md, N8's note of 2026-11-21): a read with nothing to read waits
    // 200 ms, then gives EAGAIN; getsockopt gives the 200 ms back.
    let (mut a, b) = UnixStream::pair().expect("socketpair");
    let limit = std::time::Duration::from_millis(200);
    let set = a.set_read_timeout(Some(limit)).is_ok();
    let back = a.read_timeout().ok().flatten();
    let start = std::time::Instant::now();
    let mut one = [0u8; 1];
    let gave = a.read(&mut one).err().map(|e| e.kind());
    let took = start.elapsed();
    drop(b);
    l.say(
        set && back == Some(limit)
            && gave == Some(std::io::ErrorKind::WouldBlock)
            && took >= limit
            && took < std::time::Duration::from_secs(2),
        format_args!("SO_RCVTIMEO of 200 ms: a read with nothing to read gave EAGAIN after 0.2 s and before 2 s, and getsockopt gave the 200 ms back"),
    );

    std::process::exit(l.1 as i32)
}

/// AF_INET and the families Hélix does not have (N8.4 c). Since hito N15 (the network, docs/
/// nucleo.md, R7) a socket(AF_INET, SOCK_STREAM) succeeds, as it does on Linux: it used to give
/// EAFNOSUPPORT because there was no network. AF_INET6 still gives EAFNOSUPPORT on Hélix (IPv6 is
/// what N15 does not cover). Since R1 (docs/ampliacion.md) netlink is there for NETLINK_ROUTE:
/// a stream of it gives ESOCKTNOSUPPORT, as on Linux, and a datagram socket opens. This runs only
/// on Hélix.
pub fn inet() -> ! {
    let mut wrong = 0;
    // AF_INET now opens, as Linux (N15 R7): a valid descriptor, closed again.
    let inet = sys(SOCKET, AF_INET, SOCK_STREAM, 0);
    println!("inet: socket(AF_INET): {inet}");
    if inet < 0 {
        wrong += 1;
    } else {
        sys(CLOSE, inet as u64, 0, 0);
    }
    // IPv6: still not here.
    let r = sys(SOCKET, 10, SOCK_STREAM, 0);
    println!("inet: socket(AF_INET6): {r}");
    wrong += (r != EAFNOSUPPORT) as i32;
    // Netlink (R1): no streams, as Linux (ESOCKTNOSUPPORT); NETLINK_ROUTE's datagrams open.
    let r = sys(SOCKET, 16, SOCK_STREAM, 0);
    println!("inet: socket(AF_NETLINK, SOCK_STREAM): {r}");
    wrong += (r != -94) as i32;
    let r = sys(SOCKET, 16, 2, 0);
    println!(
        "inet: socket(AF_NETLINK, SOCK_DGRAM, NETLINK_ROUTE): {}",
        if r >= 0 { "a descriptor".to_string() } else { r.to_string() }
    );
    if r < 0 {
        wrong += 1;
    } else {
        sys(CLOSE, r as u64, 0, 0);
    }
    std::process::exit(wrong)
}

/// `count` threads besides the main one, all making calls without end (N8.4 a: the kernel
/// freezes the process and counts).
pub fn spin(count: usize) -> ! {
    for _ in 0..count {
        thread::spawn(|| {
            loop {
                sys(GETPPID, 0, 0, 0);
            }
        });
    }
    loop {
        sys(GETPPID, 0, 0, 0);
    }
}

/// A thread that is not the main one opens /disk/etc/os-release (N8.4 b): exits with 0 if the
/// law answered EACCES.
pub fn law_thread() -> ! {
    let r = thread::spawn(|| sys(OPEN, c"/disk/etc/os-release".as_ptr() as u64, 0, 0)).join().unwrap();
    println!("law-thread: open from a thread: {r}");
    std::process::exit(if r == EACCES { 0 } else { 1 })
}

/// N8.6: cycles to create a thread and wait for it (1000, after 100), a round trip between two
/// threads by futex (10 000), and one of 8 bytes each way between two processes through a
/// socketpair (10 000, after 1000).
pub fn measure() {
    for _ in 0..100 {
        thread::spawn(|| ()).join().ok();
    }
    let t0 = cycles();
    for _ in 0..1000 {
        thread::spawn(|| ()).join().ok();
    }
    let spawn = (cycles() - t0) / 1000;

    let words = Arc::new([AtomicU32::new(0), AtomicU32::new(0)]);
    let w2 = words.clone();
    const ROUNDS: u32 = 10_000;
    let other = thread::spawn(move || {
        for i in 0..ROUNDS {
            while w2[0].load(Ordering::SeqCst) == i {
                unsafe { syscall(FUTEX, w2[0].as_ptr() as u64, FUTEX_WAIT_PRIVATE, i as u64, 0, 0, 0) };
            }
            w2[1].store(i + 1, Ordering::SeqCst);
            unsafe { syscall(FUTEX, w2[1].as_ptr() as u64, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0) };
        }
    });
    let t0 = cycles();
    for i in 0..ROUNDS {
        words[0].store(i + 1, Ordering::SeqCst);
        unsafe { syscall(FUTEX, words[0].as_ptr() as u64, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0) };
        while words[1].load(Ordering::SeqCst) == i {
            unsafe { syscall(FUTEX, words[1].as_ptr() as u64, FUTEX_WAIT_PRIVATE, i as u64, 0, 0, 0) };
        }
    }
    let futex = (cycles() - t0) / ROUNDS as u64;
    other.join().ok();

    let (a, b) = raw_pair();
    let child = fork();
    if child == 0 {
        sys(3, a as u64, 0, 0); // its copy of the other end goes, or it would never see the end
        let mut buf = [0u8; 8];
        loop {
            if sys(0, b as u64, buf.as_mut_ptr() as u64, 8) != 8 {
                exit(0);
            }
            let next = (u64::from_le_bytes(buf) + 1).to_le_bytes();
            sys(1, b as u64, next.as_ptr() as u64, 8);
        }
    }
    sys(3, b as u64, 0, 0);
    let ask = |i: u64| {
        let mut buf = [0u8; 8];
        sys(1, a as u64, i.to_le_bytes().as_ptr() as u64, 8);
        sys(0, a as u64, buf.as_mut_ptr() as u64, 8);
        u64::from_le_bytes(buf)
    };
    for i in 0..1000 {
        ask(i);
    }
    let t0 = cycles();
    let mut wrong = 0;
    for i in 0..10_000u64 {
        wrong += (ask(i) != i + 1) as u64;
    }
    let socket = if wrong == 0 { (cycles() - t0) / 10_000 } else { 0 };
    unsafe { drop(OwnedFd::from_raw_fd(a)) };
    wait(child);
    println!(
        "measure: a thread made and waited for {spawn} cycles; a futex round trip between two threads {futex}; an 8-byte round trip through a socketpair between two processes {socket}"
    );
}
