//! helix-session (docs/ampliacion.md, L1): Hélix's session manager. A service of the system boot
//! (kernel/desktop.d/escritorio), of the system's account, helix-system, which is not a person.
//! In three parts:
//!
//! - **the manager** (no arguments): waits for helix-display's socket, shows the greeter (`serve.py
//!   --greeter` and helix-kiosk, both its own), and when the greeter asks it to let someone in,
//!   makes the child that enters; then waits for that session to end, and shows the greeter again;
//! - **the child that enters**: writes the name and the password to /dev/helix/login (U1); if
//!   they are right the kernel has made it that person, and it becomes the session
//!   (`helix-session --session NAME`); if not, it ends with 1, and the greeter says so;
//! - **the session** (`--session NAME`, the person's): leads a G1 session of its own, starts the
//!   desktop's server (serve.py, its settings in ~/.config/helix-desktop) and the kiosk, keeps
//!   them, and on logout (from serve.py, or SIGTERM) ends every process of the person
//!   (kill(-1, ...), which reaches only theirs) and itself. Before the server, the person's
//!   session bus (O1, bus.rs), whose address goes to everything the session starts;
//! - **the bus alone** (`--bus`): that same bus, without a session, for kernel/o1-steps.sh.
//!
//! helix-display's socket is in a folder only the system's account reaches: the manager makes each
//! connection and hands it to the session (descriptor 4, WAYLAND_SOCKET for the kiosk); the session
//! asks for more on its link with the manager (descriptor 3, `wayland\n`, the answer with
//! SCM_RIGHTS), and serve.py asks the session the same way on its own link (HELIX_SESSION_FD:
//! `wayland\n`, `logout\n`). Each server gets a new secret (HELIX_SESSION_TOKEN), so that no other
//! process of the machine can talk to it on 127.0.0.1.

mod bus;
mod sys;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DISPLAY: &str = "/tmp/helix/display/wayland-0";
/// C1: helix-display's control socket, next to its display socket (the session asks `ctl`).
const CTL: &str = "/tmp/helix/display/helix-display.ctl";
/// helix-sound's socket (D4, S2): the system account's; a session gets a connection to it.
const SOUND: &str = "/tmp/helix/sound.sock";
const RUN: &str = "/tmp/helix/session";
const GREETER_SOCKET: &str = "/tmp/helix/session/greeter.sock";
const UI: &str = "/usr/share/helix/ui/serve.py";
const PYTHON: &str = "/usr/bin/python3.12";
const KIOSK: &str = "/usr/bin/helix-kiosk";
const ME: &str = "/usr/bin/helix-session";
const ORIGIN: &str = "http://127.0.0.1:8090";
const PORT: u16 = 8090;
/// What Hélix's rules ask of WebKit (kernel/desktop.sh, hito N13): no JIT, Mesa's softpipe, Skia
/// on one thread of the CPU, no DMA-BUF nor compositing, no GStreamer plugins: the same as
/// kernel/n13-steps.sh's (ampliacion.md, Z1).
const KIOSK_ENV: [(&str, &str); 9] = [
    ("JSC_useJIT", "0"),
    ("GALLIUM_DRIVER", "softpipe"),
    ("DRAW_USE_LLVM", "0"),
    ("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1"),
    ("WEBKIT_SKIA_CPU_PAINTING_THREADS", "0"),
    ("WEBKIT_DISABLE_DMABUF_RENDERER", "1"),
    ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
    ("GST_PLUGIN_SYSTEM_PATH_1_0", "/nonexistent"),
    // GTK on Wayland with the connection it is given (WAYLAND_SOCKET), and no WAYLAND_DISPLAY.
    ("GDK_BACKEND", "wayland"),
];
/// How many times the session starts its server or its kiosk again before it ends itself.
const RESTARTS: u32 = 3;
/// O1: what the session's programs of GNOME get (docs/ampliacion.md): no accessibility bus yet
/// (GTK 4's GTK_A11Y, GTK 3's NO_AT_BRIDGE), GLib's own settings in the home (no dconf service),
/// and GTK 4 painting with cairo (no GL).
const SESSION_ENV: [(&str, &str); 4] =
    [("GTK_A11Y", "none"), ("NO_AT_BRIDGE", "1"), ("GSETTINGS_BACKEND", "keyfile"), ("GSK_RENDERER", "cairo")];
