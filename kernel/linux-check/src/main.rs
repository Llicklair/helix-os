//! A Linux program like any other (hito N4.2, docs/nucleo.md): Rust's standard library on
//! musl, built for x86_64-unknown-linux-musl, nothing of Hélix in it. Without a mode it
//! writes what it was given and what it computed, and exits with 3; kernel/run.sh runs
//! the same file on Linux and on the Hélix kernel and compares what both say.
//!
//! The modes are the kernel's tests of the personality, run on Hélix only:
//! - `odd`: asks for every call number from 335 to 511 and an absurd one;
//! - `kernel`: reads the kernel's memory; `cli`: turns interrupts off (both must stop it);
//! - `wx`: memory writable and executable at once, by mmap and by mprotect;
//! - `astray`: keeps making calls a program like BusyBox never makes;
//! - `bench`: what getppid costs, in cycles;
//! - `files`: opens, reads and closes a file of the disk 1000 times (hito N5.5);
//! - `map`: maps files of the disk with mmap (hito N6.3);
//! - `cow`: writes a page of a file mapped to read, after mprotect (mejora 6, C3);
//! - `fork`: a child that writes its copy of the memory, and its parent's wait4 (hito N7.1);
//! - `signal`: a handler that interrupts a loop with the 16 XMM registers full, and a signal
//!   that waits while it is blocked (hito N7.3);
//! - `kill <pid>...`: signals to Hélix's own tasks, which must not be there for it (N7.4);
//! - hito N8 (n8.rs): `threads` and `sockets` (said the same on Hélix and Linux), `inet`,
//!   `spin`, `law-thread` and `measure`.
//! - hito N9 (n9.rs): `shared`, `altstack`, `gs`, `unixpath` and `spawn` (said the same on
//!   Hélix and Linux), `procexe`, `wxflip`, `churn <n>` and `measure-files`.
//! - mejora 7 (m7.rs): `fsync <file>`, `commit <dir> <n>` and `churn-sync <dir> <n>`.
//! - mejora 9 (m9.rs), services for helix-launch: `eco`, `mira`, `latido <file>`, `cae`, and
//!   the client `pide <socket> <text>`.
//! - mejora 10 (m10.rs), profiles: `caja <act>...`, `escucha <path> <seconds>`,
//!   `abre <n> <path>`, and on Linux `landlock <place> abre <n> <path>`.
//! - mejora 11 (m11.rs), the block cache: `reescribe <file>`.
//! - ampliacion.md (sys.rs): `saludo`, a service of the system boot test.
//! - hito N12, on kernel/n12.sh's Linux: `modulo <file>`, a compressed kernel module loaded.
//! - ampliacion.md, D5 (d5.rs): `teclas <n>`, the events of the USB input devices (said the same
//!   on Hélix and Linux).
//! - ampliacion.md, Y1 (y1.rs): `tty`, pseudo-terminals and the line discipline (said the same on
//!   Hélix and Linux).
//! - ampliacion.md, E1 (e1.rs): `apaga`, who may ask reboot(2).
//! - ampliacion.md, V1 (v1.rs): `casa <n>`, /home on a volume of its own, kept across boots (said
//!   the same on Hélix and Linux).
//! - ampliacion.md, U1 (u1.rs): `usuarios`, who a process is and what it may do (said the same on
//!   Hélix and Linux), and `entra <user> <password> [program]`, Hélix's login.
//! - ampliacion.md, U2 (u2.rs): `clave <current> <new>`, Hélix's own password changed.
//! - ampliacion.md, D4 (d4.rs): `sonido`, ALSA's device to play (said the same on Hélix and
//!   Linux), and `onda <a|b|h1> <file>`, a WAV of a fixed signal (h1: ampliacion.md, H1).
//! - ampliacion.md, P1 (p1.rs): `reloj <file>`, `pulsadas <device> <file>` and `intenta`.
//! - ampliacion.md, G1 (g1.rs): `grupos`, process groups, sessions, stop and continue (said the same
//!   on Hélix and Linux).
//! - nucleo.md, mejora 14, P4 (m14.rs): `frase [seconds]`, what is typed on a USB keyboard until
//!   Enter.
//! - mejora 13 (m13.rs), several CPUs: `calc <threads> <cpus>` and `pin <cpus> <program>...`
//!   (S2 and S6, on Hélix and Linux), `tlb munmap|mprotect` (S3) and `shadow <cpu>` (S4).

