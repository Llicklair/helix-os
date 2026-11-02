//! Threads and round-robin scheduling on the timer. A thread is its saved `TrapFrame`, its
//! kernel stack and its address space; a task is a thread that runs a program in ring 3,
//! with its own capability table (ipc.rs). Switching is returning another thread's frame
//! from an interrupt or a system call (trap.rs). Nothing asks a thread to give the CPU
//! up: the timer takes it.
//!
//! A thread that waits sleeps (`sleep`), or waits on a channel (`block_on`): it gets no
//! turn until its tick comes or a message does, and when no thread has anything to do the
//! idle thread waits for the next interrupt. The immune system can limit a task (it gets
//! one turn in four) or freeze it (none), never the other way round. There is a fixed
//! number of slots, made at boot: making and ending threads never grows the heap (N2.5).

use alloc::vec::Vec;
use core::mem::size_of;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{self, Global, without_interrupts};
use crate::gdt::{self, KERNEL_CS, KERNEL_DS};
use crate::ipc::{self, Cap};
use crate::memory;
use crate::trap::{NAMES, SYSCALL_KERNEL_RSP, TICKS, TrapFrame};

pub const MAX_THREADS: usize = 64;
/// A limited task gets one turn in this many.
const LIMITED_SHARE: u8 = 4;

/// How a thread ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ending {
    /// It called exit with this code.
    Exited(u64),
    /// The kernel ended it (`end`).
    Ended,
    /// The kernel stopped it: the CPU said `vector` (with its error code) at `rip`, about
    /// `address` for a page fault. A stack overflow is a page fault in a guard page.
    Stopped { vector: u64, error: u64, rip: u64, address: u64, overflow: bool },
}

struct Thread {
    id: u64,
    name: &'static str,
    frame: *mut TrapFrame,
    user: bool,
    /// The address space it runs in: the kernel's for a kernel thread.
    root: u64,
    /// Its kernel stack (slot, top); none for the boot thread, which runs on the loader's.
    stack: Option<(usize, u64)>,
    /// A kernel thread a test lets run off its stack: stopped, not a kernel bug.
    may_overflow: bool,
    ending: Option<Ending>,
    syscalls: u64,
    /// It sleeps until this tick.
    wake_at: u64,
    /// The idle thread: it runs only when no other thread can.
    idle: bool,
    /// What it may reach (ipc.rs).
    caps: [Option<Cap>; ipc::SLOTS],
    /// It waits for a message on this channel.
    blocked_on: Option<u16>,
    /// Its next system call is the receive it waited in, made again: not a new call.
    restarting: bool,
    /// The immune system limited it: one turn in LIMITED_SHARE.
    limited: bool,
    passed_over: u8,
    /// The immune system isolated it: no turns, kept as it is (the evidence).
    frozen: bool,
}

impl Thread {
    fn new(name: &'static str, frame: *mut TrapFrame, root: u64, stack: Option<(usize, u64)>) -> Self {
        Thread {
            id: 0,
            name,
            frame,
            user: false,
            root,
            stack,
            may_overflow: false,
            ending: None,
            syscalls: 0,
            wake_at: 0,
            idle: false,
            caps: [None; ipc::SLOTS],
            blocked_on: None,
            restarting: false,
            limited: false,
            passed_over: 0,
            frozen: false,
        }
    }
}

struct Scheduler {
    slots: Vec<Option<Thread>>,
    current: usize,
    next_id: u64,
}

static SCHED: Global<Option<Scheduler>> = Global::new(None);
/// Read while the timer changes it: atomic.
static SWITCHES: AtomicU64 = AtomicU64::new(0);

fn sched() -> &'static mut Scheduler {
    unsafe { (*SCHED.get()).as_mut().expect("scheduler not started") }
}

fn current() -> Option<&'static mut Thread> {
    let s = sched();
    s.slots[s.current].as_mut()
}

fn find(id: u64) -> Option<&'static mut Thread> {
    sched().slots.iter_mut().flatten().find(|t| t.id == id)
}

