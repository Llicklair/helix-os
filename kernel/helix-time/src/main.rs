//! helix-time (docs/ampliacion.md, S2): the clock in time by the network, with SNTP (RFC 4330).
//!
//! ```text
//! helix-time status              whether the person allowed it, whether the network is on, the server
//! helix-time once [SERVER]       puts the clock in time once, and says how
//! helix-time serve               the on-demand service of /tmp/helix/time.sock (/etc/helix/services.d/hora)
//! ```
//!
//! It asks nothing of anyone unless the person approved it (`clock sync on`: /proc/helix/system says
//! `clock_sync on`) and the network is on with an address (/proc/helix/net): R9, nothing leaves the
//! machine otherwise. The server is the one of /etc/helix/time (a line `server NAME`), or
//! pool.ntp.org. The new time goes to the kernel with clock_settime(CLOCK_REALTIME), which takes it
//! from this program of the sealed disk only, and only once the person approved it.
//!
//! As a service it is started by the first connection to its socket (LISTEN_FDS, as helix-launch
//! hands it): each client sends a line (`sync`) and gets one back, `ok moved N ms, server S, delay D
//! ms` or `error WHY`. Meanwhile it keeps the clock in time every hour, while it may; once the person
//! takes the permission back, it ends.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use helix_time::PORT;
use helix_time::client::{exchange, now_ns, readable, syscall};

const SOCKET: &str = "/tmp/helix/time.sock";
const CONFIG: &str = "/etc/helix/time";
const DEFAULT_SERVER: &str = "pool.ntp.org";
/// How often it keeps the clock in time, and how soon it tries again after a failure.
const EVERY: Duration = Duration::from_secs(3600);
const RETRY: Duration = Duration::from_secs(60);
const CLOCK_SETTIME: i64 = 227;
const CLOCK_REALTIME: u64 = 0;

/// The clock to `ns` since 1970: clock_settime(CLOCK_REALTIME). The kernel's answer.
fn set_clock(ns: i128) -> i64 {
    let ts = [ns.div_euclid(1_000_000_000) as i64, ns.rem_euclid(1_000_000_000) as i64];
    syscall(CLOCK_SETTIME, CLOCK_REALTIME, ts.as_ptr() as u64, 0)
}

fn words(path: &str) -> Vec<(String, String)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(k, v)| (k.to_string(), v.trim().to_string())))
        .collect()
}

fn said(path: &str, key: &str) -> Option<String> {
    words(path).into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Whether the person approved it (`clock sync on`), as the kernel says.
fn allowed() -> bool {
    said("/proc/helix/system", "clock_sync").as_deref() == Some("on")
}

/// Whether the network is on and has an address, as the kernel says.
fn network_on() -> bool {
    said("/proc/helix/net", "on").as_deref() == Some("yes")
        && said("/proc/helix/net", "address").is_some_and(|a| a != "0.0.0.0")
}

fn server() -> String {
    said(CONFIG, "server").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

/// Puts the clock in time once, if it may: the line it says.
fn sync(server: &str) -> String {
    if !allowed() {
        return String::from("error the person has not approved it (clock sync on)");
    }
    if !network_on() {
        return String::from("error the network is off");
    }
    match exchange(server, PORT) {
        Ok((offset, delay, address)) => {
            let r = set_clock(now_ns() + offset);
            if r != 0 {
                return format!("error the kernel did not take the time ({r}), server {address}");
            }
            format!("ok moved {} ms, server {address}, delay {} ms", offset / 1_000_000, delay / 1_000_000)
        }
        Err(why) => format!("error {why}"),
    }
}

/// The socket helix-launch handed it (LISTEN_FDS=1, LISTEN_PID, fd 3), or its own.
fn listener() -> std::io::Result<UnixListener> {
    let handed = std::env::var("LISTEN_FDS").ok().as_deref() == Some("1")
        && std::env::var("LISTEN_PID").ok().and_then(|p| p.parse::<u32>().ok()) == Some(std::process::id());
    if handed {
        return Ok(unsafe { UnixListener::from_raw_fd(3) });
    }
    let _ = std::fs::create_dir_all("/tmp/helix");
    let _ = std::fs::remove_file(SOCKET);
    UnixListener::bind(SOCKET)
}

fn serve() -> ! {
    let listener = listener().unwrap_or_else(|e| {
        eprintln!("helix-time: cannot listen at {SOCKET}: {e}");
        std::process::exit(2)
    });
    let server = server();
    eprintln!("helix-time: serving at {SOCKET}, server {server}");
    let mut next = Instant::now();
    loop {
        if !allowed() {
            // Whoever waits is told why, or helix-launch would start it again for them.
            while readable(listener.as_raw_fd(), 0) {
                let Ok((stream, _)) = listener.accept() else { break };
                let _ = (&stream).write_all(b"error the person has not approved it (clock sync on)\n");
            }
            eprintln!("helix-time: not approved (clock sync off): ends");
            std::process::exit(0);
        }
        let wait = next.saturating_duration_since(Instant::now()).as_millis().min(60_000) as i32;
        if readable(listener.as_raw_fd(), wait.max(1)) {
            if let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                let _ = BufReader::new(&stream).read_line(&mut line);
                let said = sync(&server);
                eprintln!("helix-time: asked: {said}");
                let _ = (&stream).write_all(format!("{said}\n").as_bytes());
                next = Instant::now() + if said.starts_with("ok") { EVERY } else { RETRY };
            }
            continue;
        }
        if Instant::now() >= next {
            if network_on() {
                let said = sync(&server);
                eprintln!("helix-time: {said}");
                next = Instant::now() + if said.starts_with("ok") { EVERY } else { RETRY };
            } else {
                next = Instant::now() + RETRY;
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["status"] => {
            println!("allowed {}", if allowed() { "yes" } else { "no" });
            println!("network {}", if network_on() { "on" } else { "off" });
            println!("server {}", server());
        }
        ["once"] => once(&server()),
        ["once", s] => once(s),
        ["serve"] => serve(),
        _ => {
            eprintln!("helix-time: status, once [SERVER] or serve");
            std::process::exit(2);
        }
    }
}

fn once(server: &str) {
    let said = sync(server);
    println!("{said}");
    std::process::exit(if said.starts_with("ok") { 0 } else { 1 });
}
