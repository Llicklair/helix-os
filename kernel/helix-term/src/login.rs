//! U1 (docs/ampliacion.md): entering, on helix-term's pseudo-terminal (`helix-term --login`, the
//! leader of the terminal's session). It asks "login:" and "Password:" (the line discipline's
//! echo off meanwhile), and writes both to /dev/helix/login: the kernel makes this process that
//! user if the password is right, as BusyBox's login does as root, which nobody is here. Then it
//! becomes the user's shell of /etc/passwd, in their home, with HOME, USER, LOGNAME and SHELL; if
//! not, "Login incorrect", and it asks again.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::os::unix::process::CommandExt;
use std::process::Command;

use crate::sys;

const TCGETS: u64 = 0x5401;
const TCSETS: u64 = 0x5402;
/// struct termios: c_lflag at byte 12, and its ECHO.
const LFLAG: usize = 12;
const ECHO: u32 = 0o10;

/// A line from the terminal, without its end; none at the end of the input.
fn line() -> Option<String> {
    let mut text = String::new();
    match io::stdin().lock().read_line(&mut text) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(text.trim_end_matches(['\n', '\r']).to_string()),
    }
}

/// The terminal's echo, on or off; what it was.
fn echo(on: bool) -> bool {
    let mut termios = [0u8; 60];
    if sys::ioctl(0, TCGETS, termios.as_mut_ptr()) < 0 {
        return true;
    }
    let mut lflag = u32::from_le_bytes(termios[LFLAG..LFLAG + 4].try_into().unwrap());
    let was = lflag & ECHO != 0;
    lflag = if on { lflag | ECHO } else { lflag & !ECHO };
    termios[LFLAG..LFLAG + 4].copy_from_slice(&lflag.to_le_bytes());
    sys::ioctl(0, TCSETS, termios.as_mut_ptr());
    was
}

fn say(text: &str) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

/// Whether the kernel took `password` as `user`'s: this process is that user then.
fn enter(user: &str, password: &str) -> bool {
    let Ok(mut device) = OpenOptions::new().write(true).open("/dev/helix/login") else { return false };
    device.write_all(format!("{user}\n{password}\n").as_bytes()).is_ok()
}

/// The user's shell, in their home: this process becomes it. Only if that fails does it come
/// back, with why.
fn shell(user: &str) -> io::Error {
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let fields: Vec<&str> =
        passwd.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == user).unwrap_or_default();
    let home = fields.get(5).copied().unwrap_or("/");
    let program = fields.get(6).copied().filter(|s| !s.is_empty()).unwrap_or("/bin/sh");
    if std::env::set_current_dir(home).is_err() {
        let _ = std::env::set_current_dir("/");
    }
    Command::new(program)
        .arg0("sh")
        .arg("-i")
        .env_clear()
        .envs([
            ("TERM", "vt100"),
            ("HOME", home),
            ("USER", user),
            ("LOGNAME", user),
            ("SHELL", program),
            ("PATH", "/usr/bin:/bin"),
            ("PS1", "$ "),
        ])
        .exec()
}

pub fn run() -> ! {
    loop {
        say("login: ");
        let Some(user) = line() else { std::process::exit(0) };
        if user.is_empty() {
            continue;
        }
        say("Password: ");
        let was = echo(false);
        let password = line().unwrap_or_default();
        echo(was);
        say("\n");
        if enter(&user, &password) {
            let why = shell(&user);
            eprintln!("helix-term: {user}'s shell did not start: {why}");
            std::process::exit(1);
        }
        say("Login incorrect\n");
    }
}
