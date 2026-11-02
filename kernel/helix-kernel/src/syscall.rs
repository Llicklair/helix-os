//! The system calls (helix-user's `call` numbers): what a task can ask the kernel for.
//! Everything a task hands over is checked against its own page tables before the kernel
//! touches it, so a bad pointer is an error for the task and never a fault in the kernel.

use core::sync::atomic::Ordering;

use crate::memory::{self, PAGE, USER_END};
use crate::sched;
use crate::trap::{TICKS, TrapFrame};

const WRITE: u64 = 0;
const YIELD: u64 = 1;
const TIME: u64 = 2;
const EXIT: u64 = 3;
const NOTHING: u64 = 4;

const FAULT: i64 = -14;
const INVALID: i64 = -22;
const NO_CALL: i64 = -38;

/// The most a task may write to the console in one call.
const MAX_WRITE: u64 = 4096;

pub fn dispatch(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    sched::count_syscall();
    let result = match f.rax {
        WRITE => write(f.rdi, f.rsi),
        YIELD => {
            f.rax = 0;
            return sched::yield_now(frame);
        }
        TIME => TICKS.load(Ordering::Relaxed) as i64,
        EXIT => return sched::exit_current(f.rdi),
        NOTHING => 0,
        _ => NO_CALL,
    };
    f.rax = result as u64;
    frame
}

/// Writes the task's text to the console, one line per call, after the task's name.
fn write(ptr: u64, len: u64) -> i64 {
    if len > MAX_WRITE {
        return INVALID;
    }
    let Some(end) = ptr.checked_add(len) else { return FAULT };
    if end > USER_END {
        return FAULT;
    }
    let root = sched::current_root();
    let mut text = [0u8; MAX_WRITE as usize];
    let mut at = ptr;
    while at < end {
        let Some(phys) = memory::user_page(root, at & !(PAGE - 1), false) else { return FAULT };
        let n = ((at & !(PAGE - 1)) + PAGE).min(end) - at;
        let from = (phys + (at & (PAGE - 1))) as usize;
        unsafe {
            core::ptr::copy_nonoverlapping(
                memory::virt(from as u64),
                text.as_mut_ptr().add((at - ptr) as usize),
                n as usize,
            )
        };
        at += n;
    }
    if len > 0 {
        let line = core::str::from_utf8(&text[..len as usize]).unwrap_or("(not UTF-8)");
        kprintln!("HELIX-TASK {}: {}", sched::current_name(), line.trim_end());
    }
    len as i64
}
