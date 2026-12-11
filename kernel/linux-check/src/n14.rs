//! N14.5 (docs/nucleo.md): `intruso`, a program of the sealed disk that does what this machine's
//! programs did not do while the first boot learned, for the immune system to see:
//!   linux-check intruso shadow   reads /etc/shadow: the law blocks it before the call
//!   linux-check intruso shell    a reverse shell's own sequence, again and again (socket, connect
//!                                to 127.0.0.1, three dup2), then a shell: the engine escalates it
//! The dup2 go to descriptors 100 to 102, not 0 to 2, so that it can still say what it did: the
//! engine sees only the calls, and they are the same calls.

use crate::syscall;

const OPEN: u64 = 2;
const CLOSE: u64 = 3;
const DUP2: u64 = 33;
const SOCKET: u64 = 41;
const CONNECT: u64 = 42;
const EXECVE: u64 = 59;
const AF_INET: u64 = 2;
const SOCK_STREAM: u64 = 1;
/// How many times the shell's sequence: some 600 calls, a sustained deviation, not a blip.
const TIMES: usize = 100;

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

pub fn intruso(what: &str) {
    match what {
        "shadow" => {
            let path = c"/etc/shadow";
            let r = sys(OPEN, path.as_ptr() as u64, 0, 0);
            println!("N14.5 intruso shadow: open /etc/shadow gave {r}");
            if r >= 0 {
                sys(CLOSE, r as u64, 0, 0);
            }
        }
        "shell" => {
            // struct sockaddr_in: AF_INET, port 4444 (big-endian), 127.0.0.1.
            let mut addr = [0u8; 16];
            addr[..2].copy_from_slice(&(AF_INET as u16).to_ne_bytes());
            addr[2..4].copy_from_slice(&4444u16.to_be_bytes());
            addr[4..8].copy_from_slice(&[127, 0, 0, 1]);
            let mut refused = 0;
            for _ in 0..TIMES {
                let s = sys(SOCKET, AF_INET, SOCK_STREAM, 0);
                if s < 0 {
                    continue;
                }
                refused += i64::from(sys(CONNECT, s as u64, addr.as_ptr() as u64, addr.len() as u64) < 0);
                for fd in 100..103 {
                    sys(DUP2, s as u64, fd, 0);
                }
                for fd in 100..103 {
                    sys(CLOSE, fd, 0, 0);
                }
                sys(CLOSE, s as u64, 0, 0);
            }
            println!("N14.5 intruso shell: {TIMES} times socket, connect ({refused} refused), dup2; now a shell");
            let sh = c"/bin/sh";
            let (a0, a1, a2) = (c"sh", c"-c", c"exit 0");
            let argv = [a0.as_ptr(), a1.as_ptr(), a2.as_ptr(), core::ptr::null()];
            let envp = [core::ptr::null::<i8>()];
            let r = sys(EXECVE, sh.as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64);
            println!("N14.5 intruso shell: execve gave {r}");
        }
        _ => println!("usage: linux-check intruso shadow|shell"),
    }
}
