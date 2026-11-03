//! Mejora 10 (docs/nucleo.md): what a program's profile lets it do. The kernel's boot test runs
//! these as /usr/bin/caja, with its profile, and as /usr/bin/linux-check, without one; each act
//! says one line, `ok` or the error Linux's number names.
//! - `caja files`, `caja fork`, `caja run PROGRAM ARGUMENTS...`, `caja sockets OTHER`,
//!   `caja signal PID` and `caja read PATH`: the acts of P1 to P4;
//! - `escucha PATH SECONDS`: a socket that listens at PATH, for P3;
//! - `abre N PATH`: opens and closes PATH N times, and says what each took in cycles (P6);
//! - `landlock PLACE abre N PATH`: on Linux, the same after Landlock, Linux's sandbox, leaves
//!   it reading only in PLACE.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;

use super::{cycles, syscall};

const FORK: u64 = 57;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const NANOSLEEP: u64 = 35;
const PRCTL: u64 = 157;
const LANDLOCK_CREATE_RULESET: u64 = 444;
const LANDLOCK_ADD_RULE: u64 = 445;
const LANDLOCK_RESTRICT_SELF: u64 = 446;
const SIGTERM: u64 = 15;

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

/// What an act gave: `ok`, or the error's number and name.
fn said(r: std::io::Result<()>) -> String {
    match r {
        Ok(()) => String::from("ok"),
        Err(e) => errno(e.raw_os_error().unwrap_or(0) as i64),
    }
}

fn errno(n: i64) -> String {
    let name = match n {
        1 => "EPERM",
        2 => "ENOENT",
        13 => "EACCES",
        17 => "EEXIST",
        30 => "EROFS",
        111 => "ECONNREFUSED",
        _ => "",
    };
    format!("error {n} {name}").trim_end().to_string()
}

fn act(what: &str, r: std::io::Result<()>) {
    println!("{what}: {}", said(r));
}

/// Its own folder, /tmp/caja, made if it is not there.
fn own_folder() -> std::io::Result<()> {
    match std::fs::create_dir("/tmp/caja") {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

pub fn caja(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("files") => files(),
        Some("fork") => fork(),
        Some("run") => run(&args[1..]),
        Some("sockets") => sockets(args.get(1).map_or("/tmp/fuera.sock", |s| s)),
        Some("signal") => signal(args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0)),
        Some("read") => {
            let path = args.get(1).map_or("/", |s| s);
            act(&format!("read {path}"), std::fs::read(path).map(|_| ()));
        }
        _ => {
            eprintln!("caja: files, fork, run PROGRAM..., sockets OTHER, signal PID or read PATH");
            std::process::exit(2);
        }
    }
}

/// P1: inside what its profile lets, and outside.
fn files() {
    act("read /disk/dir/a.txt", std::fs::read("/disk/dir/a.txt").map(|_| ()));
    act("list /disk/dir", std::fs::read_dir("/disk/dir").map(|d| d.for_each(drop)));
    act("make /tmp/caja", own_folder());
    act("create /tmp/caja/f", std::fs::write("/tmp/caja/f", b"hola\n"));
    act("rename /tmp/caja/f /tmp/caja/g", std::fs::rename("/tmp/caja/f", "/tmp/caja/g"));
    act("remove /tmp/caja/g", std::fs::remove_file("/tmp/caja/g"));
    act("read /disk/etc/os-release", std::fs::read("/disk/etc/os-release").map(|_| ()));
    act("stat /disk/etc/os-release", std::fs::metadata("/disk/etc/os-release").map(|_| ()));
    act("list /disk", std::fs::read_dir("/disk").map(|d| d.for_each(drop)));
    let outside = std::fs::write("/tmp/fuera", b"x\n");
    let made = outside.is_ok();
    act("create /tmp/fuera", outside);
    act("link /tmp/caja/l to /disk/etc/os-release", std::os::unix::fs::symlink("/disk/etc/os-release", "/tmp/caja/l"));
    act("read /tmp/caja/l", std::fs::read("/tmp/caja/l").map(|_| ()));
    // As it was: nothing left behind.
    let _ = std::fs::remove_file("/tmp/caja/l");
    let _ = std::fs::remove_dir("/tmp/caja");
    if made {
        let _ = std::fs::remove_file("/tmp/fuera");
    }
}

/// P2: a child of fork has the same denied.
fn fork() {
    let child = sys(FORK, 0, 0, 0);
    if child == 0 {
        let code = match std::fs::read("/disk/etc/os-release") {
            Ok(_) => 0,
            Err(e) => e.raw_os_error().unwrap_or(255) as u64,
        };
        sys(EXIT, code, 0, 0);
    }
    let mut status = 0i32;
    sys(WAIT4, child as u64, &mut status as *mut i32 as u64, 0);
    let code = (status >> 8) & 0xff;
    let r = if code == 0 { String::from("ok") } else { errno(code as i64) };
    println!("its child, read /disk/etc/os-release: {r}");
}

