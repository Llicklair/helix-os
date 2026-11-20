//! The person's session bus (docs/ampliacion.md, O1): Ubuntu's dbus-daemon, unmodified, with its
//! own session.conf, listening in the person's run folder (/tmp/run-<uid>, theirs and 0700, L1's).
//! It runs as the person, with umask 077; dbus-daemon opens its socket to 0777 (libdbus does), and
//! the session closes it to 0700 once it is there: the folder already keeps everyone else out.
//! The session starts it before serve.py and gives DBUS_SESSION_BUS_ADDRESS to everything it
//! starts; `helix-session --bus` is the same bus alone, for the test that starts the desktop
//! without the manager (kernel/o1-steps.sh).

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::sys;

pub const DAEMON: &str = "/usr/bin/dbus-daemon";
/// How long the session waits for the bus's socket.
const WAIT_S: u64 = 30;

/// The bus's socket, in the person's run folder.
pub fn socket(run: &str) -> String {
    format!("{run}/bus")
}

/// DBUS_SESSION_BUS_ADDRESS.
pub fn address(run: &str) -> String {
    format!("unix:path={}", socket(run))
}

/// The bus, started: its socket the person's and 0700. Waits (WAIT_S at most) until it answers.
/// What it says goes where the session's output goes.
pub fn start(run: &str, env: &[(&str, String)]) -> Result<Child, String> {
    let path = socket(run);
    // One left by a bus before would look like this one's.
    let _ = std::fs::remove_file(&path);
    let mut c = Command::new(DAEMON);
    c.args(["--session", &format!("--address={}", address(run)), "--nofork", "--nopidfile", "--nosyslog"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    unsafe {
        c.pre_exec(|| {
            sys::umask(0o077);
            Ok(())
        });
    }
    let mut child = c.spawn().map_err(|e| format!("{DAEMON}: {e}"))?;
    let until = Instant::now() + Duration::from_secs(WAIT_S);
    while Instant::now() < until {
        if UnixStream::connect(&path).is_ok() {
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
            return Ok(child);
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("{DAEMON} ended ({status})"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(format!("{path}: nothing answered in {WAIT_S} s"))
}

/// `helix-session --bus`: the person's bus, as the session starts it, until it ends (or SIGTERM,
/// which goes to it).
pub fn alone() -> ! {
    sys::on_sigterm();
    let Some(run) = crate::run_dir(sys::getuid()) else {
        eprintln!("helix-session --bus: the run folder is not this person's");
        sys::exit(4)
    };
    let env: Vec<(&str, String)> = ["HOME", "USER", "LOGNAME", "XDG_RUNTIME_DIR"]
        .iter()
        .filter_map(|&k| std::env::var(k).ok().map(|v| (k, v)))
        .collect();
    let mut child = match start(&run, &env) {
        Ok(c) => c,
        Err(why) => {
            eprintln!("helix-session --bus: {why}");
            sys::exit(1)
        }
    };
    println!("helix-session: the session bus at {}", address(&run));
    let _ = std::io::Write::flush(&mut std::io::stdout());
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            println!("helix-session: the session bus ended ({status})");
            sys::exit(if status.success() { 0 } else { 1 })
        }
        if sys::TERM.load(std::sync::atomic::Ordering::SeqCst) {
            sys::kill(child.id() as i64, sys::SIGTERM);
            let _ = child.wait();
            println!("helix-session: the session bus ended");
            sys::exit(0)
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