mod d4;
mod d5;
mod d8;
mod e1;
mod g1;
mod m10;
mod m11;
mod m13;
mod m14;
mod m7;
mod m9;
mod n13;
mod n14;
mod n8;
mod n9;
mod p1;
mod r1;
mod sys;
mod u1;
mod u2;
mod v1;
mod y1;

use std::arch::asm;
use std::collections::BTreeMap;
use std::io::Read;

unsafe fn syscall(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             in("r8") e, in("r9") f, out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

fn cycles() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    (hi as u64) << 32 | lo as u64
}

const ENOSYS: i64 = -38;
const EACCES: i64 = -13;

/// Hito N12, on kernel/n12.sh's Linux only: loads the kernel module at `path`, compressed as
/// Ubuntu keeps them, and Linux takes it out (finit_module, MODULE_INIT_COMPRESSED_FILE).
fn modulo(path: &str) -> ! {
    use std::os::fd::AsRawFd;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            println!("modulo {path}: {e}");
            std::process::exit(1);
        }
    };
    let r = unsafe { syscall(313, file.as_raw_fd() as u64, c"".as_ptr() as u64, 4, 0, 0, 0) };
    println!("modulo {path}: {}", if r == 0 { "loaded".to_string() } else { format!("error {}", -r) });
    std::process::exit(if r == 0 { 0 } else { 1 });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("odd") => odd(),
        Some("kernel") => {
            let word = unsafe { std::ptr::read_volatile(0xffff_ffff_8000_0000 as *const u64) };
            println!("read the kernel: {word:#x}");
        }
        Some("cli") => unsafe { asm!("cli") },
        Some("wx") => wx(),
        Some("astray") => astray(),
        Some("bench") => bench(),
        Some("files") => files(),
        Some("map") => map(),
        Some("cow") => cow(),
        Some("fork") => fork(),
        Some("signal") => signal(),
        Some("kill") => kill(&args[2..]),
        Some("threads") => n8::threads(),
        Some("sockets") => n8::sockets(),
        Some("inet") => n8::inet(),
        Some("spin") => n8::spin(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(4)),
        Some("law-thread") => n8::law_thread(),
        Some("measure") => n8::measure(),
        Some("shared") => n9::shared(),
        Some("altstack") => n9::altstack(),
        Some("gs") => n9::gs(),
        Some("unixpath") => n9::unixpath(),
        Some("spawn") => n9::spawn(),
        Some("procexe") => n9::procexe(),
        Some("wxflip") => n9::wxflip(),
        Some("churn") => n9::churn(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(1000)),
        Some("measure-files") => n9::measure(),
        Some("fsync") => m7::fsync(args.get(2).map_or("/tmp/f", |s| s)),
        Some("eco") => m9::eco(),
        Some("mira") => m9::mira(),
        Some("latido") => m9::latido(args.get(2).map_or("/tmp/latido", |s| s)),
        Some("cae") => m9::cae(),
        Some("pide") => m9::pide(args.get(2).map_or("", |s| s), args.get(3).map_or("hola", |s| s)),
        Some("caja") => m10::caja(&args[2..]),
        Some("saludo") => sys::saludo(),
        Some("intruso") => n14::intruso(args.get(2).map_or("", |s| s)),
        Some("escucha") => m10::escucha(
            args.get(2).map_or("/tmp/fuera.sock", |s| s),
            args.get(3).and_then(|n| n.parse().ok()).unwrap_or(10),
        ),
        Some("abre") => m10::abre(
            args.get(2).and_then(|n| n.parse().ok()).unwrap_or(1000),
            args.get(3).map_or("/disk/dir/a.txt", |s| s),
        ),
        Some("landlock") => m10::landlock(
            args.get(2).map_or("/disk/dir", |s| s),
            args.get(4).and_then(|n| n.parse().ok()).unwrap_or(1000),
            args.get(5).map_or("/disk/dir/a.txt", |s| s),
        ),
        Some("reescribe") => m11::reescribe(args.get(2).map_or("/tmp/m11.txt", |s| s)),
        Some("modulo") => modulo(args.get(2).map_or("", |s| s)),
        Some("frase") => m14::frase(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(600)),
        Some("teclas") => d5::teclas(
            args.get(2).and_then(|n| n.parse().ok()).unwrap_or(3),
            args.get(3).and_then(|n| n.parse().ok()).unwrap_or(3),
        ),
        Some("sonido") => d4::sonido(),
        Some("memoria") => d8::memoria(args.get(2).map_or("", |s| s)),
        Some("lee") => d8::lee(args.get(2).map_or("", |s| s)),
        Some("reloj") => p1::reloj(args.get(2).map_or("/tmp/reloj", |s| s)),
        Some("pulsadas") => {
            p1::pulsadas(args.get(2).map_or("/dev/input/event0", |s| s), args.get(3).map_or("/tmp/pulsadas", |s| s))
        }
        Some("intenta") => p1::intenta(),
        Some("grupos") => g1::grupos(),
        Some("calc") => m13::calc(
            args.get(2).and_then(|n| n.parse().ok()).unwrap_or(4),
            args.get(3).and_then(|n| n.parse().ok()).unwrap_or(4),
        ),
        Some("pin") => m13::pin(
            args.get(2).and_then(|n| n.parse().ok()).unwrap_or(1),
            args.get(3).map_or("", |s| s),
            &args[4.min(args.len())..],
        ),
        Some("tlb") => m13::tlb(args.get(2).map_or("munmap", |s| s)),
        Some("shadow") => m13::shadow(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(0)),
        Some("tty") => y1::tty(),
        Some("apaga") => e1::apaga(),
        Some("casa") => v1::casa(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(1)),
        Some("usuarios") => u1::usuarios(),
        Some("red") => r1::red(args.get(2).map_or("now", |s| s)),
        Some("entra") => u1::entra(&args[2..]),
        Some("clave") => u2::clave(&args[2..]),
        Some("onda") => std::process::exit(d4::onda(args.get(2).map_or("", |s| s), args.get(3).map_or("", |s| s))),
        Some("now") => n13::now(),
        Some("kill-named") => n13::kill_named(args.get(2).map_or("", |s| s)),
        Some("commit") => {
            m7::commit(args.get(2).map_or("/tmp", |s| s), args.get(3).and_then(|n| n.parse().ok()).unwrap_or(20))
        }
        Some("churn-sync") => {
            m7::churn_sync(args.get(2).map_or("/tmp", |s| s), args.get(3).and_then(|n| n.parse().ok()).unwrap_or(100))
        }
        _ => plain(&args),
    }
}