/// The zone of a session whose person did not choose one (S2 keeps theirs in
/// ~/.config/helix/timezone), and the greeter's: kernel/desktop.sh's.
const ZONE: &str = "Europe/Madrid";

fn say(text: &str) {
    println!("helix-session: {text}");
    let _ = std::io::stdout().flush();
}

/// A person's line of /etc/passwd: (uid, gid, full name, home, shell).
fn account(name: &str) -> Option<(u32, u32, String, String, String)> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 7 && f[0] == name).then(|| {
            let full = f[4].split(',').next().unwrap_or("").to_string();
            (f[2].parse().unwrap_or(0), f[3].parse().unwrap_or(0), full, f[5].to_string(), f[6].to_string())
        })
    })
}

/// Waits at most `secs` for something to listen on 127.0.0.1:8090, while `child` runs.
fn wait_port(child: &mut Child, secs: u64) -> Result<(), String> {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if TcpStream::connect(("127.0.0.1", PORT)).is_ok() {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("it ended before it listened ({status})"));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(format!("nothing listened on {PORT} in {secs} s"))
}

/// SIGTERM to `child`, and SIGKILL if it has not ended in 3 s.
fn stop(child: &mut Child) {
    sys::kill(child.id() as i64, sys::SIGTERM);
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A connection to helix-display, as a descriptor a program started now inherits.
fn display() -> Result<(UnixStream, RawFd), String> {
    connection(DISPLAY)
}

/// A connection to the socket at `path`, and a copy of its descriptor.
fn connection(path: &str) -> Result<(UnixStream, RawFd), String> {
    let s = UnixStream::connect(path).map_err(|e| format!("{path}: {e}"))?;
    let kept = sys::dup(s.as_raw_fd());
    Ok((s, kept))
}

/// The kiosk, showing `url`, on the display connection `wayland` (inherited), with `env`.
fn kiosk(url: &str, wayland: RawFd, env: &[(&str, String)], out: Stdio) -> Result<Child, String> {
    let mut c = Command::new(KIOSK);
    c.env_clear().envs(KIOSK_ENV).env("PATH", "/usr/bin:/bin").env("HELIX_SHELL", url);
    c.env("WAYLAND_SOCKET", wayland.to_string());
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdout(out).spawn().map_err(|e| format!("{KIOSK}: {e}"))
}

/// A line from `s`, waiting at most `ms`; None at the end, or with nothing in time.
fn line(s: &mut UnixStream, ms: i32) -> Option<String> {
    let mut got = Vec::new();
    let mut byte = [0u8; 1];
    let until = Instant::now() + Duration::from_millis(ms.max(0) as u64);
    while got.len() < 4096 {
        let left = until.saturating_duration_since(Instant::now()).as_millis() as i32;
        if sys::poll(&[(s.as_raw_fd(), sys::POLLIN)], left)[0] == 0 {
            return None;
        }
        match s.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => return Some(String::from_utf8_lossy(&got).into_owned()),
            Ok(1) => got.push(byte[0]),
            _ => return None,
        }
    }
    None
}

// --- The manager ------------------------------------------------------------------------------

/// Someone who entered: their name, their session's process, and its link.
struct Entered {
    name: String,
    pid: i64,
    link: UnixStream,
}

enum Login {
    Wrong,
    In(Entered),
}

