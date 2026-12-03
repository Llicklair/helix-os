//! helix-launch (mejora 9, docs/nucleo.md): Hélix's service manager, as macOS's launchd. It
//! reads the services of /etc/helix/services, and of every file in /etc/helix/services.d
//! (ampliacion.md, S1), one a line:
//!
//! ```text
//! NAME on-demand SOCKET PROGRAM ARGUMENTS...   # started by the first connection to SOCKET
//! NAME keep-alive PROGRAM ARGUMENTS...         # always running: started again when it ends
//! ```
//!
//! An on-demand service's socket is open and listening from the start, and nobody serves it
//! until a connection waits: then the service starts, and gets the socket as systemd's socket
//! activation hands it, the contract Linux daemons already speak (LISTEN_FDS=1, LISTEN_PID its
//! process number, descriptor 3). SOCKET is a path (AF_UNIX, a stream), or `tcp:127.0.0.1:PORT`
//! (S1: only that address, never one another machine reaches). While it runs this manager
//! does not look at its socket; when it ends, it looks again, and what arrived meanwhile waits
//! in the socket's queue. No service starts twice within THROTTLE. The state goes to STATE
//! after every change. With SIGTERM, every service gets SIGTERM (and SIGKILL after 1 s), the
//! sockets go, and it ends with 0.
//!
//! S1: what each service writes (its standard output and error) goes to LOGS/NAME.log, and
//! `helix-launchctl` asks this manager, on CONTROL, one line each: `list`, `status NAME`,
//! `start NAME` (now, and again as before) and `stop NAME` (SIGTERM, and not again until
//! `start`).
//!
//! ampliacion.md, B1: in the system boot the kernel starts it with `--desktop`, and it also reads
//! every file of /etc/helix/desktop.d. A line may say its service's environment before its program
//! (`NAME=VALUE` words), and a third way to start, for the desktop:
//!
//! ```text
//! NAME desktop [NAME=VALUE...] PROGRAM ARGUMENTS...   # kept alive, but not forever
//! ```
//!
//! If one of them ends three times in a row (without running a minute in between), every `desktop`
//! service is stopped and held, why goes to DESKTOP_FAILED, and the kernel is asked to bring the
//! terminal (helix-term, console 2) to the front, which says it on the screen.

use std::arch::asm;
use std::ffi::CString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SERVICES: &str = "/etc/helix/services";
const SERVICES_D: &str = "/etc/helix/services.d";
const STATE: &str = "/tmp/servicios/estado";
/// S1: where it is asked (helix-launchctl), and where the services' logs go.
const RUN: &str = "/tmp/helix";
const CONTROL: &str = "/tmp/helix/launch.sock";
const LOGS: &str = "/tmp/helix/log";
/// B1: the system boot's desktop services, and where it says why the desktop could not start.
const DESKTOP_D: &str = "/etc/helix/desktop.d";
const DESKTOP_FAILED: &str = "/tmp/helix/desktop.failed";
/// A `desktop` service that runs this long has not failed to start.
const HEALTHY: Duration = Duration::from_secs(60);
const GIVE_UP_AFTER: u32 = 3;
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

const OPEN: u64 = 2;
const POLL: u64 = 7;
const IOCTL: u64 = 16;
const RT_SIGACTION: u64 = 13;
const DUP2: u64 = 33;
const GETPID: u64 = 39;
const FORK: u64 = 57;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const FCNTL: u64 = 72;
const F_SETFD: u64 = 2;
const SIGKILL: u64 = 9;
const SIGTERM: u64 = 15;
const WNOHANG: u64 = 1;
const O_WRONLY_CREAT_APPEND: u64 = 0o1 | 0o100 | 0o2000;

static TERM: AtomicBool = AtomicBool::new(false);
/// B1: the services' logs, readable by all, but in the system boot only by the system's account:
/// what the desktop's services say is about the people who use it.
static PRIVATE_LOGS: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: i32) {
    TERM.store(true, Ordering::SeqCst);
}

// Where a handler returns: rt_sigreturn, as a C library's restorer.
std::arch::global_asm!(".globl launch_restorer", "launch_restorer:", "mov eax, 15", "syscall", "ud2");
unsafe extern "C" {
    fn launch_restorer();
}