/// P2: it runs another program in its place.
fn run(argv: &[String]) {
    let Some(program) = argv.first() else { std::process::exit(2) };
    let e = std::process::Command::new(program).args(&argv[1..]).exec();
    println!("run {program}: {}", errno(e.raw_os_error().unwrap_or(0) as i64));
    std::process::exit(126);
}

/// P3: a socket of its own, and one outside.
fn sockets(other: &str) {
    let _ = own_folder();
    let _ = std::fs::remove_file("/tmp/caja/s");
    let listener = UnixListener::bind("/tmp/caja/s");
    match &listener {
        Ok(_) => {
            act("listen at /tmp/caja/s", Ok(()));
            act("connect to /tmp/caja/s", UnixStream::connect("/tmp/caja/s").map(drop));
        }
        Err(e) => println!("listen at /tmp/caja/s: {}", errno(e.raw_os_error().unwrap_or(0) as i64)),
    }
    act(&format!("connect to {other}"), UnixStream::connect(other).map(drop));
    drop(listener);
    let _ = std::fs::remove_file("/tmp/caja/s");
    let _ = std::fs::remove_dir("/tmp/caja");
}

/// P3: a signal to its own child, and to process `pid`, which is not of it.
fn signal(pid: u64) {
    let child = sys(FORK, 0, 0, 0);
    if child == 0 {
        let second = [5i64, 0];
        sys(NANOSLEEP, second.as_ptr() as u64, 0, 0);
        sys(EXIT, 0, 0, 0);
    }
    let to_child = sys(KILL, child as u64, SIGTERM, 0);
    println!("signal to its child: {}", if to_child == 0 { String::from("ok") } else { errno(-to_child) });
    let mut status = 0i32;
    sys(WAIT4, child as u64, &mut status as *mut i32 as u64, 0);
    let to_other = sys(KILL, pid, SIGTERM, 0);
    println!("signal to another process: {}", if to_other == 0 { String::from("ok") } else { errno(-to_other) });
}

/// A socket that listens at `path` for `seconds`, taking what connects.
pub fn escucha(path: &str, seconds: u64) {
    let _ = std::fs::remove_file(path);
    let Ok(listener) = UnixListener::bind(path) else {
        eprintln!("escucha: {path}: cannot listen");
        std::process::exit(1);
    };
    listener.set_nonblocking(true).ok();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if let Ok((mut s, _)) = listener.accept() {
            let _ = s.write_all(b"escucha\n");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = std::fs::remove_file(path);
}

/// P6: `n` opens and closes of `path`, and what each pair took.
pub fn abre(n: u64, path: &str) {
    let mut buf = [0u8; 1];
    let t0 = cycles();
    let mut fine = 0;
    for _ in 0..n {
        if let Ok(mut f) = std::fs::File::open(path) {
            fine += (f.read(&mut buf).is_ok()) as u64;
        }
    }
    let spent = cycles() - t0;
    println!("abre: {fine} of {n} times {path}, {} cycles each", spent / n.max(1));
}

/// On Linux: Landlock leaves this process reading files and folders only in `place`; then
/// `abre`. Its ABI and what each step gave go to standard error.
pub fn landlock(place: &str, n: u64, path: &str) {
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    const RULE_PATH_BENEATH: u64 = 1;
    const O_PATH: i32 = 0o10_000_000;
    let abi = sys(LANDLOCK_CREATE_RULESET, 0, 0, 1); // LANDLOCK_CREATE_RULESET_VERSION
    let handled = [READ_FILE | READ_DIR];
    let ruleset = sys(LANDLOCK_CREATE_RULESET, handled.as_ptr() as u64, 8, 0);
    let dir = std::fs::File::options().read(true).custom_flags(O_PATH).open(place);
    let Ok(dir) = dir else {
        println!("landlock: {place}: cannot be opened");
        std::process::exit(1);
    };
    // struct landlock_path_beneath_attr, packed: allowed_access (u64), parent_fd (i32).
    let mut rule = [0u8; 12];
    rule[..8].copy_from_slice(&(READ_FILE | READ_DIR).to_le_bytes());
    rule[8..].copy_from_slice(&dir.as_raw_fd().to_le_bytes());
    let added = sys(LANDLOCK_ADD_RULE, ruleset as u64, RULE_PATH_BENEATH, rule.as_ptr() as u64);
    let private = sys(PRCTL, 38, 1, 0); // PR_SET_NO_NEW_PRIVS
    let restricted = sys(LANDLOCK_RESTRICT_SELF, ruleset as u64, 0, 0);
    eprintln!("landlock: ABI {abi}, ruleset {ruleset}, rule {added}, no_new_privs {private}, restrict {restricted}");
    if abi < 1 || ruleset < 0 || added != 0 || restricted != 0 {
        println!("landlock: not there (ABI {abi}, restrict {restricted})");
        std::process::exit(1);
    }
    let outside = std::fs::read("/disk/etc/os-release").map(|_| ());
    println!("landlock: reading only in {place}; /disk/etc/os-release: {}", said(outside));
    abre(n, path);
}
