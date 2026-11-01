//! Kernel threads and round-robin scheduling on the timer. A thread is its saved
//! `TrapFrame` and its stack: switching is returning another thread's frame from the timer
//! interrupt (trap.rs). Nothing asks a thread to give the CPU up: the timer takes it.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::mem::size_of;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::gdt::{KERNEL_CS, KERNEL_DS};
use crate::trap::TrapFrame;

const STACK_SIZE: usize = 32 * 1024;

struct Thread {
    frame: *mut TrapFrame,
    _stack: Option<Box<[u128]>>, // None: the boot thread, on the loader's stack
}

struct Scheduler {
    threads: Vec<Thread>,
    current: usize,
}

/// Read while the timer changes it: atomic.
static SWITCHES: AtomicU64 = AtomicU64::new(0);

static SCHED: Global<Option<Scheduler>> = Global::new(None);

/// The code running now becomes thread 0.
pub fn init() {
    without_interrupts(|| unsafe {
        *SCHED.get() =
            Some(Scheduler { threads: alloc::vec![Thread { frame: core::ptr::null_mut(), _stack: None }], current: 0 })
    });
}

/// Starts `entry(arg)` on a stack of its own. It runs when the timer gets to it.
pub fn spawn(entry: extern "sysv64" fn(u64) -> !, arg: u64) {
    let mut stack: Box<[u128]> = alloc::vec![0u128; STACK_SIZE / 16].into_boxed_slice();
    let top = stack.as_mut_ptr() as u64 + STACK_SIZE as u64; // 16-aligned (u128)
    // As if `entry` had been called: its stack 8 bytes off a 16-byte boundary.
    let rsp = top - 8;
    let frame = ((rsp - size_of::<TrapFrame>() as u64) & !0xf) as *mut TrapFrame;
    unsafe {
        frame.write(TrapFrame {
            rip: entry as usize as u64,
            cs: KERNEL_CS as u64,
            rflags: 0x202, // interrupts on
            rsp,
            ss: KERNEL_DS as u64,
            rdi: arg,
            ..TrapFrame::default()
        })
    };
    without_interrupts(|| {
        let s = unsafe { (*SCHED.get()).as_mut().expect("scheduler not started") };
        s.threads.push(Thread { frame, _stack: Some(stack) });
    });
}

/// The timer: keeps the interrupted thread's frame and gives back the next one's.
pub fn tick(frame: *mut TrapFrame) -> *mut TrapFrame {
    let Some(s) = (unsafe { (*SCHED.get()).as_mut() }) else { return frame };
    if s.threads.len() < 2 {
        return frame;
    }
    s.threads[s.current].frame = frame;
    s.current = (s.current + 1) % s.threads.len();
    SWITCHES.fetch_add(1, Ordering::Relaxed);
    s.threads[s.current].frame
}

/// Context switches so far.
pub fn switches() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}