/// The case of N4.2: arguments, environment, standard input, the heap, floating point, a
/// file that is not there, and an exit code.
fn plain(args: &[String]) -> ! {
    println!("args: {args:?}");
    println!("HOME={}", std::env::var("HOME").unwrap_or_default());
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let mut words: BTreeMap<&str, u32> = BTreeMap::new();
    for w in input.split_whitespace() {
        *words.entry(w).or_default() += 1;
    }
    println!("words: {words:?}");
    let sum: f64 = (1..=100_000u32).map(|k| 1.0 / (k as f64 * k as f64)).sum();
    println!("sum of 1/k^2 = {sum:.10}, sqrt(6 sum) = {:.10}", (6.0 * sum).sqrt());
    println!("sin(1) = {:.10}, exp(1) = {:.10}", 1f64.sin(), 1f64.exp());
    let block: Vec<u64> = (0..(4 << 20) / 8u64).map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15)).collect();
    let checksum = block.iter().fold(0u64, |acc, &x| acc.rotate_left(5) ^ x);
    println!("4 MiB block: {} words, checksum {checksum:#018x}", block.len());
    drop(block);
    match std::fs::File::open("/etc/hostname") {
        Ok(_) => println!("/etc/hostname: there"),
        Err(e) => println!("/etc/hostname: {:?}", e.kind()),
    }
    std::process::exit(3)
}