/// The code running now becomes thread 0, the boot thread.
pub fn init() {
    without_interrupts(|| {
        let mut slots: Vec<Option<Thread>> = (0..MAX_THREADS).map(|_| None).collect();
        slots[0] = Some(Thread::new("boot", core::ptr::null_mut(), memory::root(), None));
        unsafe { *SCHED.get() = Some(Scheduler { slots, current: 0, next_id: 1 }) };
    });
    new_kernel_thread("idle", idle, 0, false, true).expect("no kernel stack for the idle thread");
}

/// What runs when nothing else can: it waits for the next interrupt.
extern "sysv64" fn idle(_: u64) -> ! {
    loop {
        arch::halt();
    }
}

fn insert(mut thread: Thread) -> Option<u64> {
    without_interrupts(|| {
        let s = sched();
        let free = s.slots.iter().position(|t| t.is_none())?;
        thread.id = s.next_id;
        s.next_id += 1;
        let id = thread.id;
        s.slots[free] = Some(thread);
        Some(id)
    })
}

/// A frame at the top of a fresh kernel stack that starts at `rip` with `rdi = arg`.
fn first_frame(top: u64, rip: u64, user_rsp: Option<u64>, arg: u64) -> *mut TrapFrame {
    // As if called: a stack 8 bytes off a 16-byte boundary, with a return address of 0.
    let kernel_rsp = top - 8;
    unsafe { (kernel_rsp as *mut u64).write(0) };
    let frame = ((kernel_rsp - size_of::<TrapFrame>() as u64) & !0xf) as *mut TrapFrame;
    let (cs, ss, rsp) = match user_rsp {
        Some(rsp) => (gdt::USER_CS as u64, gdt::USER_DS as u64, rsp),
        None => (KERNEL_CS as u64, KERNEL_DS as u64, kernel_rsp),
    };
    unsafe { frame.write(TrapFrame { rip, cs, rflags: 0x202, rsp, ss, rdi: arg, ..TrapFrame::default() }) };
    frame
}

/// Starts `entry(arg)` in the kernel, on a stack of its own with a guard page.
pub fn spawn_kernel(
    name: &'static str,
    entry: extern "sysv64" fn(u64) -> !,
    arg: u64,
    may_overflow: bool,
) -> Option<u64> {
    new_kernel_thread(name, entry, arg, may_overflow, false)
}

fn new_kernel_thread(
    name: &'static str,
    entry: extern "sysv64" fn(u64) -> !,
    arg: u64,
    may_overflow: bool,
    idle: bool,
) -> Option<u64> {
    let (slot, top) = memory::alloc_kernel_stack()?;
    let mut thread =
        Thread::new(name, first_frame(top, entry as usize as u64, None, arg), memory::root(), Some((slot, top)));
    thread.may_overflow = may_overflow;
    thread.idle = idle;
    let id = insert(thread);
    if id.is_none() {
        memory::free_kernel_stack(slot);
    }
    id
}

/// Starts a program in ring 3 in the address space `root` (task.rs made it), at `rip`,
/// with its stack at `rsp` and the capabilities `caps` in its first slots. The thread owns
/// the address space from here on.
pub fn spawn_user(name: &'static str, root: u64, rip: u64, rsp: u64, arg: u64, caps: &[Cap]) -> Option<u64> {
    let Some((slot, top)) = memory::alloc_kernel_stack() else {
        memory::destroy_address_space(root);
        return None;
    };
    let mut thread = Thread::new(name, first_frame(top, rip, Some(rsp), arg), root, Some((slot, top)));
    thread.user = true;
    for (i, &cap) in caps.iter().take(ipc::SLOTS).enumerate() {
        thread.caps[i] = Some(cap);
    }
    let id = insert(thread);
    if id.is_none() {
        memory::free_kernel_stack(slot);
        memory::destroy_address_space(root);
    }
    id
}

