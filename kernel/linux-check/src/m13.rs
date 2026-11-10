//! The modes of mejora 13 (docs/nucleo.md), run by Hélix's boot test (tests_m13.rs), and `calc`
//! and `pin` on Linux too (kernel/m13-linux.sh, S6):
//! - `calc <threads> <cpus>` (S2, S6): that many threads of pure computation, without a system
//!   call in their loops, on the first `cpus` CPUs: how long they took.
//! - `pin <cpus> <program> <args>...` (S2, S6): the program, on the first `cpus` CPUs (it and
//!   all it starts); how long it took goes to the standard error.
//! - `tlb munmap` and `tlb mprotect` (S3): three threads, one on each of CPUs 1 to 3, read (or
//!   write) a page that the first thread, on CPU 0, takes away (munmap), or leaves only to read
//!   (mprotect). From the moment the call returns, every access of the others has to fault
//!   (SIGSEGV): none may get through.
//! - `shadow <cpu>` (S4): on CPU `cpu` alone, it reads /etc/shadow.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{helix_restorer, syscall};

const MMAP: u64 = 9;
const MPROTECT: u64 = 10;
const MUNMAP: u64 = 11;
const RT_SIGACTION: u64 = 13;
const EXIT: u64 = 60;
const SCHED_SETAFFINITY: u64 = 203;
const SCHED_GETAFFINITY: u64 = 204;
const PROT_READ: u64 = 1;
const PROT_RW: u64 = 3;
const MAP_PRIVATE_ANONYMOUS: u64 = 0x22;
const SIGSEGV: u64 = 11;
const SA_SIGINFO: u64 = 4;
const SA_RESTORER: u64 = 0x0400_0000;

fn first_cpus(n: u32) -> u64 {
    if n >= 64 { u64::MAX } else { (1u64 << n) - 1 }
}

/// The calling thread runs only on the CPUs of `mask` from now on, and so do the threads and
/// processes it makes: 0, or an error.
fn pin_to(mask: u64) -> i64 {
    unsafe { syscall(SCHED_SETAFFINITY, 0, 8, &mask as *const u64 as u64, 0, 0, 0) }
}

/// The CPUs the calling thread may run on, one bit each.
fn affinity() -> u64 {
    let mut mask = 0u64;
    let r = unsafe { syscall(SCHED_GETAFFINITY, 0, 8, &mut mask as *mut u64 as u64, 0, 0, 0) };
    if r < 0 { 0 } else { mask }
}

/// The work of one thread: a xorshift, ROUNDS times, and nothing else in the loop.
const ROUNDS: u64 = 1 << 24;

