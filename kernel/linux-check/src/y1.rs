//! Y1 (docs/ampliacion.md), on Hélix and on Linux, by kernel/both.sh: `tty`, pseudo-terminals
//! and Linux's line discipline: the master and the slave, the slave's termios, the canonical and
//! the raw mode, output, a session with its controlling terminal and its jobs (^Z, ^C, a reader
//! in the background), the window's size, the master's close, and BusyBox's sh on a slave. Its
//! lines start with "Y1 ", and are the same on both.

use std::ffi::CString;
use std::io::Write;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::syscall;

const READ: u64 = 0;
const WRITE: u64 = 1;
const OPEN: u64 = 2;
const CLOSE: u64 = 3;
const POLL: u64 = 7;
const RT_SIGACTION: u64 = 13;
const IOCTL: u64 = 16;
const DUP2: u64 = 33;
const FORK: u64 = 57;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const SETPGID: u64 = 109;
const SETSID: u64 = 112;
const PIPE2: u64 = 293;

const O_RDWR: u64 = 2;
const O_NOCTTY: u64 = 0o400;
const O_NONBLOCK: u64 = 0o4000;

const TCGETS: u64 = 0x5401;
const TCSETS: u64 = 0x5402;
const TIOCGPGRP: u64 = 0x540f;
const TIOCSPGRP: u64 = 0x5410;
const TIOCGWINSZ: u64 = 0x5413;
const TIOCSWINSZ: u64 = 0x5414;
const TIOCGSID: u64 = 0x5429;
const TIOCGPTN: u64 = 0x8004_5430;
const TIOCSPTLCK: u64 = 0x4004_5431;

const SIG_IGN: u64 = 1;
const SA_SIGINFO: u64 = 4;
const SA_RESTORER: u64 = 0x0400_0000;
const SIGKILL: u64 = 9;
const SIGCONT: u64 = 18;
const SIGTTOU: u64 = 22;
const SIGWINCH: u64 = 28;
const WUNTRACED: u64 = 2;

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

fn open(path: &str, flags: u64) -> i64 {
    let c = CString::new(path).unwrap();
    sys(OPEN, c.as_ptr() as u64, flags, 0)
}

fn put(fd: i64, b: &[u8]) -> i64 {
    sys(WRITE, fd as u64, b.as_ptr() as u64, b.len() as u64)
}

/// Waits up to `ms` for `fd` to be readable, then reads what there is.
fn take(fd: i64, ms: i32) -> Result<Vec<u8>, i64> {
    let mut pfd = [fd as u32 as u64 | 1 << 32];
    let ready = sys(POLL, pfd.as_mut_ptr() as u64, 1, ms as u64);
    if ready <= 0 {
        return Ok(Vec::new());
    }
    let mut buf = [0u8; 4096];
    let n = sys(READ, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64);
    if n < 0 { Err(n) } else { Ok(buf[..n as usize].to_vec()) }
}

/// Everything readable on `fd` until it is quiet for `ms`.
fn take_all(fd: i64, ms: i32) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok(more) = take(fd, ms) {
        if more.is_empty() {
            break;
        }
        out.extend(more);
    }
    out
}

/// Bytes as a line can say them: \r, \n, \t, and \xNN for the rest that is not printable.
fn esc(b: &[u8]) -> String {
    let mut s = String::new();
    for &c in b {
        match c {
            b'\r' => s += "\\r",
            b'\n' => s += "\\n",
            b'\t' => s += "\\t",
            b'\\' => s += "\\\\",
            0x20..=0x7e => s.push(c as char),
            _ => s += &format!("\\x{c:02x}"),
        }
    }
    s
}

fn termios(fd: i64) -> Result<[u8; 36], i64> {
    let mut t = [0u8; 36];
    match sys(IOCTL, fd as u64, TCGETS, t.as_mut_ptr() as u64) {
        0 => Ok(t),
        e => Err(e),
    }
}

fn word(t: &[u8; 36], i: usize) -> u32 {
    u32::from_le_bytes(t[i * 4..i * 4 + 4].try_into().unwrap())
}