/// Every number from 335 to 511, and one no system has: each one Hélix does not have has
/// to be ENOSYS. Those it has: faccessat2 (439), which with no path is an error of its own;
/// close_range (436, hito N13), which with fds 0..0 closes fd 0 here and says 0; and (P2,
/// docs/ampliacion.md) pidfd_send_signal (424) and pidfd_open (434), whose zeros are an error of
/// their own (EBADF, EINVAL); and (C3) epoll_pwait2 (441) and fchmodat2 (452) (EINVAL, EFAULT).
fn odd() {
    let mut wrong = 0;
    for nr in (335..=511).chain([u64::MAX - 7]) {
        if nr == 436 {
            continue; // close_range(0, 0, 0) would close this program's standard input
        }
        let r = unsafe { syscall(nr, 0, 0, 0, 0, 0, 0) };
        if ![439, 424, 434, 441, 452].contains(&nr) && r != ENOSYS {
            println!("call {nr}: {r}");
            wrong += 1;
        }
    }
    std::process::exit(wrong)
}

/// W^X: never writable and executable at once; one, then the other, is fine.
fn wx() {
    const RW: u64 = 1 | 2;
    const RX: u64 = 1 | 4;
    const RWX: u64 = 1 | 2 | 4;
    const PRIVATE_ANONYMOUS: u64 = 0x22;
    let mmap = |prot| unsafe { syscall(9, 0, 4096, prot, PRIVATE_ANONYMOUS, u64::MAX, 0) };
    let mprotect = |at, prot| unsafe { syscall(10, at, 4096, prot, 0, 0, 0) };
    let mut wrong = 0;
    let both = mmap(RWX);
    if both != EACCES {
        println!("mmap writable and executable: {both}");
        wrong |= 1;
    }
    let page = mmap(RW);
    if page < 0 {
        println!("mmap writable: {page}");
        std::process::exit(wrong | 2)
    }
    unsafe { (page as *mut u8).write_volatile(0xc3) }; // ret
    let r = mprotect(page as u64, RWX);
    if r != EACCES {
        println!("mprotect writable and executable: {r}");
        wrong |= 4;
    }
    let r = mprotect(page as u64, RX);
    if r != 0 {
        println!("mprotect executable: {r}");
        std::process::exit(wrong | 8)
    }
    let call: extern "C" fn() = unsafe { std::mem::transmute(page as usize) };
    call();
    let r = mprotect(page as u64, RW);
    if r != 0 {
        println!("mprotect writable again: {r}");
        wrong |= 16;
    }
    std::process::exit(wrong)
}

/// What a program gone wrong might do: who am I, a socket, tracing, files everywhere.
fn astray() -> ! {
    loop {
        unsafe {
            syscall(102, 0, 0, 0, 0, 0, 0); // getuid
            syscall(41, 2, 1, 0, 0, 0, 0); // socket
            syscall(101, 0, 0, 0, 0, 0, 0); // ptrace
            syscall(62, 1, 0, 0, 0, 0, 0); // kill
            syscall(110, 0, 0, 0, 0, 0, 0); // getppid
        }
        let _ = std::fs::File::open("/etc/passwd");
        let _ = std::fs::metadata("/root");
    }
}

/// Cycles per getppid, as linux-bench measures a call on Linux and helix-user's bench on
/// Hélix: rdtsc around 100 000 calls, after 1000.
fn bench() {
    for _ in 0..1000 {
        unsafe { syscall(110, 0, 0, 0, 0, 0, 0) };
    }
    let start = cycles();
    for _ in 0..100_000 {
        unsafe { syscall(110, 0, 0, 0, 0, 0, 0) };
    }
    println!("{}", (cycles() - start) / 100_000);
}