/// Gives the CPU to the next thread that can run (not ended, asleep, waiting on a channel
/// or frozen; a limited one only on its turn), or to the idle thread if none can, and
/// says which frame to resume.
fn switch() -> *mut TrapFrame {
    let s = sched();
    let from = s.current;
    let now = TICKS.load(Ordering::Relaxed);
    let mut next = None;
    for step in 1..=MAX_THREADS {
        let i = (from + step) % MAX_THREADS;
        let Some(t) = s.slots[i].as_mut() else { continue };
        if t.ending.is_some() || t.idle || t.wake_at > now || t.blocked_on.is_some() || t.frozen {
            continue;
        }
        if t.limited {
            t.passed_over += 1;
            if t.passed_over < LIMITED_SHARE {
                continue;
            }
            t.passed_over = 0;
        }
        next = Some(i);
        break;
    }
    let next = next.or_else(|| s.slots.iter().position(|t| t.as_ref().is_some_and(|t| t.idle)));
    let Some(i) = next else { panic!("no thread left to run") };
    let t = s.slots[i].as_ref().unwrap();
    if i != from {
        SWITCHES.fetch_add(1, Ordering::Relaxed);
    }
    s.current = i;
    if let Some((_, top)) = t.stack {
        // Where the CPU lands on an interrupt, and a system call, while it runs.
        gdt::set_kernel_stack(top);
        SYSCALL_KERNEL_RSP.store(top, Ordering::Relaxed);
    }
    if arch::cr3() != t.root {
        unsafe { arch::set_cr3(t.root) };
    }
    t.frame
}

/// The running kernel thread sleeps for `ticks` timer ticks: the others run meanwhile.
pub fn sleep(ticks: u64) {
    without_interrupts(|| {
        if let Some(t) = current() {
            t.wake_at = TICKS.load(Ordering::Relaxed) + ticks;
        }
    });
    // To the scheduler at once (trap.rs, vector YIELD), not at the next tick.
    unsafe { core::arch::asm!("int 0x81") };
}

/// The timer: keeps the interrupted thread's frame and gives back the next one's.
pub fn tick(frame: *mut TrapFrame) -> *mut TrapFrame {
    if unsafe { (*SCHED.get()).is_none() } {
        return frame;
    }
    if let Some(t) = current() {
        t.frame = frame;
    }
    switch()
}

/// The running thread gives the CPU up (a system call).
pub fn yield_now(frame: *mut TrapFrame) -> *mut TrapFrame {
    tick(frame)
}

/// The running task waits for a message on `channel`: when one comes (`wake`), it makes
/// the same `receive` again, so its frame goes back to the `syscall` instruction (2 bytes).
pub fn block_on(channel: u16, frame: *mut TrapFrame) -> *mut TrapFrame {
    unsafe { (*frame).rip -= 2 };
    if let Some(t) = current() {
        t.blocked_on = Some(channel);
        t.restarting = true;
        t.frame = frame;
    }
    switch()
}

/// A message came to `channel`: whoever waits on it gets to run.
pub fn wake(channel: u16) {
    for t in sched().slots.iter_mut().flatten() {
        if t.blocked_on == Some(channel) {
            t.blocked_on = None;
        }
    }
}

/// Counts a system call of the running thread; false if it is a receive made again after
/// waiting (not a new call).
pub fn count_syscall() -> bool {
    let Some(t) = current() else { return true };
    if t.restarting {
        t.restarting = false;
        return false;
    }
    t.syscalls += 1;
    true
}

/// The running thread: its id and name.
pub fn current_task() -> (u64, &'static str) {
    sched().slots[sched().current].as_ref().map_or((0, "?"), |t| (t.id, t.name))
}

pub fn current_name() -> &'static str {
    current_task().1
}

/// The address space of the running thread.
pub fn current_root() -> u64 {
    sched().slots[sched().current].as_ref().map_or(memory::root(), |t| t.root)
}

/// The capability in slot `slot` of the running task, if any.
pub fn cap(slot: u64) -> Option<Cap> {
    current()?.caps.get(slot as usize).copied().flatten()
}

pub fn has_free_slot() -> bool {
    current().is_some_and(|t| t.caps.iter().any(|c| c.is_none()))
}

/// Puts `cap` in the first free slot of the running task; says which.
pub fn add_cap(cap: Cap) -> Option<usize> {
    let t = current()?;
    let slot = t.caps.iter().position(|c| c.is_none())?;
    t.caps[slot] = Some(cap);
    Some(slot)
}

/// The immune system's measures: they only ever tighten.
pub fn limit(id: u64) {
    without_interrupts(|| {
        if let Some(t) = find(id) {
            t.limited = true;
        }
    })
}

