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

pub fn done(nr: u64, f: &TrapFrame, result: i64) {
    let (id, name) = sched::current_task();
    if !traced(name) {
        return;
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
    let path = path_argument(nr).and_then(|i| crate::linux::path(args[i]).ok());
    let path = path.as_deref().map(|p| core::str::from_utf8(p).unwrap_or("?")).unwrap_or("");
    kprintln!(
        "T {id} {name} {}({:#x}, {:#x}, {:#x}, {:#x}) {path} = {result}",
        crate::linux::name_of(nr),
        args[0],
        args[1],
        args[2],
        args[3]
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
        "T {id} {name} FAULT vector {} error {:#x} at {:#x} address {address:#x} fs {:#x} gs {:#x} code {code:02x?} ({read})",
        f.vector,
        f.error,
        f.rip,
        sched::fs_base(),
        sched::gs_base()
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
}