/// An on-demand service's socket, listening.
enum Listener {
    Unix { path: String, listener: UnixListener },
    Tcp { listener: TcpListener },
}

impl Listener {
    fn fd(&self) -> i32 {
        match self {
            Listener::Unix { listener, .. } => listener.as_raw_fd(),
            Listener::Tcp { listener } => listener.as_raw_fd(),
        }
    }

    fn says(&self) -> String {
        match self {
            Listener::Unix { path, .. } => path.clone(),
            Listener::Tcp { listener } => listener.local_addr().map_or(String::from("tcp:?"), |a| format!("tcp:{a}")),
        }
    }
}

enum How {
    OnDemand(Listener),
    KeepAlive,
    /// B1: kept alive, until it ends GIVE_UP_AFTER times in a row.
    Desktop,
}

struct Service {
    name: String,
    how: How,
    argv: Vec<CString>,
    /// B1: what its line adds to its environment (`NAME=VALUE`).
    env: Vec<CString>,
    /// Where its standard output and error go.
    log: CString,
    /// B1: how many times in a row it ended without running HEALTHY.
    fails: u32,
    pid: Option<i64>,
    starts: u64,
    /// The last code it ended with (128 and the signal, if a signal ended it).
    last: Option<i64>,
    last_start: Option<Instant>,
    /// Stopped by `helix-launchctl stop`: not started again until `start`.
    held: bool,
}

impl Service {
    /// Whether it may start now: not held, and none within THROTTLE of the last.
    fn may_start(&self, now: Instant) -> bool {
        !self.held && self.last_start.is_none_or(|t| now.duration_since(t) >= THROTTLE)
    }

    fn state(&self) -> &'static str {
        match (self.pid.is_some(), self.held) {
            (true, _) => "running",
            (false, true) => "stopped",
            (false, false) => "waiting",
        }
    }
}

/// The socket of an on-demand service: a path, or `tcp:127.0.0.1:PORT`.
fn listen(socket: &str) -> Result<Listener, String> {
    if let Some(address) = socket.strip_prefix("tcp:") {
        let port = address.strip_prefix("127.0.0.1:").ok_or("tcp only at 127.0.0.1, never another address")?;
        let port: u16 = port.parse().map_err(|_| format!("{socket}: not a port"))?;
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("{socket}: {e}"))?;
        return Ok(Listener::Tcp { listener });
    }
    if let Some(dir) = std::path::Path::new(socket).parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{socket}: {e}"))?;
    }
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket).map_err(|e| format!("{socket}: {e}"))?;
    Ok(Listener::Unix { path: socket.to_string(), listener })
}

/// The services of `text` (from file `file`), their sockets made and listening.
fn read_services(file: &str, text: &str, out: &mut Vec<Service>) -> Result<(), String> {
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let bad = |why: &str| format!("{file}: line {}: {why}", i + 1);
        let (name, how, program) = match words.as_slice() {
            [name, "on-demand", socket, program @ ..] if !program.is_empty() => {
                (*name, How::OnDemand(listen(socket).map_err(|e| bad(&e))?), program)
            }
            [name, "keep-alive", program @ ..] if !program.is_empty() => (*name, How::KeepAlive, program),
            [name, "desktop", program @ ..] if !program.is_empty() => (*name, How::Desktop, program),
            _ => return Err(bad("expected `NAME on-demand SOCKET PROGRAM...` or `NAME keep-alive PROGRAM...`")),
        };
        // B1: its environment, before its program.
        let set = program.iter().take_while(|w| w.contains('=') && !w.starts_with('/')).count();
        let (env, program) = program.split_at(set);
        if program.is_empty() {
            return Err(bad("no program after the environment"));
        }
        if out.iter().any(|s| s.name == *name) {
            return Err(bad(&format!("a second service named {name}")));
        }
        let argv = program.iter().map(|w| CString::new(*w).unwrap()).collect();
        let log = CString::new(format!("{LOGS}/{name}.log")).unwrap();
        out.push(Service {
            name: name.to_string(),
            how,
            argv,
            env: env.iter().map(|w| CString::new(*w).unwrap()).collect(),
            log,
            fails: 0,
            pid: None,
            starts: 0,
            last: None,
            last_start: None,
            held: false,
        });
    }
    Ok(())
}

