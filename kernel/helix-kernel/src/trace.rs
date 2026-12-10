//! A trace of the Linux calls of Wine's tasks (those whose name starts with "wine"), for building
//! hito N10, and of the desktop's (helix-kiosk and WebKit's processes, hito N13): only with the
//! `trace` feature (kernel/run.sh with TRACE=1), never in a boot test that counts. Each call that fails, and each execve, clone and exit, one line on the serial
//! port, with the path it named if it named one.

use crate::sched;
use crate::trap::TrapFrame;

fn traced(name: &str) -> bool {
    // Hito N15: the network's programs too (BusyBox's applets and Python).
    name.starts_with("wine")
        || name == "helix-kiosk"
        || name == "helix-display"
        || name.starts_with("WebKit")
        || name == "busybox"
        || name.starts_with("python3")
}

/// Where the call's path is, if it takes one: its argument's number.
fn path_argument(nr: u64) -> Option<usize> {
    match nr {
        2 | 4 | 6 | 21 | 59 | 76 | 80 | 82 | 83 | 84 | 85 | 87 | 88 | 89 | 90 | 137 => Some(0),
        257 | 258 | 262 | 263 | 264 | 266 | 267 | 268 | 269 | 280 | 439 | 332 => Some(1),
        _ => None,
    }
}

/// What a traced program writes to its standard error (write and writev on descriptor 2): its
/// own words about why it stops (GLib's fatal messages, WebKit's), which otherwise go to a log
/// inside the machine. Up to 400 bytes a call, a line each.
fn stderr(id: u64, name: &str, nr: u64, f: &TrapFrame, result: i64) {
    if f.rdi != 2 || result <= 0 {
        return;
    }
    let buffers = match nr {
        1 => alloc::vec![(f.rsi, f.rdx)],
        20 => crate::linux::iovecs(f.rsi, f.rdx).unwrap_or_default(),
        _ => return,
    };
    let mut text = alloc::vec::Vec::new();
    for (at, len) in buffers {
        let take = (len as usize).min(400 - text.len());
        let start = text.len();
        text.resize(start + take, 0);
        if !crate::syscall::copy_from_user(at, &mut text[start..]) {
            text.truncate(start);
        }
        if text.len() >= 400 {
            break;
        }
    }
    for line in text.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
        kprintln!("T {id} {name} stderr: {} @{}ms", alloc::string::String::from_utf8_lossy(line), ms());
    }
}

/// Milliseconds since boot, at the end of the trace's lines: how long things take, and how often.
fn ms() -> u64 {
    crate::trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) * crate::linux::NS_PER_TICK / 1_000_000
}

pub fn done(nr: u64, f: &TrapFrame, result: i64) {
    let (id, name) = sched::current_task();
    if !traced(name) {
        return;
    }
    if matches!(nr, 1 | 20) {
        stderr(id, name, nr, f, result);
    }
    // A file mapped: where, and which file (to know whose code a fault is in).
    if nr == 9 && result >= 0 && f.r8 as i64 >= 0 {
        let path = crate::linux::fd_path(f.r8).unwrap_or_default();
        kprintln!(
            "T {id} {name} mmap {:#x}+{:#x} prot {} of {} at {:#x}",
            result,
            f.rsi,
            f.rdx,
            core::str::from_utf8(&path).unwrap_or("?"),
            f.r9
        );
        return;
    }
    if result >= 0 && !matches!(nr, 56 | 57 | 58 | 59 | 60 | 231 | 435) {
        return;
    }
    let args = [f.rdi, f.rsi, f.rdx, f.r10, f.r8, f.r9];
    // A futex wait that timed out: the time it asked for (a timespec, absolute or not), to tell a
    // short period of the program from a deadline taken wrong.
    if nr == 202 && result == -110 {
        let mut ts = [0u8; 16];
        if f.r10 != 0 && crate::syscall::copy_from_user(f.r10, &mut ts) {
            let s = u64::from_le_bytes(ts[..8].try_into().unwrap_or([0; 8]));
            let n = u64::from_le_bytes(ts[8..].try_into().unwrap_or([0; 8]));
            let wall = crate::linux::realtime_base_ns() + ms() * 1_000_000;
            kprintln!(
                "T {id} {name} futex {:#x} op {:#x} timed out; asked {s}.{n:09}, wall clock {}.{:09} @{}ms",
                f.rdi,
                f.rsi,
                wall / 1_000_000_000,
                wall % 1_000_000_000,
                ms()
            );
            return;
        }
    }
    let path = path_argument(nr).and_then(|i| crate::linux::path(args[i]).ok());
    let path = path.as_deref().map(|p| core::str::from_utf8(p).unwrap_or("?")).unwrap_or("");
    kprintln!(
        "T {id} {name} {}({:#x}, {:#x}, {:#x}, {:#x}) {path} = {result} @{}ms",
        crate::linux::name_of(nr),
        args[0],
        args[1],
        args[2],
        args[3],
        ms()
    );
}

