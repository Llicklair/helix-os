//! helix-launch (mejora 9, docs/nucleo.md): Hélix's service manager, as macOS's launchd. It
//! reads the services of /etc/helix/services, one a line:
//!
//! ```text
//! NAME on-demand SOCKET PROGRAM ARGUMENTS...   # started by the first connection to SOCKET
//! NAME keep-alive PROGRAM ARGUMENTS...         # always running: started again when it ends
//! ```
//!
//! An on-demand service's socket (AF_UNIX, a stream) is open and listening from the start, and
//! nobody serves it until a connection waits: then the service starts, and gets the socket as
//! systemd's socket activation hands it, the contract Linux daemons already speak
//! (LISTEN_FDS=1, LISTEN_PID its process number, descriptor 3). While it runs this manager
//! does not look at its socket; when it ends, it looks again, and what arrived meanwhile waits
//! in the socket's queue. No service starts twice within THROTTLE. The state goes to
//! STATE after every change. With SIGTERM, every service gets SIGTERM (and SIGKILL after 1 s),
//! the sockets go, and it ends with 0.

use std::arch::asm;
use std::ffi::CString;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SERVICES: &str = "/etc/helix/services";
const STATE: &str = "/tmp/servicios/estado";
/// The least time between two starts of one service (launchd's ThrottleInterval: 10 s).
const THROTTLE: Duration = Duration::from_secs(1);
/// How long services have to end after SIGTERM, before SIGKILL.
const GRACE: Duration = Duration::from_secs(1);

unsafe fn syscall(n: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

const FORK: u64 = 57;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const DUP2: u64 = 33;
const FCNTL: u64 = 72;
const F_SETFD: u64 = 2;
const GETPID: u64 = 39;
const POLL: u64 = 7;
const RT_SIGACTION: u64 = 13;
const SIGKILL: u64 = 9;
const SIGTERM: u64 = 15;
const WNOHANG: u64 = 1;

static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: i32) {
    TERM.store(true, Ordering::SeqCst);
}

// Where a handler returns: rt_sigreturn, as a C library's restorer.
std::arch::global_asm!(".globl launch_restorer", "launch_restorer:", "mov eax, 15", "syscall", "ud2");
unsafe extern "C" {
    fn launch_restorer();
}

enum How {
    OnDemand { path: String, listener: UnixListener },
    KeepAlive,
}

struct Service {
    name: String,
    how: How,
    argv: Vec<CString>,
    pid: Option<i64>,
    starts: u64,
    /// The last code it ended with (128 and the signal, if a signal ended it).
    last: Option<i64>,
    last_start: Option<Instant>,
}

impl Service {
    /// Whether it may start now: none within THROTTLE of the last.
    fn may_start(&self, now: Instant) -> bool {
        self.last_start.is_none_or(|t| now.duration_since(t) >= THROTTLE)
    }
}

/// The services of `text`, their sockets made and listening.
fn read_services(text: &str) -> Result<Vec<Service>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let bad = |why: &str| format!("{SERVICES}: line {}: {why}", i + 1);
        let (name, how, program) = match words.as_slice() {
            [name, "on-demand", path, program @ ..] if !program.is_empty() => {
                if let Some(dir) = std::path::Path::new(path).parent() {
                    std::fs::create_dir_all(dir).map_err(|e| bad(&format!("{path}: {e}")))?;
                }
                let _ = std::fs::remove_file(path);
                let listener = UnixListener::bind(path).map_err(|e| bad(&format!("{path}: {e}")))?;
                (*name, How::OnDemand { path: path.to_string(), listener }, program)
            }
            [name, "keep-alive", program @ ..] if !program.is_empty() => (*name, How::KeepAlive, program),
            _ => return Err(bad("expected `NAME on-demand SOCKET PROGRAM...` or `NAME keep-alive PROGRAM...`")),
        };
        let argv = program.iter().map(|w| CString::new(*w).unwrap()).collect();
        out.push(Service { name: name.to_string(), how, argv, pid: None, starts: 0, last: None, last_start: None });
    }
    Ok(out)
}

/// Starts `s`: fork, its socket at descriptor 3 if it has one, and execve.
fn start(s: &mut Service, now: Instant) {
    let mut env: Vec<CString> = vec![CString::new("PATH=/bin:/usr/bin").unwrap(), CString::new("HOME=/").unwrap()];
    let socket = match &s.how {
        How::OnDemand { listener, .. } => Some(listener.as_raw_fd()),
        How::KeepAlive => None,
    };
    let pid = unsafe { syscall(FORK, 0, 0, 0, 0) };
    if pid == 0 {
        // The child: as systemd hands a socket to the service it activates.
        if let Some(fd) = socket {
            let me = unsafe { syscall(GETPID, 0, 0, 0, 0) };
            env.push(CString::new("LISTEN_FDS=1").unwrap());
            env.push(CString::new(format!("LISTEN_PID={me}")).unwrap());
            env.push(CString::new(format!("LISTEN_FDNAMES={}", s.name)).unwrap());
            // Descriptor 3 kept through execve: dup2 leaves FD_CLOEXEC as it was when the
            // socket already is 3 (std opens it with SOCK_CLOEXEC), so it is cleared after.
            unsafe {
                syscall(DUP2, fd as u64, 3, 0, 0);
                syscall(FCNTL, 3, F_SETFD, 0, 0);
            }
        }
        let mut argv: Vec<*const u8> = s.argv.iter().map(|a| a.as_ptr() as *const u8).collect();
        argv.push(std::ptr::null());
        let mut envp: Vec<*const u8> = env.iter().map(|e| e.as_ptr() as *const u8).collect();
        envp.push(std::ptr::null());
        unsafe {
            syscall(EXECVE, s.argv[0].as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64, 0);
            syscall(EXIT, 127, 0, 0, 0);
        }
    }
    if pid > 0 {
        s.pid = Some(pid);
        s.starts += 1;
        s.last_start = Some(now);
        println!("helix-launch: {} started (process {pid}, start {})", s.name, s.starts);
    } else {
        println!("helix-launch: {} could not start: fork gave {pid}", s.name);
        s.last_start = Some(now);
    }
}