/// Makes the child that enters as `name` with `password`; it becomes the session if they are
/// right.
fn enter(name: &str, password: &str) -> Result<Login, String> {
    if name.is_empty() || name.contains(['\n', ':', '/']) || password.contains('\n') {
        return Ok(Login::Wrong);
    }
    let (link, theirs) = UnixStream::pair().map_err(|e| format!("socketpair: {e}"))?;
    let way = UnixStream::connect(DISPLAY).map_err(|e| format!("{DISPLAY}: {e}"))?;
    // Everything the child needs, made before fork.
    let asked = format!("{name}\n{password}\n").into_bytes();
    let program = std::ffi::CString::new(ME).unwrap();
    let argv = [program.clone(), std::ffi::CString::new("--session").unwrap(), std::ffi::CString::new(name).unwrap()];
    let envp = [std::ffi::CString::new("PATH=/usr/bin:/bin").unwrap()];
    let login = std::ffi::CString::new("/dev/helix/login").unwrap();
    let pid = sys::fork();
    if pid == 0 {
        let fd = unsafe { sys::syscall(2, login.as_ptr() as u64, sys::O_WRONLY, 0, 0) };
        if fd < 0 {
            sys::exit(2);
        }
        let wrote = sys::write(fd as RawFd, &asked);
        if wrote == -sys::EACCES {
            sys::exit(1);
        } else if wrote < 0 {
            sys::exit(2);
        }
        // The person now: the session, with its link at 3 and its display at 4 (first out of the
        // way of both, so that neither is lost).
        let (l, w) = (sys::dup_above(theirs.as_raw_fd(), 10), sys::dup_above(way.as_raw_fd(), 10));
        sys::dup2_kept(l, 3);
        sys::dup2_kept(w, 4);
        sys::execve(&program, &argv, &envp);
        sys::exit(127);
    }
    drop(theirs);
    drop(way);
    if pid < 0 {
        return Err(format!("fork: error {}", -pid));
    }
    let mut link = link;
    let began = Instant::now();
    loop {
        if let Some((_, code)) = sys::reaped(pid) {
            return match code {
                1 => {
                    say(&format!("login {name}: wrong in {} ms", began.elapsed().as_millis()));
                    Ok(Login::Wrong)
                }
                c => Err(format!("the child that enters ended with {c}")),
            };
        }
        match line(&mut link, 200) {
            Some(l) if l == "entered" => return Ok(Login::In(Entered { name: name.to_string(), pid, link })),
            Some(other) => say(&format!("login {name}: the session said {other:?}")),
            None => {}
        }
        if began.elapsed() > Duration::from_secs(120) {
            sys::kill(pid, sys::SIGKILL);
            return Err("the child that enters did not answer in 120 s".into());
        }
    }
}

/// The greeter's two programs.
struct Greeter {
    server: Child,
    kiosk: Child,
    kiosk_out: std::process::ChildStdout,
    kiosk_said: Vec<u8>,
    kiosk_starts: u32,
    token: String,
}