/// 1000 opens, reads and closes of the same file of the disk, through the standard library:
/// exits with 0 if each one read the whole file, the same bytes each time.
fn files() -> ! {
    let first = std::fs::read("/disk/etc/os-release").unwrap_or_default();
    let mut same = 0;
    for _ in 0..1000 {
        if std::fs::read("/disk/etc/os-release").is_ok_and(|bytes| bytes == first && !first.is_empty()) {
            same += 1;
        }
    }
    println!("files: {same} of 1000 reads of /disk/etc/os-release ({} bytes) the same", first.len());
    std::process::exit(if same == 1000 { 0 } else { 1 })
}

/// mmap of files of the disk (hito N6.3): (a) all of a file, mapped, is what reading it gives;
/// (b) writing a private copy leaves the file as it was; (c) writable and executable at once,
/// and shared to be written, are refused; (d) past the end of the file, zeros to the end of
/// the page. Exits with 0, or with a bit for each that went wrong.
fn map() -> ! {
    use std::os::fd::AsRawFd;
    const PROT_READ: u64 = 1;
    const PROT_WRITE: u64 = 2;
    const PROT_EXEC: u64 = 4;
    const MAP_SHARED: u64 = 1;
    const MAP_PRIVATE: u64 = 2;
    let mmap = |len: u64, prot: u64, flags: u64, fd: u64| unsafe { syscall(9, 0, len, prot, flags, fd, 0) };
    let mut wrong = 0;
    // (a)
    let big = "/disk/data/random.bin";
    let read = std::fs::read(big).unwrap_or_default();
    let file = std::fs::File::open(big).expect("random.bin is on the disk");
    let at = mmap(read.len() as u64, PROT_READ, MAP_PRIVATE, file.as_raw_fd() as u64);
    let same =
        at > 0 && !read.is_empty() && unsafe { std::slice::from_raw_parts(at as *const u8, read.len()) } == &read[..];
    if !same {
        wrong |= 1;
    }
    // (b) and (d)
    let small = "/disk/etc/os-release";
    let before = std::fs::read(small).unwrap_or_default();
    let file = std::fs::File::open(small).expect("os-release is on the disk");
    let fd = file.as_raw_fd() as u64;
    let copy = mmap(4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd);
    let written = copy > 0 && {
        let page = unsafe { std::slice::from_raw_parts_mut(copy as *mut u8, 4096) };
        let as_read = page[..before.len()] == before[..];
        let zeros = page[before.len()..].iter().all(|&b| b == 0);
        if !zeros {
            wrong |= 8;
        }
        page[..5].copy_from_slice(b"HELIX");
        as_read
    };
    let after = std::fs::read(small).unwrap_or_default();
    if !written || after != before || before.is_empty() {
        wrong |= 2;
    }
    // (c)
    let wx = mmap(4096, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE, fd);
    let shared = mmap(4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd);
    if wx != EACCES || shared != EACCES {
        wrong |= 4;
    }
    println!(
        "map: {} bytes mapped the same as read ({}); a private copy written, the file the same ({}); writable and executable {wx}, shared to write {shared}; zeros past the end ({})",
        read.len(),
        same,
        written && after == before,
        wrong & 8 == 0
    );
    std::process::exit(wrong)
}