/// The state of every service, to STATE: a line of the time since the manager started, then
/// one a service: its name, whether it waits or runs, its process number, how many times it
/// started, its last code, and when it last started (ms since the manager did).
fn write_state(services: &[Service], began: Instant) {
    let ms = |t: Option<Instant>| t.map_or(String::from("-"), |t| t.duration_since(began).as_millis().to_string());
    let mut text = format!("helix-launch {} ms\n", began.elapsed().as_millis());
    for s in services {
        let state = if s.pid.is_some() { "corre" } else { "espera" };
        let pid = s.pid.map_or(String::from("-"), |p| p.to_string());
        let last = s.last.map_or(String::from("-"), |c| c.to_string());
        text += &format!("{} {state} {pid} {} {last} {}\n", s.name, s.starts, ms(s.last_start));
    }
    let _ = std::fs::write(STATE, text);
}

/// The services that ended: their code noted, and whether any did.
fn reap(services: &mut [Service]) -> bool {
    let mut any = false;
    loop {
        let mut status = 0i32;
        let pid = unsafe { syscall(WAIT4, u64::MAX, &mut status as *mut i32 as u64, WNOHANG, 0) };
        if pid <= 0 {
            return any;
        }
        let code = if status & 0x7f == 0 { ((status >> 8) & 0xff) as i64 } else { 128 + (status & 0x7f) as i64 };
        if let Some(s) = services.iter_mut().find(|s| s.pid == Some(pid)) {
            s.pid = None;
            s.last = Some(code);
            println!("helix-launch: {} ended with {code} (process {pid})", s.name);
            any = true;
        }
    }
}

/// SIGTERM: every service stopped, its socket gone, and the end.
fn stop(services: &mut [Service], began: Instant) -> ! {
    for s in services.iter() {
        if let Some(pid) = s.pid {
            unsafe { syscall(KILL, pid as u64, SIGTERM, 0, 0) };
        }
    }
    let asked = Instant::now();
    while services.iter().any(|s| s.pid.is_some()) {
        reap(services);
        if asked.elapsed() > GRACE {
            for s in services.iter() {
                if let Some(pid) = s.pid {
                    unsafe { syscall(KILL, pid as u64, SIGKILL, 0, 0) };
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for s in services.iter() {
        if let How::OnDemand { path, .. } = &s.how {
            let _ = std::fs::remove_file(path);
        }
    }
    write_state(services, began);
    println!("helix-launch: stopped");
    std::process::exit(0);
}

fn main() {
    let began = Instant::now();
    let action =
        [on_term as *const () as u64, 0x0400_0000 /* SA_RESTORER */, launch_restorer as *const () as u64, 0];
    unsafe { syscall(RT_SIGACTION, SIGTERM, action.as_ptr() as u64, 0, 8) };
    let text = match std::fs::read_to_string(SERVICES) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("helix-launch: {SERVICES}: {e}");
            std::process::exit(1);
        }
    };
    let mut services = match read_services(&text) {
        Ok(s) => s,
        Err(why) => {
            eprintln!("helix-launch: {why}");
            std::process::exit(1);
        }
    };
    let _ = std::fs::create_dir_all("/tmp/servicios");
    write_state(&services, began);
    loop {
        if TERM.load(Ordering::SeqCst) {
            stop(&mut services, began);
        }
        let mut changed = reap(&mut services);
        let now = Instant::now();
        // The keep-alive ones that are not running, once their interval is over.
        for s in services.iter_mut() {
            if matches!(s.how, How::KeepAlive) && s.pid.is_none() && s.may_start(now) {
                start(s, now);
                changed = true;
            }
        }
        if changed {
            write_state(&services, began);
        }
        // The sockets of the on-demand ones that are not running: a connection waiting starts
        // its service (once its interval is over).
        let mut fds: Vec<[i32; 2]> = Vec::new();
        let mut whose: Vec<usize> = Vec::new();
        for (i, s) in services.iter().enumerate() {
            if let How::OnDemand { listener, .. } = &s.how
                && s.pid.is_none()
                && s.may_start(now)
            {
                fds.push([listener.as_raw_fd(), 1]); // struct pollfd: POLLIN
                whose.push(i);
            }
        }
        let n = unsafe { syscall(POLL, fds.as_mut_ptr() as u64, fds.len() as u64, 50, 0) };
        if n > 0 {
            let now = Instant::now();
            for (k, fd) in fds.iter().enumerate() {
                if fd[1] >> 16 != 0 {
                    start(&mut services[whose[k]], now);
                    changed = true;
                }
            }
            if changed {
                write_state(&services, began);
            }
        }
    }
}