/// A Linux task of Wine stopped by a fault: its registers and the code where it was.
pub fn fault(f: &TrapFrame, address: u64) {
    let (id, name) = sched::current_task();
    if !traced(name) {
        return;
    }
    let mut code = [0u8; 16];
    let read = crate::syscall::copy_from_user(f.rip, &mut code);
    kprintln!(
        "T {id} {name} FAULT vector {} error {:#x} at {:#x} address {address:#x} fs {:#x} gs {:#x} code {code:02x?} ({read}) @{}ms",
        f.vector,
        f.error,
        f.rip,
        sched::fs_base(),
        sched::gs_base(),
        ms()
    );
    kprintln!(
        "T {id} rax {:#x} rbx {:#x} rcx {:#x} rdx {:#x} rsi {:#x} rdi {:#x} rbp {:#x} rsp {:#x} r8 {:#x} r9 {:#x} r10 {:#x} r11 {:#x} r12 {:#x} r13 {:#x} r14 {:#x} r15 {:#x}",
        f.rax,
        f.rbx,
        f.rcx,
        f.rdx,
        f.rsi,
        f.rdi,
        f.rbp,
        f.rsp,
        f.r8,
        f.r9,
        f.r10,
        f.r11,
        f.r12,
        f.r13,
        f.r14,
        f.r15
    );
    // Who called it: Ubuntu 24.04 builds its packages with frame pointers, so the chain of saved
    // rbp gives each caller's return address; the mmap lines above say whose file each is in.
    let mut stack = [0u8; 64];
    if crate::syscall::copy_from_user(f.rsp, &mut stack) {
        let words: alloc::vec::Vec<u64> =
            stack.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap_or([0; 8]))).collect();
        kprintln!("T {id} stack {words:x?}");
    }
    let mut bp = f.rbp;
    let mut callers = alloc::vec::Vec::new();
    for _ in 0..40 {
        let mut pair = [0u8; 16];
        if bp == 0 || !crate::syscall::copy_from_user(bp, &mut pair) {
            break;
        }
        let next = u64::from_le_bytes(pair[..8].try_into().unwrap_or([0; 8]));
        callers.push(u64::from_le_bytes(pair[8..].try_into().unwrap_or([0; 8])));
        if next <= bp {
            break;
        }
        bp = next;
    }
    kprintln!("T {id} callers {callers:x?}");
}

/// Who calls time() in a burst (N14.4, 2026-12-10: WebKitWebProcess, frozen for some seventy in a
/// row just after the first boot's learning): the chain of callers of the calls that come in the
/// same tick as the one before, a few a burst, and how long each burst was.
pub fn time_called(f: &TrapFrame) {
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    static WHO: AtomicU64 = AtomicU64::new(0);
    static RUN: AtomicU64 = AtomicU64::new(0);
    static TOLD: AtomicU64 = AtomicU64::new(0);
    let (id, name) = sched::current_task();
    if !traced(name) {
        return;
    }
    let now = crate::trap::TICKS.load(Relaxed);
    if WHO.swap(id, Relaxed) != id || now.saturating_sub(LAST.swap(now, Relaxed)) > 1 {
        let run = RUN.swap(0, Relaxed);
        if run >= 8 {
            kprintln!("T time: a burst of {run} calls ended before @{}ms", ms());
        }
        return;
    }
    let run = RUN.fetch_add(1, Relaxed) + 1;
    if !matches!(run, 8 | 9 | 40 | 400 | 4000 | 40000) || TOLD.fetch_add(1, Relaxed) > 200 {
        return;
    }
    let mut bp = f.rbp;
    let mut callers = alloc::vec::Vec::new();
    for _ in 0..40 {
        let mut pair = [0u8; 16];
        if bp == 0 || !crate::syscall::copy_from_user(bp, &mut pair) {
            break;
        }
        let next = u64::from_le_bytes(pair[..8].try_into().unwrap_or([0; 8]));
        callers.push(u64::from_le_bytes(pair[8..].try_into().unwrap_or([0; 8])));
        if next <= bp {
            break;
        }
        bp = next;
    }
    let mut stack = [0u8; 256];
    let words: alloc::vec::Vec<u64> = if crate::syscall::copy_from_user(f.rsp, &mut stack) {
        stack.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap_or([0; 8]))).collect()
    } else {
        alloc::vec::Vec::new()
    };
    kprintln!(
        "T {id} {name} time() number {run} of a burst, rip {:#x} callers {callers:x?} stack {words:x?} @{}ms",
        f.rip,
        ms()
    );
}