/// Every service: /etc/helix/services, then each file of /etc/helix/services.d, by name; and with
/// `desktop` (B1), each of /etc/helix/desktop.d.
fn all_services(desktop: bool) -> Result<Vec<Service>, String> {
    let mut out = Vec::new();
    let text = std::fs::read_to_string(SERVICES).map_err(|e| format!("{SERVICES}: {e}"))?;
    read_services(SERVICES, &text, &mut out)?;
    let folders: &[&str] = if desktop { &[SERVICES_D, DESKTOP_D] } else { &[SERVICES_D] };
    for folder in folders {
        if let Ok(dir) = std::fs::read_dir(folder) {
            let mut files: Vec<_> = dir.flatten().map(|e| e.path()).collect();
            files.sort();
            for file in files {
                let name = file.display().to_string();
                let text = std::fs::read_to_string(&file).map_err(|e| format!("{name}: {e}"))?;
                read_services(&name, &text, &mut out)?;
            }
        }
    }
    Ok(out)
}

/// Starts `s`: fork, its log at descriptors 1 and 2, its socket at descriptor 3 if it has one,
/// and execve.
fn start(s: &mut Service, now: Instant) {
    let mut env: Vec<CString> = vec![CString::new("PATH=/bin:/usr/bin").unwrap(), CString::new("HOME=/").unwrap()];
    env.extend(s.env.iter().cloned());
    let socket = match &s.how {
        How::OnDemand(listener) => Some(listener.fd()),
        How::KeepAlive | How::Desktop => None,
    };
    let pid = unsafe { syscall(FORK, 0, 0, 0, 0) };
    if pid == 0 {
        // The child: what it writes goes to its log (if the log cannot be opened, where the
        // manager's goes).
        let mode = if PRIVATE_LOGS.load(Ordering::SeqCst) { 0o600 } else { 0o644 };
        let log = unsafe { syscall(OPEN, s.log.as_ptr() as u64, O_WRONLY_CREAT_APPEND, mode, 0) };
        if log >= 0 {
            unsafe {
                syscall(DUP2, log as u64, 1, 0, 0);
                syscall(DUP2, log as u64, 2, 0, 0);
            }
        }
        // As systemd hands a socket to the service it activates.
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
/// started, its last code, and when it last started (ms since the manager did). The words are
/// mejora 9's, in Spanish: its boot test reads them.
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
            // B1: a desktop service that did not run a minute has failed once more.
            if matches!(s.how, How::Desktop) {
                let ran = s.last_start.map_or(Duration::ZERO, |t| t.elapsed());
                s.fails = if ran >= HEALTHY { 1 } else { s.fails + 1 };
            }
        }
    }
}

/// B1: if a desktop service has ended GIVE_UP_AFTER times in a row, every desktop service is
/// stopped and held, why goes to DESKTOP_FAILED, and the terminal comes to the front.
fn give_up_if_failing(services: &mut [Service]) -> bool {
    let Some(i) = services.iter().position(|s| matches!(s.how, How::Desktop) && !s.held && s.fails >= GIVE_UP_AFTER)
    else {
        return false;
    };
    let (name, program, last) = {
        let s = &services[i];
        (s.name.clone(), s.argv[0].to_string_lossy().into_owned(), s.last.unwrap_or(0))
    };
    let log = std::fs::read_to_string(format!("{LOGS}/{name}.log")).unwrap_or_default();
    let words = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("(nothing)").to_string();
    for s in services.iter_mut().filter(|s| matches!(s.how, How::Desktop)) {
        s.held = true;
        if let Some(pid) = s.pid {
            unsafe { syscall(KILL, pid as u64, SIGTERM, 0, 0) };
        }
    }
    let why = format!(
        "The desktop could not start: {name} ({program}) ended {GIVE_UP_AFTER} times in a row, the last time with {last}.\nIts last words: {words}\nThe terminal is here instead. Ctrl+Alt+F1 goes back to the desktop if it starts again.\n"
    );
    let _ = std::fs::write(DESKTOP_FAILED, &why);
    print!("helix-launch: {why}");
    // HELIX_CONSOLE_SHOW 2, on /dev/fb0: the kernel lets the system's account.
    let fb = CString::new("/dev/fb0").unwrap();
    let fd = unsafe { syscall(OPEN, fb.as_ptr() as u64, 2, 0, 0) };
    let shown = if fd >= 0 { unsafe { syscall(IOCTL, fd as u64, 0x48c2, 2, 0) } } else { fd };
    println!(
        "helix-launch: the terminal to the front: {}",
        if shown == 0 { "done".into() } else { format!("error {}", -shown) }
    );
    true
}