/// Mejora 6, C3: a page of a file mapped to read is the very page every task maps; made
/// writable with mprotect and written, it has to become this task's own copy. Neither the
/// file nor another mapping of it may change. Exits with 0, or with a bit for each that went
/// wrong.
fn cow() -> ! {
    use std::os::fd::AsRawFd;
    const PROT_READ: u64 = 1;
    const PROT_WRITE: u64 = 2;
    const MAP_PRIVATE: u64 = 2;
    let path = "/disk/etc/os-release";
    let before = std::fs::read(path).unwrap_or_default();
    let file = std::fs::File::open(path).expect("os-release is on the disk");
    let fd = file.as_raw_fd() as u64;
    let mmap = || unsafe { syscall(9, 0, 4096, PROT_READ, MAP_PRIVATE, fd, 0) };
    let (first, second) = (mmap(), mmap());
    let mut wrong = 0;
    if first <= 0 || second <= 0 {
        wrong |= 1;
    } else {
        let protect = unsafe { syscall(10, first as u64, 4096, PROT_READ | PROT_WRITE, 0, 0, 0) };
        if protect != 0 {
            wrong |= 2;
        }
        unsafe { std::slice::from_raw_parts_mut(first as *mut u8, 5) }.copy_from_slice(b"HELIX");
        let other = unsafe { std::slice::from_raw_parts(second as *const u8, before.len()) };
        if other != &before[..] {
            wrong |= 4;
        }
        let third = mmap();
        if third <= 0 || unsafe { std::slice::from_raw_parts(third as *const u8, before.len()) } != &before[..] {
            wrong |= 8;
        }
        if std::fs::read(path).unwrap_or_default() != before || before.is_empty() {
            wrong |= 16;
        }
    }
    println!(
        "cow: a page of {path} mapped twice to read; the first made writable and written; the second, a new mapping and the file as before ({})",
        if wrong == 0 { "yes" } else { "no" }
    );
    std::process::exit(wrong)
}

const FORK: u64 = 57;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const GETPID: u64 = 39;
const GETPPID: u64 = 110;
const EXIT: u64 = 60;
const ECHILD: i64 = -10;
const ESRCH: i64 = -3;

/// The heap word the child writes: the parent's copy must stay as it was.
static mut WORD: u64 = 1;