impl Greeter {
    fn start(home: &str) -> Result<Greeter, String> {
        let token = sys::random_hex(16);
        let mut server = Command::new(PYTHON)
            .args(["-u", UI, "--greeter", "--greeter-socket", GREETER_SOCKET, "--port", "8090"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("HELIX_SESSION_TOKEN", &token)
            .spawn()
            .map_err(|e| format!("{PYTHON}: {e}"))?;
        if let Err(why) = wait_port(&mut server, 600) {
            stop(&mut server);
            return Err(format!("the greeter's server: {why}"));
        }
        let (kiosk, kiosk_out) = Greeter::kiosk(home, &token)?;
        Ok(Greeter { server, kiosk, kiosk_out, kiosk_said: Vec::new(), kiosk_starts: 1, token })
    }

    fn kiosk(home: &str, token: &str) -> Result<(Child, std::process::ChildStdout), String> {
        let (way, kept) = display()?;
        let url = format!("{ORIGIN}/greeter.html?token={token}");
        let env = [("HOME", home.to_string()), ("XDG_RUNTIME_DIR", format!("{RUN}/run")), ("TZ", ZONE.to_string())];
        let mut child = kiosk(&url, kept, &env, Stdio::piped());
        sys::close(kept);
        drop(way);
        let out = child.as_mut().ok().and_then(|c| c.stdout.take()).ok_or("the kiosk's output")?;
        let fd = out.as_raw_fd();
        unsafe { sys::syscall(72, fd as u64, 4, 0o4000, 0) }; // F_SETFL O_NONBLOCK
        Ok((child?, out))
    }

    /// What the kiosk said since last time, passed on; true once it said the greeter is loaded.
    fn heard(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut loaded = false;
        while let Ok(n) = self.kiosk_out.read(&mut buf) {
            if n == 0 {
                break;
            }
            self.kiosk_said.extend_from_slice(&buf[..n]);
        }
        while let Some(at) = self.kiosk_said.iter().position(|&c| c == b'\n') {
            let l: Vec<u8> = self.kiosk_said.drain(..=at).collect();
            let l = String::from_utf8_lossy(&l);
            print!("{l}");
            // The kiosk says "shell loaded:" for its error page too (N13): only the page itself counts.
            loaded |= l.contains("shell loaded: http://127.0.0.1:8090/");
        }
        let _ = std::io::stdout().flush();
        loaded
    }

    fn stop(mut self) {
        stop(&mut self.kiosk);
        stop(&mut self.server);
    }
}

/// One request of the greeter's server: `login\nNAME\nPASSWORD\n`; its answer `ok`, `wrong` or
/// `error WHY`, and who entered, if someone did.
fn request(mut stream: UnixStream) -> Option<Entered> {
    let what = line(&mut stream, 5000);
    let (name, password) = (line(&mut stream, 5000), line(&mut stream, 5000));
    let (Some("login"), Some(name), Some(password)) = (what.as_deref(), name, password) else {
        let _ = stream.write_all(b"error not a login\n");
        return None;
    };
    match enter(&name, &password) {
        Ok(Login::Wrong) => {
            let _ = stream.write_all(b"wrong\n");
            None
        }
        Ok(Login::In(e)) => {
            let _ = stream.write_all(b"ok\n");
            Some(e)
        }
        Err(why) => {
            say(&format!("login {name}: {why}"));
            let _ = stream.write_all(format!("error {why}\n").as_bytes());
            None
        }
    }
}

/// The greeter, until someone enters.
fn greeter(listener: &UnixListener) -> Result<Entered, String> {
    let home = format!("{RUN}/home");
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&home);
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(format!("{RUN}/run"));
    let mut g = Greeter::start(&home)?;
    let mut shown = false;
    loop {
        let got = sys::poll(&[(listener.as_raw_fd(), sys::POLLIN), (g.kiosk_out.as_raw_fd(), sys::POLLIN)], 500);
        if got[1] != 0 && g.heard() && !shown {
            say("greeter shown");
            shown = true;
        }
        if let Ok(Some(status)) = g.server.try_wait() {
            let _ = g.kiosk.kill();
            return Err(format!("the greeter's server ended ({status})"));
        }
        if let Ok(Some(status)) = g.kiosk.try_wait() {
            if g.kiosk_starts >= RESTARTS {
                stop(&mut g.server);
                return Err(format!("the greeter's kiosk ended {RESTARTS} times, the last {status}"));
            }
            say(&format!("the greeter's kiosk ended ({status}); again"));
            let (kiosk, out) = Greeter::kiosk(&home, &g.token)?;
            (g.kiosk, g.kiosk_out, g.kiosk_starts, shown) = (kiosk, out, g.kiosk_starts + 1, false);
        }
        if got[0] != 0
            && let Ok((stream, _)) = listener.accept()
            && let Some(entered) = request(stream)
        {
            g.stop();
            return Ok(entered);
        }
    }
}

/// What a session may ask of the system's services, whose sockets are the system's account's and
/// no person's (L1's design, 2026-11-14): the socket, if this line may go there. Only powering
/// off or rebooting of helix-launch (never stopping a service), and helix-time's lines (S2's).
/// The sound is not a line (HVOL is binary, HSND samples): it goes as a connection (`sound`).
fn brokered(service: &str, line: &str) -> Option<&'static str> {
    if line.is_empty() || line.len() > 200 || line.contains(['\n', '\0']) {
        return None;
    }
    match service {
        "launch" if line == "poweroff" || line == "reboot" => Some("/tmp/helix/launch.sock"),
        "time" => Some("/tmp/helix/time.sock"),
        _ => None,
    }
}

