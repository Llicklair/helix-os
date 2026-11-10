//! U1 (docs/ampliacion.md): users, without root.
//!
//! `usuarios`, on Hélix and on Linux (kernel/both.sh): who a process is and what it may do, as
//! a user who is not root. On Linux it starts as root and comes down to 1000 first, saying
//! nothing of it (on Hélix it is 1000 already: those calls change nothing). Then each line is
//! the same on both.
//!
//! `entra <user> <password> [program [args]]`, on Hélix only: asks /dev/helix/login to become the
//! user, says what it got and who it is then, and runs the program as that user, if one is given.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::process::Command;

use crate::syscall;

const SETUID: u64 = 105;
const SETGID: u64 = 106;
const GETGROUPS: u64 = 115;
const SETGROUPS: u64 = 116;
const SETRESUID: u64 = 117;
const GETRESUID: u64 = 118;
const SETRESGID: u64 = 119;
const GETRESGID: u64 = 120;
const SETFSUID: u64 = 122;
const ACCESS: u64 = 21;
const CHOWN: u64 = 92;
const KEEP: u64 = u32::MAX as u64;
const DIR: &str = "/tmp/u1";

fn call(nr: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(nr, a, b, c, 0, 0, 0) }
}

/// A call's result as Linux says it: 0, a number, or errno N.
fn said(r: i64) -> String {
    if r < 0 { format!("errno {}", -r) } else { r.to_string() }
}

fn io(r: std::io::Result<()>) -> String {
    match r {
        Ok(()) => "done".into(),
        Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(0)),
    }
}

fn ids(nr: u64) -> (u32, u32, u32) {
    let (mut a, mut b, mut c) = (0u32, 0u32, 0u32);
    call(nr, &mut a as *mut u32 as u64, &mut b as *mut u32 as u64, &mut c as *mut u32 as u64);
    (a, b, c)
}

fn path(p: &str) -> CString {
    CString::new(p).unwrap()
}

fn chmod(p: &str, mode: u32) -> String {
    io(fs::set_permissions(p, fs::Permissions::from_mode(mode)))
}

fn read(p: &str) -> String {
    let mut text = String::new();
    match File::open(p).and_then(|mut f| f.read_to_string(&mut text)) {
        Ok(_) => format!("{text:?}"),
        Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(0)),
    }
}