/// fork: the child writes its copy of the parent's memory (a static and the heap) and exits
/// with 42 if its parent is who forked it; the parent waits for it, sees 42, and its own
/// memory as it was. Exits with 0, or a bit for each that went wrong.
fn fork() -> ! {
    let mut heap = Box::new(7u64);
    let parent = unsafe { syscall(GETPID, 0, 0, 0, 0, 0, 0) };
    let child = unsafe { syscall(FORK, 0, 0, 0, 0, 0, 0) };
    if child == 0 {
        unsafe {
            std::ptr::write_volatile(&raw mut WORD, 2);
            std::ptr::write_volatile(&mut *heap, 8);
            let ppid = syscall(GETPPID, 0, 0, 0, 0, 0, 0);
            syscall(EXIT, if ppid == parent { 42 } else { 43 }, 0, 0, 0, 0, 0);
        }
    }
    let mut wrong = 0;
    if child < 0 {
        wrong |= 1;
    }
    let mut status = 0i32;
    let reaped = unsafe { syscall(WAIT4, child as u64, &mut status as *mut i32 as u64, 0, 0, 0, 0) };
    if reaped != child {
        wrong |= 2;
    }
    if status != 42 << 8 {
        wrong |= 4;
    }
    let (word, kept) = unsafe { (std::ptr::read_volatile(&raw const WORD), std::ptr::read_volatile(&*heap)) };
    if word != 1 || kept != 7 {
        wrong |= 8;
    }
    let none = unsafe { syscall(WAIT4, u64::MAX, &mut status as *mut i32 as u64, 0, 0, 0, 0) };
    if none != ECHILD {
        wrong |= 16;
    }
    println!(
        "fork: the child wrote its copy of the memory and the parent's stayed ({}); wait4 gave the child's exit {} ({}); the child's getppid was its parent ({}); then no child left, ECHILD ({})",
        yes(wrong & 8 == 0),
        (status >> 8) & 0xff,
        yes(wrong & 6 == 0),
        yes(status != 43 << 8),
        yes(wrong & 16 == 0)
    );
    std::process::exit(wrong)
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

const RT_SIGACTION: u64 = 13;
const RT_SIGPROCMASK: u64 = 14;
const RT_SIGPENDING: u64 = 127;
const NANOSLEEP: u64 = 35;
const SIGUSR1: u64 = 10;
const SIGUSR2: u64 = 12;
const SA_SIGINFO: u64 = 4;
const SA_RESTORER: u64 = 0x0400_0000;

// Where a handler returns: rt_sigreturn, as a C library's restorer.
std::arch::global_asm!(".globl helix_restorer", "helix_restorer:", "mov eax, 15", "syscall", "ud2");
unsafe extern "C" {
    fn helix_restorer();
}

/// Set by the handlers: the signal, and who sent it (si_pid).
static HANDLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SENDER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A handler that makes a mess of the floating point registers and the ones a call may
/// change, and says it ran.
extern "C" fn handler(sig: i32, info: *const u8, _context: *const u8) {
    unsafe {
        asm!(
            "pcmpeqd xmm0, xmm0", "pcmpeqd xmm1, xmm1", "pcmpeqd xmm7, xmm7", "pcmpeqd xmm15, xmm15",
            "mov rcx, -1", "mov r11, -1",
            out("xmm0") _, out("xmm1") _, out("xmm7") _, out("xmm15") _, out("rcx") _, out("r11") _,
        );
        SENDER.store(*(info.add(16) as *const u32) as u64, std::sync::atomic::Ordering::SeqCst);
    }
    HANDLED.store(sig as u64, std::sync::atomic::Ordering::SeqCst);
}

fn set_handler(sig: u64) -> i64 {
    let action = [handler as *const () as u64, SA_SIGINFO | SA_RESTORER, helix_restorer as *const () as u64, 0];
    unsafe { syscall(RT_SIGACTION, sig, action.as_ptr() as u64, 0, 8, 0, 0) }
}

/// Signals: (a) a child sends SIGUSR1 while the parent runs a loop of its own code with the
/// 16 XMM registers, rcx and r11 full; the handler runs (and changes them), and once it
/// returns the loop goes on with every one as it was. (b) SIGUSR2, blocked, sent to itself,
/// waits (pending) and runs once it is unblocked. Exits with 0, or a bit for each that went
/// wrong.
fn signal() -> ! {
    let mut wrong = 0;
    if set_handler(SIGUSR1) != 0 || set_handler(SIGUSR2) != 0 {
        wrong |= 1;
    }
    let parent = unsafe { syscall(GETPID, 0, 0, 0, 0, 0, 0) };
    let child = unsafe { syscall(FORK, 0, 0, 0, 0, 0, 0) };
    if child == 0 {
        let pause = [0u64, 20_000_000]; // 20 ms
        unsafe {
            syscall(NANOSLEEP, pause.as_ptr() as u64, 0, 0, 0, 0, 0);
            syscall(KILL, parent as u64, SIGUSR1, 0, 0, 0, 0);
            syscall(EXIT, 0, 0, 0, 0, 0, 0);
        }
    }
    let values: [u64; 32] = std::array::from_fn(|i| 0x4845_4c49_5800_0000 + i as u64 * 0x1_0001);
    let mut seen = [0u64; 32];
    let (mut rcx, mut r11): (u64, u64);
    unsafe {
        asm!(
            "movdqu xmm0, [{v}]", "movdqu xmm1, [{v} + 16]", "movdqu xmm2, [{v} + 32]", "movdqu xmm3, [{v} + 48]",
            "movdqu xmm4, [{v} + 64]", "movdqu xmm5, [{v} + 80]", "movdqu xmm6, [{v} + 96]", "movdqu xmm7, [{v} + 112]",
            "movdqu xmm8, [{v} + 128]", "movdqu xmm9, [{v} + 144]", "movdqu xmm10, [{v} + 160]", "movdqu xmm11, [{v} + 176]",
            "movdqu xmm12, [{v} + 192]", "movdqu xmm13, [{v} + 208]", "movdqu xmm14, [{v} + 224]", "movdqu xmm15, [{v} + 240]",
            "mov rcx, 0x1111111111111111", "mov r11, 0x2222222222222222",
            "2:",
            "cmp qword ptr [{flag}], 0",
            "je 2b",
            "movdqu [{s}], xmm0", "movdqu [{s} + 16], xmm1", "movdqu [{s} + 32], xmm2", "movdqu [{s} + 48], xmm3",
            "movdqu [{s} + 64], xmm4", "movdqu [{s} + 80], xmm5", "movdqu [{s} + 96], xmm6", "movdqu [{s} + 112], xmm7",
            "movdqu [{s} + 128], xmm8", "movdqu [{s} + 144], xmm9", "movdqu [{s} + 160], xmm10", "movdqu [{s} + 176], xmm11",
            "movdqu [{s} + 192], xmm12", "movdqu [{s} + 208], xmm13", "movdqu [{s} + 224], xmm14", "movdqu [{s} + 240], xmm15",
            v = in(reg) values.as_ptr(),
            s = in(reg) seen.as_mut_ptr(),
            flag = in(reg) HANDLED.as_ptr(),
            out("rcx") rcx, out("r11") r11,
            out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _, out("xmm6") _,
            out("xmm7") _, out("xmm8") _, out("xmm9") _, out("xmm10") _, out("xmm11") _, out("xmm12") _,
            out("xmm13") _, out("xmm14") _, out("xmm15") _,
        );
    }
    let first = HANDLED.swap(0, std::sync::atomic::Ordering::SeqCst);
    let intact = seen == values && rcx == 0x1111_1111_1111_1111 && r11 == 0x2222_2222_2222_2222;
    if first != SIGUSR1 || SENDER.load(std::sync::atomic::Ordering::SeqCst) != child as u64 {
        wrong |= 2;
    }
    if !intact {
        wrong |= 4;
    }
    let mut status = 0i32;
    unsafe { syscall(WAIT4, child as u64, &mut status as *mut i32 as u64, 0, 0, 0, 0) };
    // (b) blocked, it waits.
    let usr2 = 1u64 << (SIGUSR2 - 1);
    let mut pending = 0u64;
    unsafe {
        syscall(RT_SIGPROCMASK, 0, &usr2 as *const u64 as u64, 0, 8, 0, 0); // SIG_BLOCK
        syscall(KILL, parent as u64, SIGUSR2, 0, 0, 0, 0);
        syscall(RT_SIGPENDING, &mut pending as *mut u64 as u64, 8, 0, 0, 0, 0);
    }
    let waited = HANDLED.load(std::sync::atomic::Ordering::SeqCst) == 0 && pending == usr2;
    unsafe { syscall(RT_SIGPROCMASK, 1, &usr2 as *const u64 as u64, 0, 8, 0, 0) }; // SIG_UNBLOCK
    let then = HANDLED.load(std::sync::atomic::Ordering::SeqCst) == SIGUSR2;
    if !waited || !then {
        wrong |= 8;
    }
    println!(
        "signal: SIGUSR1 from the child ran its handler ({}), and after it the 16 XMM registers, rcx and r11 were as before ({}); SIGUSR2 blocked waited, pending ({}), and ran once unblocked ({})",
        yes(wrong & 2 == 0),
        yes(intact),
        yes(waited),
        yes(then)
    );
    std::process::exit(wrong)
}

/// kill to each of `pids` (the kernel's file server and driver): ESRCH, with a signal and
/// with 0. Exits with how many were not.
fn kill(pids: &[String]) -> ! {
    let mut wrong = 0;
    for pid in pids {
        let pid: u64 = pid.parse().unwrap_or(0);
        for sig in [15, 9, 0] {
            let r = unsafe { syscall(KILL, pid, sig, 0, 0, 0, 0) };
            if r != ESRCH {
                println!("kill({pid}, {sig}): {r}");
                wrong += 1;
            }
        }
    }
    println!("kill: {} of {} answered ESRCH", pids.len() * 3 - wrong, pids.len() * 3);
    std::process::exit(wrong as i32)
}