/// The line, to its service, as the system's account; what the service answers (64 KiB at most,
/// until it closes or 3 s go by).
fn broker(service: &str, line: &str) -> Vec<u8> {
    let Some(path) = brokered(service, line) else { return b"error not something a session may ask".to_vec() };
    let mut s = match UnixStream::connect(path) {
        Ok(s) => s,
        Err(e) => return format!("error {path}: {e}").into_bytes(),
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    if s.write_all(format!("{line}\n").as_bytes()).is_err() {
        return format!("error {path}: could not write").into_bytes();
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while out.len() < 65_536 {
        match s.read(&mut buf) {
            Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
    out
}

/// `answer N\n` and N bytes.
fn answer(to: &mut UnixStream, bytes: &[u8]) {
    let _ = to.write_all(format!("answer {}\n", bytes.len()).as_bytes());
    let _ = to.write_all(bytes);
}

/// The N bytes after an `answer N` line, waiting at most 10 s.
fn answered(from: &mut UnixStream) -> Option<Vec<u8>> {
    let n: usize = line(from, 10_000)?.strip_prefix("answer ")?.parse().ok()?;
    let mut out = vec![0u8; n.min(65_536)];
    let mut at = 0;
    while at < out.len() {
        if sys::poll(&[(from.as_raw_fd(), sys::POLLIN)], 10_000)[0] == 0 {
            return None;
        }
        match from.read(&mut out[at..]) {
            Ok(k) if k > 0 => at += k,
            _ => return None,
        }
    }
    Some(out)
}

/// A session, until it ends: what it asks on its link is served meanwhile.
fn session(mut e: Entered) {
    say(&format!("session {} started (process {})", e.name, e.pid));
    let _ = e.link.write_all(b"go\n");
    loop {
        if let Some((_, code)) = sys::reaped(e.pid) {
            say(&format!("session {} ended ({code})", e.name));
            return;
        }
        match line(&mut e.link, 500) {
            Some(l) if l == "wayland" || l == "ctl" || l == "sound" => {
                let path = match l.as_str() {
                    "ctl" => CTL,
                    "sound" => SOUND,
                    _ => DISPLAY,
                };
                let sent = match connection(path) {
                    Ok((way, kept)) => {
                        let n = sys::send_fd(e.link.as_raw_fd(), b"ok\n", way.as_raw_fd());
                        sys::close(kept);
                        n
                    }
                    Err(why) => {
                        say(&why);
                        let _ = e.link.write_all(b"no\n");
                        0
                    }
                };
                if sent < 0 {
                    say(&format!("session {}: a display connection could not be passed (error {})", e.name, -sent));
                }
            }
            Some(l) if l == "ready" => say(&format!("session {} ready", e.name)),
            // Only the session there is (one at a time: the one at the screen) asks.
            Some(l) if l.starts_with("ask ") => {
                let (service, what) = l[4..].split_once(' ').unwrap_or((&l[4..], ""));
                let got = broker(service, what);
                say(&format!("session {} asked {service} {what:?}: {} bytes", e.name, got.len()));
                answer(&mut e.link, &got);
            }
            Some(other) => say(&format!("session {} said {other:?}", e.name)),
            None => {}
        }
    }
}

fn manager() -> ! {
    say(&format!("the session manager, as uid {}", sys::getuid()));
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(RUN);
    let _ = std::fs::set_permissions(RUN, std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::remove_file(GREETER_SOCKET);
    let listener = match UnixListener::bind(GREETER_SOCKET) {
        Ok(l) => l,
        Err(e) => {
            say(&format!("{GREETER_SOCKET}: {e}"));
            std::process::exit(1);
        }
    };
    let mut waited = 0;
    while UnixStream::connect(DISPLAY).is_err() {
        if waited % 60 == 0 {
            say(&format!("waiting for the display ({DISPLAY})"));
        }
        waited += 1;
        std::thread::sleep(Duration::from_secs(1));
    }
    say("the display is there");
    loop {
        match greeter(&listener) {
            Ok(entered) => session(entered),
            Err(why) => {
                // helix-launch starts it again; three in a row, and the terminal says why (B1).
                say(&format!("the greeter could not be shown: {why}"));
                std::process::exit(1);
            }
        }
    }
}

// --- The session (the person's) -------------------------------------------------------------

/// SIGTERM to every process of this person but this one, SIGKILL after 2 s to those left, and
/// the end (L1: logging out).
fn log_out(children: &mut [&mut Option<Child>]) -> ! {
    say("session: logging out");
    sys::kill(-1, sys::SIGTERM);
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until && sys::kill(-1, 0) == 0 {
        while sys::reaped(-1).is_some() {}
        std::thread::sleep(Duration::from_millis(50));
    }
    sys::kill(-1, sys::SIGKILL);
    std::thread::sleep(Duration::from_millis(200));
    for c in children.iter_mut() {
        if let Some(c) = c.as_mut() {
            let _ = c.try_wait();
        }
    }
    while sys::reaped(-1).is_some() {}
    say("session: ended");
    std::process::exit(0)
}

/// The person's own place for what runs now (XDG_RUNTIME_DIR): /tmp/run-<uid>, made 0700 if it is
/// not there; None if it is not only theirs.
fn run_dir(uid: u32) -> Option<String> {
    let run = format!("/tmp/run-{uid}");
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&run);
    let ours = std::fs::metadata(&run).is_ok_and(|m| m.uid() == uid && m.mode() & 0o077 == 0);
    ours.then_some(run)
}

/// A new display connection from the manager, as a descriptor a program started now inherits.
fn more_display(link: &mut UnixStream) -> Option<RawFd> {
    more(link, "wayland")
}

/// A new connection from the manager: `wayland` (the display), `ctl` (C1: its control socket) or
/// `sound` (helix-sound's, one for each request).
fn more(link: &mut UnixStream, what: &str) -> Option<RawFd> {
    link.write_all(format!("{what}\n").as_bytes()).ok()?;
    let mut buf = [0u8; 8];
    if sys::poll(&[(link.as_raw_fd(), sys::POLLIN)], 10_000)[0] == 0 {
        return None;
    }
    let (n, fd) = sys::recv_fd(link.as_raw_fd(), &mut buf);
    let fd = fd.filter(|_| n > 0)?;
    let kept = sys::dup(fd);
    sys::close(fd);
    Some(kept)
}

fn session_main(name: &str) -> ! {
    sys::setsid();
    sys::on_sigterm();
    let uid = sys::getuid();
    let Some((_, _, full, home, shell)) = account(name) else { sys::exit(3) };
    let Some(run) = run_dir(uid) else { sys::exit(4) };
    let log = sys::open(&format!("{run}/session.log"), sys::O_WRONLY | sys::O_CREAT | sys::O_APPEND, 0o600);
    if log >= 0 {
        sys::dup2_kept(log as RawFd, 1);
        sys::dup2_kept(log as RawFd, 2);
        sys::close(log as RawFd);
    }
    let mut link = unsafe { UnixStream::from_raw_fd(3) };
    let first_display = 4;
    unsafe { sys::syscall(72, 3, 2, 1, 0) }; // F_SETFD FD_CLOEXEC: nothing it starts gets it
    unsafe { sys::syscall(72, 4, 2, 1, 0) };
    say(&format!("session: {name} ({full}), uid {uid}, at home in {home}"));
    let _ = link.write_all(b"entered\n");
    if line(&mut link, 60_000).as_deref() != Some("go") {
        say("session: the manager did not say go");
        sys::exit(5);
    }
    let state = format!("{home}/.config/helix-desktop");
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&state);
    let token = sys::random_hex(16);
    // S2: the person's zone, for everything of the session.
    let zone = std::fs::read_to_string(format!("{home}/.config/helix/timezone"))
        .ok()
        .map(|z| z.trim().to_string())
        .filter(|z| {
            !z.is_empty() && !z.contains("..") && z.chars().all(|c| c.is_ascii_alphanumeric() || "_+-/".contains(c))
        })
        .unwrap_or_else(|| ZONE.to_string());
    let (mut theirs, serve_end) = UnixStream::pair().expect("a socketpair");
    let kept_link = sys::dup(serve_end.as_raw_fd());
    drop(serve_end);
    let mut env: Vec<(&str, String)> = vec![
        ("HOME", home.clone()),
        ("USER", name.to_string()),
        ("LOGNAME", name.to_string()),
        ("SHELL", shell.clone()),
        ("XDG_RUNTIME_DIR", run.clone()),
        ("TZ", zone.clone()),
    ];
    // O1: the person's session bus, before everything that uses it; without it, the rest goes on.
    let mut session_bus = match bus::start(&run, &env) {
        Ok(c) => Some(c),
        Err(why) => {
            say(&format!("session: the session bus: {why}"));
            None
        }
    };
    if session_bus.is_some() {
        env.push(("DBUS_SESSION_BUS_ADDRESS", bus::address(&run)));
        say(&format!("session: the session bus at {}", bus::address(&run)));
    }
    env.extend(SESSION_ENV.iter().map(|&(k, v)| (k, v.to_string())));
    let bus_env = env.clone();
    // F1 and T1: where serve.py writes the session's key (the secret below), in the session's own
    // folder, for what talks to it as the page does (ui/test/session_check.py).
    let key_file = format!("{run}/key.json");
    let start_server = |kept_link: RawFd| {
        // Only serve.py gets its link: closed on exec again once it started.
        sys::cloexec(kept_link, false);
        let mut c = Command::new(PYTHON);
        // F1 and T1: the person's files and shell (--home, --terminal), behind the session's
        // secret, which is their key here (serve.py).
        c.args(["-u", UI, "--state-dir", &state, "--port", "8090", "--home", &home, "--terminal"])
            .args(["--key-file", &key_file])
            .env_clear()
            .env("PATH", "/usr/bin:/bin");
        for (k, v) in &env {
            c.env(k, v);
        }
        c.env("HELIX_SESSION_TOKEN", &token).env("HELIX_SESSION_FD", kept_link.to_string());
        let started = c.current_dir(&home).spawn();
        sys::cloexec(kept_link, true);
        started
    };
    let mut server = match start_server(kept_link) {
        Ok(c) => Some(c),
        Err(e) => {
            say(&format!("session: {PYTHON}: {e}"));
            log_out(&mut [] as &mut [&mut Option<Child>]);
        }
    };
    if let Err(why) = wait_port(server.as_mut().unwrap(), 600) {
        say(&format!("session: the desktop's server: {why}"));
        log_out(&mut [&mut server]);
    }
    let url = format!("{ORIGIN}/?token={token}");
    let first = sys::dup(first_display);
    sys::close(first_display);
    let mut desk = kiosk(&url, first, &env, Stdio::inherit()).ok();
    sys::close(first);
    // W1: where libpulse looks for its server ($XDG_RUNTIME_DIR/pulse/native): each connection there
    // goes on to helix-sound through the manager, as `sound` does.
    let pulse = pulse_listener(&run);
    let _ = link.write_all(b"ready\n");
    say("session: the desktop's server and its kiosk started");
    let (mut server_starts, mut kiosk_starts, mut bus_starts) = (1, 1, 1);
    loop {
        if sys::TERM.load(std::sync::atomic::Ordering::SeqCst) {
            log_out(&mut [&mut server, &mut desk, &mut session_bus]);
        }
        // O1: the bus, again if it ended, three times at most; then the session goes on without it.
        if let Some(Ok(Some(status))) = session_bus.as_mut().map(|c| c.try_wait()) {
            say(&format!("session: the session bus ended ({status})"));
            session_bus = None;
            if bus_starts < RESTARTS {
                bus_starts += 1;
                session_bus =
                    bus::start(&run, &bus_env).map_err(|why| say(&format!("session: the session bus: {why}"))).ok();
            }
        }
        let pulse_fd = pulse.as_ref().map_or(-1, |l| l.as_raw_fd());
        let got = sys::poll(
            &[(theirs.as_raw_fd(), sys::POLLIN), (link.as_raw_fd(), sys::POLLIN), (pulse_fd, sys::POLLIN)],
            500,
        );
        if got[2] != 0
            && let Some(l) = pulse.as_ref()
        {
            while let Ok((client, _)) = l.accept() {
                match more(&mut link, "sound") {
                    Some(fd) => relay(client, unsafe { UnixStream::from_raw_fd(fd) }),
                    None => say("session: a PulseAudio client, and no connection to helix-sound"),
                }
            }
        }
        if got[0] != 0 {
            match line(&mut theirs, 1000).as_deref() {
                Some("logout") => log_out(&mut [&mut server, &mut desk]),
                // L1: a system service, through the manager (`ask SERVICE LINE`).
                Some(l) if l.starts_with("ask ") => {
                    let got = link.write_all(format!("{l}\n").as_bytes()).ok().and_then(|_| answered(&mut link));
                    answer(&mut theirs, &got.unwrap_or_else(|| b"error the session manager did not answer".to_vec()));
                }
                Some(what @ ("wayland" | "ctl" | "sound")) => match more(&mut link, what) {
                    Some(fd) => {
                        sys::send_fd(theirs.as_raw_fd(), b"ok\n", fd);
                        sys::close(fd);
                    }
                    None => {
                        let _ = theirs.write_all(b"no\n");
                    }
                },
                Some(other) => say(&format!("session: serve.py said {other:?}")),
                None => {}
            }
        }
        // The manager went: nothing is left to come back to.
        if got[1] != 0 {
            let mut probe = [0u8; 1];
            if link.read(&mut probe).unwrap_or(0) == 0 {
                say("session: the manager went");
                log_out(&mut [&mut server, &mut desk]);
            }
        }
        if let Some(Ok(Some(status))) = server.as_mut().map(|c| c.try_wait()) {
            if server_starts >= RESTARTS {
                say(&format!("session: the desktop's server ended {RESTARTS} times, the last {status}"));
                log_out(&mut [&mut server, &mut desk]);
            }
            say(&format!("session: the desktop's server ended ({status}); again"));
            server = start_server(kept_link).ok();
            server_starts += 1;
        }
        if let Some(Ok(Some(status))) = desk.as_mut().map(|c| c.try_wait()) {
            if kiosk_starts >= RESTARTS {
                say(&format!("session: the kiosk ended {RESTARTS} times, the last {status}"));
                log_out(&mut [&mut server, &mut desk]);
            }
            say(&format!("session: the kiosk ended ({status}); again"));
            desk = more_display(&mut link).and_then(|fd| {
                let k = kiosk(&url, fd, &env, Stdio::inherit()).ok();
                sys::close(fd);
                k
            });
            kiosk_starts += 1;
        }
    }
}

/// W1: the session's PulseAudio socket, `RUN/pulse/native`, in a folder only the person has; None
/// (and said) if it cannot be made.
fn pulse_listener(run: &str) -> Option<UnixListener> {
    let dir = format!("{run}/pulse");
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let path = format!("{dir}/native");
    let _ = std::fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(l) => {
            let _ = l.set_nonblocking(true);
            Some(l)
        }
        Err(e) => {
            say(&format!("session: {path}: {e}"));
            None
        }
    }
}

/// W1: one PulseAudio client of the session and its connection to helix-sound, relayed both ways
/// in a thread of its own, until either side closes.
fn relay(client: UnixStream, server: UnixStream) {
    std::thread::spawn(move || {
        let ends = [(client.as_raw_fd(), sys::POLLIN), (server.as_raw_fd(), sys::POLLIN)];
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let got = sys::poll(&ends, 60_000);
            for (i, (mut from, mut to)) in [(&client, &server), (&server, &client)].into_iter().enumerate() {
                if got[i] == 0 {
                    continue;
                }
                match from.read(&mut buf) {
                    Ok(n) if n > 0 && to.write_all(&buf[..n]).is_ok() => {}
                    _ => return,
                }
            }
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--session") => session_main(args.get(2).map_or("", |s| s)),
        Some("--bus") => bus::alone(),
        _ => manager(),
    }
}