/// What comes after every service is stopped: the end of helix-launch, or (E1) the machine's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Then {
    End,
    PowerOff,
    Reboot,
}

/// Linux's reboot(2): its magic numbers and its orders (E1: the kernel lets the system's manager).
const REBOOT: u64 = 169;
const MAGIC1: u64 = 0xfee1_dead;
const MAGIC2: u64 = 672_274_793;
const POWER_OFF: u64 = 0x4321_fedc;
const RESTART: u64 = 0x0123_4567;
/// Linux's sync(2). On Hélix it takes the data volume's layer to its disk (mejora 7).
const SYNC: u64 = 162;

/// SIGTERM: every service stopped, its socket gone, and the end; or, for `helix-launchctl
/// poweroff` and `reboot` (E1), the machine powers off or starts again.
fn stop(services: &mut [Service], began: Instant, then: Then) -> ! {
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
        if let How::OnDemand(Listener::Unix { path, .. }) = &s.how {
            let _ = std::fs::remove_file(path);
        }
    }
    let _ = std::fs::remove_file(CONTROL);
    write_state(services, began);
    if then == Then::End {
        println!("helix-launch: stopped");
        std::process::exit(0);
    }
    let (order, what) = if then == Then::PowerOff { (POWER_OFF, "powering off") } else { (RESTART, "rebooting") };
    // N14.8: as Linux's managers do, the disks before the machine. reboot(2) saves nothing, and
    // what the services wrote since the data volume's last commit would be lost.
    unsafe { syscall(SYNC, 0, 0, 0, 0) };
    println!("helix-launch: every service stopped and the disks synced; {what}");
    let r = unsafe { syscall(REBOOT, MAGIC1, MAGIC2, order, 0) };
    eprintln!("helix-launch: reboot: error {r}");
    std::process::exit(1);
}

/// One service, as `list` and `status` say it: its name, its state, its process, its starts,
/// its last code, and how it starts.
fn describe(s: &Service) -> String {
    let pid = s.pid.map_or(String::from("-"), |p| p.to_string());
    let last = s.last.map_or(String::from("-"), |c| c.to_string());
    let how = match &s.how {
        How::OnDemand(l) => format!("on-demand {}", l.says()),
        How::KeepAlive => String::from("keep-alive"),
        How::Desktop => String::from("desktop"),
    };
    format!("{} {} {pid} {} {last} {how}\n", s.name, s.state(), s.starts)
}

/// Whether something to read waits on descriptor `fd` within `ms`.
fn readable(fd: i32, ms: i32) -> bool {
    let mut pfd = [fd, 1]; // struct pollfd: the fd, then events (POLLIN) and revents
    let n = unsafe { syscall(POLL, pfd.as_mut_ptr() as u64, 1, ms as u64, 0) };
    n > 0 && (pfd[1] >> 16) & 1 != 0
}