pub fn freeze(id: u64) {
    without_interrupts(|| {
        if let Some(t) = find(id) {
            t.frozen = true;
        }
    })
}

pub fn frozen(id: u64) -> bool {
    without_interrupts(|| find(id).is_some_and(|t| t.frozen))
}

fn end_current(ending: Ending) -> *mut TrapFrame {
    if let Some(t) = current() {
        t.ending = Some(ending);
    }
    switch()
}

/// The running thread called exit.
pub fn exit_current(code: u64) -> *mut TrapFrame {
    end_current(Ending::Exited(code))
}

/// The running task faulted: it is stopped, the cause goes to the serial port, and the
/// next thread runs. A page fault just below its stack is its stack running out.
pub fn kill_current(vector: u64, error: u64, rip: u64, address: u64) -> *mut TrapFrame {
    let overflow = vector == 14 && (crate::task::STACK_GUARD..crate::task::STACK_BOTTOM).contains(&address);
    let name = NAMES.get(vector as usize).copied().unwrap_or("interrupt");
    let cause = if overflow { "stack overflow" } else { name };
    let task = current_name();
    if vector == 14 {
        kprintln!("HELIX-KERNEL: task `{task}` stopped: {cause} (error {error:#x}) at {rip:#x}, address {address:#x}");
    } else {
        kprintln!("HELIX-KERNEL: task `{task}` stopped: {cause} (vector {vector}, error {error:#x}) at {rip:#x}");
    }
    end_current(Ending::Stopped { vector, error, rip, address, overflow })
}

/// A double fault with `address` in a kernel stack's guard page: if it is the running
/// thread's and the thread may overflow, it is stopped and the next one runs.
pub fn kernel_stack_overflow(address: u64) -> Option<*mut TrapFrame> {
    let slot = memory::stack_guard_of(address)?;
    let t = current()?;
    if !t.may_overflow || t.stack.map(|(own, _)| own) != Some(slot) {
        return None;
    }
    kprintln!(
        "HELIX-KERNEL: kernel thread `{}` stopped: stack overflow, address {address:#x} in its guard page",
        t.name
    );
    Some(end_current(Ending::Stopped { vector: 8, error: 0, rip: 0, address, overflow: true }))
}

/// Ends thread `id`, which must not be the one running: it is never scheduled again, and
/// `wait` frees it.
pub fn end(id: u64) {
    without_interrupts(|| {
        assert!(current_task().0 != id, "a thread cannot end itself this way");
        if let Some(t) = find(id).filter(|t| t.ending.is_none()) {
            t.ending = Some(Ending::Ended);
        }
    })
}

/// Waits for thread `id` to end, frees all it had, and says how it ended. From the boot
/// thread only: it sleeps until the timer comes.
pub fn wait(id: u64) -> Option<Ending> {
    loop {
        let done = without_interrupts(|| {
            let s = sched();
            let i = s.slots.iter().position(|t| t.as_ref().is_some_and(|t| t.id == id))?;
            let ending = s.slots[i].as_ref()?.ending?;
            let t = s.slots[i].take()?;
            if let Some((slot, _)) = t.stack {
                memory::free_kernel_stack(slot);
            }
            if t.user {
                memory::destroy_address_space(t.root);
            }
            Some(Some(ending))
        });
        match done {
            Some(ending) => {
                crate::immune::ended(id);
                return ending;
            }
            None if !alive(id) => return None,
            None => sleep(1),
        }
    }
}

fn alive(id: u64) -> bool {
    without_interrupts(|| sched().slots.iter().any(|t| t.as_ref().is_some_and(|t| t.id == id)))
}

/// System calls thread `id` has made so far.
pub fn syscalls(id: u64) -> u64 {
    without_interrupts(|| find(id).map_or(0, |t| t.syscalls))
}

/// Whether thread `id` is still running (has not ended).
pub fn running(id: u64) -> bool {
    without_interrupts(|| find(id).is_some_and(|t| t.ending.is_none()))
}

/// The address space of thread `id`.
pub fn root_of(id: u64) -> Option<u64> {
    without_interrupts(|| find(id).map(|t| t.root))
}

/// Context switches so far.
pub fn switches() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}