fn set_word(t: &mut [u8; 36], i: usize, v: u32) {
    t[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn fork() -> i64 {
    let _ = std::io::stdout().flush();
    sys(FORK, 0, 0, 0)
}

fn wait(pid: i64, options: u64) -> i32 {
    let mut status = 0i32;
    sys(WAIT4, pid as u64, &mut status as *mut i32 as u64, options);
    status
}

/// A new master, its slave unlocked: (master, the slave's path).
fn pair() -> (i64, String) {
    let m = open("/dev/ptmx", O_RDWR | O_NOCTTY);
    let mut n = 0u32;
    sys(IOCTL, m as u64, TIOCGPTN, &mut n as *mut u32 as u64);
    let zero = 0i32;
    sys(IOCTL, m as u64, TIOCSPTLCK, &zero as *const i32 as u64);
    (m, format!("/dev/pts/{n}"))
}

static WINCH: AtomicU64 = AtomicU64::new(0);

extern "C" fn on_winch(sig: i32, _info: *const u8, _context: *const u8) {
    WINCH.store(sig as u64, Ordering::SeqCst);
}

fn action(sig: u64, handler: u64) {
    let flags = if handler > 1 { SA_SIGINFO | SA_RESTORER } else { 0 };
    let action = [handler, flags, crate::helix_restorer as *const () as u64, 0];
    unsafe { syscall(RT_SIGACTION, sig, action.as_ptr() as u64, 0, 8, 0, 0) };
}

pub fn tty() {
    basics();
    session();
    shell();
    println!("Y1 end");
}

fn basics() {
    let m = open("/dev/ptmx", O_RDWR | O_NOCTTY);
    println!("Y1 ptmx: {}", if m >= 0 { "ok".to_string() } else { m.to_string() });
    let mut n = u32::MAX;
    sys(IOCTL, m as u64, TIOCGPTN, &mut n as *mut u32 as u64);
    println!("Y1 its number: {n}");
    let name = format!("/dev/pts/{n}");
    println!("Y1 its slave while locked: {}", open(&name, O_RDWR | O_NOCTTY));
    let zero = 0i32;
    println!("Y1 TIOCSPTLCK 0: {}", sys(IOCTL, m as u64, TIOCSPTLCK, &zero as *const i32 as u64));
    let s = open(&name, O_RDWR | O_NOCTTY);
    println!("Y1 then it opens: {}", s >= 0);
    match std::fs::metadata(&name) {
        Ok(md) => println!(
            "Y1 stat of the slave: a character device {}, {}:{}",
            md.file_type().is_char_device(),
            md.rdev() >> 8 & 0xfff,
            md.rdev() & 0xff
        ),
        Err(e) => println!("Y1 stat of the slave: {e}"),
    }
    let m2 = open("/dev/ptmx", O_RDWR | O_NOCTTY);
    let mut n2 = u32::MAX;
    sys(IOCTL, m2 as u64, TIOCGPTN, &mut n2 as *mut u32 as u64);
    println!("Y1 a second ptmx: {n2}");
    sys(CLOSE, m2 as u64, 0, 0);
    let original = termios(s).unwrap_or([0; 36]);
    println!(
        "Y1 the slave's termios: iflag {:#x} oflag {:#x} cflag {:#x} lflag {:#x} line {} cc {:?}",
        word(&original, 0),
        word(&original, 1),
        word(&original, 2),
        word(&original, 3),
        original[16],
        &original[17..36]
    );
    let mut fds = [0i32; 2];
    sys(PIPE2, fds.as_mut_ptr() as u64, 0, 0);
    println!("Y1 TCGETS on a pipe: {:?}", termios(fds[0] as i64).err());

    // The canonical mode: what the slave reads, and the echo the master reads back.
    for (said, what) in [
        (&b"hola\r"[..], "a line"),
        (b"ab\x7fc\r", "one letter erased"),
        (b"zz\x15ok\r", "the line killed"),
        (b"uno dos\x17tres\r", "a word erased"),
        (b"\x16\x03\r", "a ^C quoted with ^V"),
    ] {
        put(m, said);
        let read = take(s, 1000).unwrap_or_default();
        let echo = take_all(m, 200);
        println!("Y1 canonical, {what}: the slave reads \"{}\", the echo is \"{}\"", esc(&read), esc(&echo));
    }
    put(m, b"\x04");
    let mut buf = [0u8; 64];
    let mut pfd = [s as u32 as u64 | 1 << 32];
    sys(POLL, pfd.as_mut_ptr() as u64, 1, 1000);
    println!("Y1 ^D on an empty line: {} bytes", sys(READ, s as u64, buf.as_mut_ptr() as u64, 64));
    put(m, b"abc\x04");
    let read = take(s, 1000).unwrap_or_default();
    println!("Y1 ^D after abc: \"{}\", the echo \"{}\"", esc(&read), esc(&take_all(m, 200)));
    put(m, b"abc");
    sleep_ms(100);
    let mut queued = 0i32;
    sys(IOCTL, s as u64, 0x541b, &mut queued as *mut i32 as u64);
    println!("Y1 FIONREAD with half a line: {queued}");
    put(m, b"\r");
    take(s, 1000).ok();
    take_all(m, 200);

    // The output.
    put(s, b"a\nb");
    println!("Y1 the slave writes a\\nb, the master reads \"{}\"", esc(&take_all(m, 200)));

    // The raw mode.
    let mut raw = original;
    // cfmakeraw: IGNBRK BRKINT PARMRK ISTRIP INLCR IGNCR ICRNL IXON out; OPOST out; ECHO ECHONL
    // ICANON ISIG IEXTEN out; CSIZE PARENB out, CS8 in.
    let (iflag, oflag, cflag, lflag) = (word(&raw, 0), word(&raw, 1), word(&raw, 2), word(&raw, 3));
    set_word(&mut raw, 0, iflag & !(0x1 | 0x2 | 0x8 | 0x20 | 0x40 | 0x80 | 0x100 | 0x400));
    set_word(&mut raw, 1, oflag & !0x1);
    set_word(&mut raw, 3, lflag & !(0x8 | 0x40 | 0x2 | 0x1 | 0x8000));
    set_word(&mut raw, 2, (cflag & !(0x30 | 0x100)) | 0x30);
    raw[17 + 6] = 1; // VMIN
    raw[17 + 5] = 0; // VTIME
    println!("Y1 cfmakeraw, TCSETS: {}", sys(IOCTL, s as u64, TCSETS, raw.as_ptr() as u64));
    put(m, b"x\r");
    let read = take(s, 1000).unwrap_or_default();
    println!("Y1 raw: the slave reads \"{}\", the echo \"{}\"", esc(&read), esc(&take_all(m, 200)));
    put(s, b"a\nb");
    println!("Y1 raw: the slave writes a\\nb, the master reads \"{}\"", esc(&take_all(m, 200)));
    raw[17 + 6] = 0;
    sys(IOCTL, s as u64, TCSETS, raw.as_ptr() as u64);
    println!("Y1 raw, VMIN 0 and VTIME 0 with nothing there: {}", sys(READ, s as u64, buf.as_mut_ptr() as u64, 64));
    sys(IOCTL, s as u64, TCSETS, original.as_ptr() as u64);
    sys(CLOSE, s as u64, 0, 0);
    sys(CLOSE, m as u64, 0, 0);
}

/// What the session's leader tells the test, a line at a time, through a pipe.
fn tell(fd: i64, line: &str) {
    put(fd, format!("{line}\n").as_bytes());
}

/// The next line the leader told, waiting up to 5 s.
fn told(fd: i64, pending: &mut Vec<u8>) -> String {
    for _ in 0..50 {
        if let Some(i) = pending.iter().position(|&c| c == b'\n') {
            let line = String::from_utf8_lossy(&pending[..i]).into_owned();
            pending.drain(..=i);
            return line;
        }
        pending.extend(take(fd, 100).unwrap_or_default());
    }
    String::from("(nothing)")
}

/// A session's leader, as a shell is: its terminal of control, a job in the foreground stopped
/// by ^Z and ended by ^C, a job in the background stopped when it reads, the window's size, and
/// its end when the master closes.
fn session() {
    let (m, name) = pair();
    let mut fds = [0i32; 2];
    sys(PIPE2, fds.as_mut_ptr() as u64, O_NONBLOCK, 0);
    let (report, say) = (fds[0] as i64, fds[1] as i64);
    let leader = fork();
    if leader == 0 {
        // Not its master: the master hangs up only when no one holds it.
        sys(CLOSE, m as u64, 0, 0);
        sys(CLOSE, report as u64, 0, 0);
        lead(&name, say);
        sys(EXIT, 0, 0, 0);
    }
    let mut pending = Vec::new();
    println!("Y1 {}", told(report, &mut pending));
    println!("Y1 {}", told(report, &mut pending));
    println!("Y1 {}", told(report, &mut pending));
    // The job is in the foreground: ^Z.
    put(m, b"\x1a");
    println!("Y1 {}", told(report, &mut pending));
    println!("Y1 {}", told(report, &mut pending));
    put(m, b"\x03");
    println!("Y1 {}", told(report, &mut pending));
    println!("Y1 the echo of ^Z and ^C: \"{}\"", esc(&take_all(m, 300)));
    println!("Y1 {}", told(report, &mut pending));
    // Once it has its SIGWINCH handler, the size.
    println!("Y1 {}", told(report, &mut pending));
    let size = [24u16, 80, 0, 0];
    sys(IOCTL, m as u64, TIOCSWINSZ, size.as_ptr() as u64);
    println!("Y1 {}", told(report, &mut pending));
    println!("Y1 {}", told(report, &mut pending));
    sleep_ms(200);
    sys(CLOSE, say as u64, 0, 0);
    sys(CLOSE, m as u64, 0, 0);
    println!("Y1 the master closed: the leader ended with status {:#x}", wait(leader, 0));
}

fn lead(name: &str, say: i64) {
    let me = std::process::id() as i64;
    sys(SETSID, 0, 0, 0);
    let s = open(name, O_RDWR);
    let mut sid = 0i32;
    sys(IOCTL, s as u64, TIOCGSID, &mut sid as *mut i32 as u64);
    let tty = open("/dev/tty", O_RDWR);
    tell(
        say,
        &format!(
            "the leader opened its slave: TIOCGSID is its session {}, /dev/tty opens {}",
            sid as i64 == me,
            tty >= 0
        ),
    );
    let mut pgrp = 0i32;
    sys(IOCTL, s as u64, TIOCGPGRP, &mut pgrp as *mut i32 as u64);
    tell(say, &format!("the group in the foreground is the leader's: {}", pgrp as i64 == me));
    // A shell's way: it ignores SIGTTOU, to give the terminal to its jobs.
    action(SIGTTOU, SIG_IGN);
    let job = fork();
    if job == 0 {
        sys(SETPGID, 0, 0, 0);
        loop {
            sleep_ms(1000);
        }
    }
    sys(SETPGID, job as u64, job as u64, 0);
    let fg = job as i32;
    let given = sys(IOCTL, s as u64, TIOCSPGRP, &fg as *const i32 as u64);
    tell(say, &format!("a job in the foreground: TIOCSPGRP {given}"));
    tell(say, &format!("^Z: the job's status {:#x}", wait(job, WUNTRACED)));
    sys(KILL, job as u64, SIGCONT, 0);
    sys(IOCTL, s as u64, TIOCSPGRP, &fg as *const i32 as u64);
    tell(say, "fg: SIGCONT and TIOCSPGRP");
    tell(say, &format!("^C: the job's status {:#x}", wait(job, WUNTRACED)));
    // A job in the background that reads.
    let own = me as i32;
    sys(IOCTL, s as u64, TIOCSPGRP, &own as *const i32 as u64);
    let reader = fork();
    if reader == 0 {
        sys(SETPGID, 0, 0, 0);
        let mut b = [0u8; 8];
        sys(READ, s as u64, b.as_mut_ptr() as u64, 8);
        sys(EXIT, 7, 0, 0);
    }
    sys(SETPGID, reader as u64, reader as u64, 0);
    tell(say, &format!("a job in the background that reads: its status {:#x}", wait(reader, WUNTRACED)));
    sys(KILL, reader as u64, SIGKILL, 0);
    wait(reader, 0);
    // The window's size.
    action(SIGWINCH, on_winch as *const () as u64);
    tell(say, "ready for the size");
    for _ in 0..50 {
        if WINCH.load(Ordering::SeqCst) != 0 {
            break;
        }
        sleep_ms(100);
    }
    let mut size = [0u16; 4];
    sys(IOCTL, s as u64, TIOCGWINSZ, size.as_mut_ptr() as u64);
    tell(say, &format!("SIGWINCH {}, TIOCGWINSZ {}x{}", WINCH.load(Ordering::SeqCst), size[0], size[1]));
    // It waits, not reading: Linux's pty_close wakes a reader of the slave before the hangup's
    // SIGHUP, and on one CPU that reader leaves its read with EIO first.
    tell(say, "the leader waits until its terminal hangs up");
    loop {
        sleep_ms(1000);
    }
}

/// BusyBox's sh, interactive on a slave: what it writes, byte for byte.
fn shell() {
    let (m, name) = pair();
    let sh = fork();
    if sh == 0 {
        sys(CLOSE, m as u64, 0, 0);
        sys(SETSID, 0, 0, 0);
        let s = open(&name, O_RDWR);
        for fd in 0..3 {
            sys(DUP2, s as u64, fd, 0);
        }
        let path = CString::new("/usr/bin/busybox").unwrap();
        let args = [CString::new("sh").unwrap(), CString::new("-i").unwrap()];
        let argv = [args[0].as_ptr(), args[1].as_ptr(), std::ptr::null()];
        let env: Vec<CString> =
            ["PS1=$ ", "TERM=dumb", "HOME=/", "PATH=/usr/bin:/bin"].iter().map(|e| CString::new(*e).unwrap()).collect();
        let envp = [env[0].as_ptr(), env[1].as_ptr(), env[2].as_ptr(), env[3].as_ptr(), std::ptr::null()];
        sys(EXECVE, path.as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64);
        sys(EXIT, 1, 0, 0);
    }
    let mut said = take_all(m, 1000);
    put(m, b"echo $((6*7))\r");
    said.extend(take_all(m, 1000));
    put(m, b"exit\r");
    said.extend(take_all(m, 1000));
    let status = wait(sh, 0);
    println!("Y1 sh said: \"{}\"", esc(&said));
    println!("Y1 sh: 42 in it {}, ended with status {status:#x}", String::from_utf8_lossy(&said).contains("42"));
    sys(CLOSE, m as u64, 0, 0);
}