/// One request of helix-launchctl: its line, and the answer. Gives whether the state changed.
fn control(mut stream: UnixStream, services: &mut [Service], began: Instant) -> bool {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < 256 && readable(stream.as_raw_fd(), 1000) {
        match stream.read(&mut byte) {
            Ok(1) if byte[0] != b'\n' => line.push(byte[0]),
            _ => break,
        }
    }
    let line = String::from_utf8_lossy(&line).into_owned();
    let words: Vec<&str> = line.split_whitespace().collect();
    let now = Instant::now();
    let mut changed = false;
    let mut then = None;
    let answer = match words.as_slice() {
        ["poweroff"] => {
            then = Some(Then::PowerOff);
            String::from("ok: every service stops, then the machine powers off\n")
        }
        ["reboot"] => {
            then = Some(Then::Reboot);
            String::from("ok: every service stops, then the machine starts again\n")
        }
        ["list"] => services.iter().map(describe).collect::<String>(),
        ["status", name] => match services.iter().find(|s| s.name == *name) {
            Some(s) => describe(s),
            None => format!("error: no service {name}\n"),
        },
        ["start", name] => match services.iter_mut().find(|s| s.name == *name) {
            Some(s) if s.pid.is_some() => format!("ok: {name} runs already (process {})\n", s.pid.unwrap_or(0)),
            Some(s) => {
                s.held = false;
                start(s, now);
                changed = true;
                match s.pid {
                    Some(pid) => format!("ok: {name} started (process {pid})\n"),
                    None => format!("error: {name} could not start\n"),
                }
            }
            None => format!("error: no service {name}\n"),
        },
        ["stop", name] => match services.iter_mut().find(|s| s.name == *name) {
            Some(s) => {
                s.held = true;
                changed = true;
                match s.pid {
                    Some(pid) => {
                        unsafe { syscall(KILL, pid as u64, SIGTERM, 0, 0) };
                        format!("ok: {name} stopped (SIGTERM to process {pid})\n")
                    }
                    None => format!("ok: {name} stopped (it was not running)\n"),
                }
            }
            None => format!("error: no service {name}\n"),
        },
        _ => String::from("error: list, status NAME, start NAME, stop NAME, poweroff or reboot\n"),
    };
    let _ = stream.write_all(answer.as_bytes());
    if let Some(then) = then {
        drop(stream);
        stop(services, began, then);
    }
    if changed {
        write_state(services, began);
    }
    changed
}

fn main() {
    let began = Instant::now();
    let action =
        [on_term as *const () as u64, 0x0400_0000 /* SA_RESTORER */, launch_restorer as *const () as u64, 0];
    unsafe { syscall(RT_SIGACTION, SIGTERM, action.as_ptr() as u64, 0, 8) };
    let _ = std::fs::create_dir_all(LOGS);
    let desktop = std::env::args().nth(1).as_deref() == Some("--desktop");
    let _ = std::fs::remove_file(DESKTOP_FAILED);
    if desktop {
        use std::os::unix::fs::PermissionsExt;
        PRIVATE_LOGS.store(true, Ordering::SeqCst);
        let _ = std::fs::set_permissions(LOGS, std::fs::Permissions::from_mode(0o700));
    }
    let mut services = match all_services(desktop) {
        Ok(s) => s,
        Err(why) => {
            eprintln!("helix-launch: {why}");
            std::process::exit(1);
        }
    };
    let _ = std::fs::remove_file(CONTROL);
    let controller = match UnixListener::bind(CONTROL) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("helix-launch: {CONTROL}: {e}");
            std::process::exit(1);
        }
    };
    let _ = std::fs::create_dir_all(RUN);
    let _ = std::fs::create_dir_all("/tmp/servicios");
    write_state(&services, began);
    loop {
        if TERM.load(Ordering::SeqCst) {
            stop(&mut services, began, Then::End);
        }
        let mut changed = reap(&mut services);
        changed |= give_up_if_failing(&mut services);
        let now = Instant::now();
        // The keep-alive ones that are not running, once their interval is over.
        for s in services.iter_mut() {
            if matches!(s.how, How::KeepAlive | How::Desktop) && s.pid.is_none() && s.may_start(now) {
                start(s, now);
                changed = true;
            }
        }
        if changed {
            write_state(&services, began);
        }
        // The control socket, and the sockets of the on-demand ones that are not running: a
        // connection waiting starts its service (once its interval is over).
        let mut fds: Vec<[i32; 2]> = vec![[controller.as_raw_fd(), 1]]; // struct pollfd: POLLIN
        let mut whose: Vec<usize> = Vec::new();
        for (i, s) in services.iter().enumerate() {
            if let How::OnDemand(listener) = &s.how
                && s.pid.is_none()
                && s.may_start(now)
            {
                fds.push([listener.fd(), 1]);
                whose.push(i);
            }
        }
        let n = unsafe { syscall(POLL, fds.as_mut_ptr() as u64, fds.len() as u64, 50, 0) };
        if n > 0 {
            let now = Instant::now();
            let mut changed = false;
            for (k, fd) in fds.iter().enumerate().skip(1) {
                if fd[1] >> 16 != 0 {
                    start(&mut services[whose[k - 1]], now);
                    changed = true;
                }
            }
            if changed {
                write_state(&services, began);
            }
            if fds[0][1] >> 16 != 0
                && let Ok((stream, _)) = controller.accept()
            {
                control(stream, &mut services, began);
            }
        }
    }
}