fn work(seed: u64) -> u64 {
    let mut x = seed | 1;
    for _ in 0..ROUNDS {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    std::hint::black_box(x)
}

pub fn calc(threads: usize, cpus: u32) -> ! {
    if pin_to(first_cpus(cpus)) != 0 {
        println!("calc: it cannot run on {cpus} CPUs");
        std::process::exit(1);
    }
    let start = Instant::now();
    let handles: Vec<_> =
        (0..threads).map(|i| std::thread::spawn(move || work((i as u64 + 1) * 0x9e37_79b9_7f4a_7c15))).collect();
    let sum = handles.into_iter().fold(0u64, |s, h| s ^ h.join().unwrap_or(0));
    let ms = start.elapsed().as_millis();
    println!("calc: {threads} threads on {cpus} CPUs (affinity {:#x}): {ms} ms ({sum:016x})", affinity());
    std::process::exit(0)
}

pub fn pin(cpus: u32, program: &str, args: &[String]) -> ! {
    if pin_to(first_cpus(cpus)) != 0 {
        eprintln!("pin: it cannot run on {cpus} CPUs");
        std::process::exit(1);
    }
    let start = Instant::now();
    let status = std::process::Command::new(program).args(args).status();
    let ms = start.elapsed().as_millis();
    let code = status.ok().and_then(|s| s.code()).unwrap_or(127);
    eprintln!("pin: {program} on {cpus} CPUs (affinity {:#x}): {ms} ms, exit {code}", affinity());
    std::process::exit(code)
}

static PAGE: AtomicU64 = AtomicU64::new(0);
/// Set by the first thread as soon as munmap or mprotect has returned.
static RETURNED: AtomicBool = AtomicBool::new(false);
static READY: AtomicU32 = AtomicU32::new(0);
static ACCESSES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Accesses made after the call had returned that did not fault.
static GOT_THROUGH: AtomicU32 = AtomicU32::new(0);
static FAULTED: AtomicU32 = AtomicU32::new(0);
/// Threads that are not on the one CPU they asked for.
static ELSEWHERE: AtomicU32 = AtomicU32::new(0);

/// SIGSEGV: the access faulted, as it had to. Only this thread ends.
extern "C" fn on_fault(_sig: i32, _info: *const u8, _context: *mut u8) {
    FAULTED.fetch_add(1, Ordering::SeqCst);
    unsafe { syscall(EXIT, 0, 0, 0, 0, 0, 0) };
}

/// One of the three on CPU `k`: reads (or writes) the page until it faults. Whether the call
/// had returned is read before each access, so an access that gets through after it did is
/// one that read (or wrote) what was no longer there.
fn accessor(k: usize, write: bool) {
    if pin_to(1 << k) != 0 || affinity() != 1 << k {
        ELSEWHERE.fetch_add(1, Ordering::SeqCst);
    }
    READY.fetch_add(1, Ordering::SeqCst);
    let page = PAGE.load(Ordering::SeqCst) as *mut u64;
    loop {
        let returned = RETURNED.load(Ordering::SeqCst);
        if write {
            unsafe { page.write_volatile(k as u64) };
        } else {
            std::hint::black_box(unsafe { page.read_volatile() });
        }
        ACCESSES[k].fetch_add(1, Ordering::Relaxed);
        if returned {
            GOT_THROUGH.fetch_add(1, Ordering::SeqCst);
            unsafe { syscall(EXIT, 0, 0, 0, 0, 0, 0) };
        }
    }
}

/// Waits until `done`, for 10 s at most; whether it came.
fn wait_until(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while !done() {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

pub fn tlb(how: &str) -> ! {
    let write = how == "mprotect";
    let page = unsafe { syscall(MMAP, 0, 4096, PROT_RW, MAP_PRIVATE_ANONYMOUS, u64::MAX, 0) };
    if page < 0 {
        println!("tlb {how}: mmap failed ({page})");
        std::process::exit(1);
    }
    unsafe { (page as *mut u64).write_volatile(0x4845_4c49_5800_0013) }; // there, before the others read it
    PAGE.store(page as u64, Ordering::SeqCst);
    let action = [on_fault as *const () as u64, SA_SIGINFO | SA_RESTORER, helix_restorer as *const () as u64, 0];
    let handler = unsafe { syscall(RT_SIGACTION, SIGSEGV, action.as_ptr() as u64, 0, 8, 0, 0) };
    let main_pinned = pin_to(1) == 0 && affinity() == 1;
    for k in 1..=3 {
        std::thread::spawn(move || accessor(k, write));
    }
    let running = wait_until(|| {
        READY.load(Ordering::SeqCst) == 3 && (1..=3).all(|k| ACCESSES[k].load(Ordering::Relaxed) >= 1000)
    });
    let before: Vec<u64> = (1..=3).map(|k| ACCESSES[k].load(Ordering::Relaxed)).collect();
    let call = if write {
        unsafe { syscall(MPROTECT, page as u64, 4096, PROT_READ, 0, 0, 0) }
    } else {
        unsafe { syscall(MUNMAP, page as u64, 4096, 0, 0, 0, 0) }
    };
    RETURNED.store(true, Ordering::SeqCst);
    let ended = wait_until(|| FAULTED.load(Ordering::SeqCst) + GOT_THROUGH.load(Ordering::SeqCst) == 3);
    let (faulted, through, elsewhere) =
        (FAULTED.load(Ordering::SeqCst), GOT_THROUGH.load(Ordering::SeqCst), ELSEWHERE.load(Ordering::SeqCst));
    let verb = if write { "writing" } else { "reading" };
    println!(
        "tlb {how}: 3 threads, one on each of CPUs 1 to 3 ({} elsewhere), {verb} the page ({} {} {} times before the call, all of them {}); the first, on CPU 0 ({}), {how}: {call}; after it returned: {faulted} faulted (SIGSEGV), {through} got through ({})",
        elsewhere,
        before[0],
        before[1],
        before[2],
        if running { "at once" } else { "NOT all running" },
        if main_pinned { "pinned" } else { "NOT pinned" },
        if ended { "all ended" } else { "NOT all ended" }
    );
    let fine =
        handler == 0 && running && main_pinned && call == 0 && ended && faulted == 3 && through == 0 && elsewhere == 0;
    std::process::exit(if fine { 0 } else { 1 })
}

pub fn shadow(cpu: u32) -> ! {
    let pinned = pin_to(1 << cpu) == 0 && affinity() == 1 << cpu;
    let read = std::fs::read("/etc/shadow");
    println!(
        "shadow: on CPU {cpu} ({}): {}",
        if pinned { "pinned" } else { "NOT pinned" },
        match &read {
            Ok(bytes) => format!("read {} bytes", bytes.len()),
            Err(e) => e.to_string(),
        }
    );
    std::process::exit(if pinned && read.is_err() { 0 } else { 1 })
}
