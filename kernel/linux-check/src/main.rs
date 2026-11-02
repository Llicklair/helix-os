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
//! - `cow`: writes a page of a file mapped to read, after mprotect (mejora 6, C3).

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
/// to be ENOSYS. (faccessat2, 439, is one it has: with no path, it is an error of its own.)
fn odd() {
    let mut wrong = 0;
    for nr in (335..=511).chain([u64::MAX - 7]) {
        let r = unsafe { syscall(nr, 0, 0, 0, 0, 0, 0) };
        if nr != 439 && r != ENOSYS {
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