pub fn usuarios() -> ! {
    // Down to 1000 on Linux; nothing on Hélix.
    call(SETGROUPS, 0, 0, 0);
    call(SETRESGID, 1000, 1000, 1000);
    call(SETRESUID, 1000, 1000, 1000);
    println!("U1 getresuid: {:?}", ids(GETRESUID));
    println!("U1 getresgid: {:?}", ids(GETRESGID));
    println!("U1 getgroups: {}", said(call(GETGROUPS, 0, 0, 0)));
    println!("U1 setuid(0): {}", said(call(SETUID, 0, 0, 0)));
    println!("U1 setuid(1001): {}", said(call(SETUID, 1001, 0, 0)));
    println!("U1 setgid(1001): {}", said(call(SETGID, 1001, 0, 0)));
    println!("U1 setresuid(-1, 1000, -1): {}", said(call(SETRESUID, KEEP, 1000, KEEP)));
    let one = [1001u32];
    println!("U1 setgroups([1001]): {}", said(call(SETGROUPS, 1, one.as_ptr() as u64, 0)));
    println!("U1 setfsuid(1001) says {}", said(call(SETFSUID, 1001, 0, 0)));
    println!("U1 and then setfsuid(-1) says {}", said(call(SETFSUID, KEEP, 0, 0)));
    println!("U1 getresuid after: {:?}", ids(GETRESUID));

    let _ = fs::remove_dir_all(DIR);
    println!("U1 mkdir {DIR}: {}", io(fs::create_dir(DIR)));
    let a = format!("{DIR}/a");
    println!("U1 write {a}: {}", io(File::create(&a).and_then(|mut f| f.write_all(b"hola"))));
    let m = fs::metadata(&a).ok();
    println!(
        "U1 {a} is {:?}:{:?}, {:o}",
        m.as_ref().map(|m| m.uid()),
        m.as_ref().map(|m| m.gid()),
        m.map_or(0, |m| m.mode() & 0o7777)
    );
    println!("U1 chmod 0000 {a}: {}", chmod(&a, 0o000));
    println!("U1 read {a}: {}", read(&a));
    println!("U1 open {a} to write: {}", io(OpenOptions::new().write(true).open(&a).map(|_| ())));
    println!("U1 access {a} R_OK: {}", said(call(ACCESS, path(&a).as_ptr() as u64, 4, 0)));
    println!("U1 chmod 0600 {a}: {}", chmod(&a, 0o600));
    println!("U1 read {a}: {}", read(&a));
    println!("U1 access {a} R_OK|W_OK: {}", said(call(ACCESS, path(&a).as_ptr() as u64, 6, 0)));
    println!("U1 chown {a} 1001 -1: {}", said(call(CHOWN, path(&a).as_ptr() as u64, 1001, KEEP)));
    println!("U1 chown {a} -1 1001: {}", said(call(CHOWN, path(&a).as_ptr() as u64, KEEP, 1001)));
    println!("U1 chown {a} 1000 1000: {}", said(call(CHOWN, path(&a).as_ptr() as u64, 1000, 1000)));

    let d = format!("{DIR}/d");
    let x = format!("{d}/x");
    println!("U1 mkdir {d}: {}", io(fs::create_dir(&d)));
    println!("U1 write {x}: {}", io(File::create(&x).map(|_| ())));
    println!("U1 chmod 0644 {d}: {}", chmod(&d, 0o644));
    println!("U1 stat {x}: {}", io(fs::metadata(&x).map(|_| ())));
    println!("U1 read {x}: {}", read(&x));
    println!("U1 chmod 0555 {d}: {}", chmod(&d, 0o555));
    println!("U1 write {d}/y: {}", io(File::create(format!("{d}/y")).map(|_| ())));
    println!("U1 remove {x}: {}", io(fs::remove_file(&x)));
    println!("U1 chmod 0755 {d}: {}", chmod(&d, 0o755));
    println!("U1 remove {x}: {}", io(fs::remove_file(&x)));

    let p = format!("{DIR}/p");
    println!("U1 write {p}: {}", io(File::create(&p).and_then(|mut f| f.write_all(b"#!/bin/sh\necho hola\n"))));
    println!("U1 access {p} X_OK: {}", said(call(ACCESS, path(&p).as_ptr() as u64, 1, 0)));
    let run = |p: &str| match Command::new(p).output() {
        Ok(out) => format!("{:?}", String::from_utf8_lossy(&out.stdout)),
        Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(0)),
    };
    println!("U1 run {p}: {}", run(&p));
    println!("U1 chmod 0755 {p}: {}", chmod(&p, 0o755));
    println!("U1 run {p}: {}", run(&p));
    let _ = fs::remove_dir_all(DIR);
    println!("U1 end");
    std::process::exit(0)
}

pub fn entra(args: &[String]) -> ! {
    let (user, password) = (args.first().map_or("", |s| s), args.get(1).map_or("", |s| s));
    let got = OpenOptions::new()
        .write(true)
        .open("/dev/helix/login")
        .and_then(|mut f| f.write_all(format!("{user}\n{password}\n").as_bytes()));
    println!("U1 entra {user}: {}", io(got));
    let mut groups = [0u32; 8];
    let n = call(GETGROUPS, 8, groups.as_mut_ptr() as u64, 0);
    println!(
        "U1 entra {user}: now {:?} {:?}, groups {:?}",
        ids(GETRESUID),
        ids(GETRESGID),
        &groups[..n.max(0) as usize]
    );
    if let Some(program) = args.get(2) {
        let out = Command::new(program).args(&args[3..]).output();
        match out {
            Ok(out) => println!(
                "U1 entra {user}: {} says {:?}, and {:?}",
                args[2..].join(" "),
                String::from_utf8_lossy(&out.stdout).trim_end(),
                String::from_utf8_lossy(&out.stderr).trim_end()
            ),
            Err(e) => println!("U1 entra {user}: {program}: errno {}", e.raw_os_error().unwrap_or(0)),
        }
    }
    std::process::exit(0)
}
