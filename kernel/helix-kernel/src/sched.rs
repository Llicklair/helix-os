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
//!
//! A task runs as a Hélix program or as a Linux one (its personality, hito N4). Either way
//! its floating point and SSE registers and its FS base are its own. A task that has never
//! used those registers runs with CR0.TS set and the registers clean: its first use traps
//! (#NM, `fpu_first_use`), and from then on they are kept and put back whenever it gets
//! the CPU. A task never runs with another's registers in the CPU, not even ones it cannot
//! read yet (the LazyFP leak, CVE-2018-3665): that is why they are cleaned, not left.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{self, Global, without_interrupts};
use crate::gdt::{self, KERNEL_CS, KERNEL_DS};
use crate::ipc::{self, Cap};
use crate::linux::{Output, Task};
use crate::memory;
use crate::trap::{NAMES, SYSCALL_KERNEL_RSP, TICKS, TrapFrame};

/// The threads the scheduler holds at once, of the kernel and of every task. 64 was enough for
/// the boot tests; a person's session is not: WebKit's three processes alone have about 40, and
/// in the first system boot with a session the desktop's server could not start a thread for
/// each request ("can't start new thread"), and the shell stopped half drawn.
pub const MAX_THREADS: usize = 512;
/// A limited task gets one turn in this many.
const LIMITED_SHARE: u8 = 4;

/// Which system calls a task makes: Hélix's own, or Linux's (linux.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Personality {
    Helix,
    Linux,
}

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
    /// A Linux signal ended it (hito N7), with this number.
    Signaled(u8),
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
    /// G1: a signal stopped its process (SIGSTOP, SIGTSTP...): no turns until SIGCONT.
    stopped: bool,
    personality: Personality,
    /// Its thread pointer (arch_prctl).
    fs_base: u64,
    /// Its GS base (arch_prctl ARCH_SET_GS, hito N9).
    gs_base: u64,
    /// It has used the floating point or SSE registers: they are kept for it.
    fpu_user: bool,
    /// What a Linux task has besides (linux.rs): one thread of a process.
    linux: Option<Box<Task>>,
    /// Where the next pages shared with it go (syscall.rs, receive).
    received_at: u64,
    /// A thread to wake when this one ends (its keeper, storage.rs).
    keeper: u64,
    /// A Linux task with a signal to take when it next gets the CPU (signals.rs).
    signal_ready: bool,
    /// It waits on a channel until this tick at most (a futex or poll with a time limit, hito
    /// N8); 0 for no limit.
    deadline: u64,
}

/// Pages shared with a task are mapped from here up, never twice at the same place.
const RECEIVED_BASE: u64 = 0x0000_4000_0000_0000;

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
            stopped: false,
            personality: Personality::Helix,
            fs_base: 0,
            gs_base: 0,
            fpu_user: false,
            linux: None,
            received_at: RECEIVED_BASE,
            keeper: 0,
            signal_ready: false,
            deadline: 0,
        }
    }
}

/// The floating point, SSE and AVX registers of each slot's thread, as `arch::save_registers`
/// leaves them (hito N13: XSAVE's area; its first 512 bytes are FXSAVE's).
#[repr(C, align(64))]
struct FpuArea([u8; arch::REGISTERS]);
static FPU: Global<[FpuArea; MAX_THREADS]> = Global::new([const { FpuArea([0; arch::REGISTERS]) }; MAX_THREADS]);
/// Registers as at reset: all zero, the x87 control word and MXCSR as the CPU starts them.
static FPU_CLEAN: Global<FpuArea> = Global::new(FpuArea([0; arch::REGISTERS]));
/// The slot whose registers are the ones in the CPU now; NOBODY when they are clean.
#[unsafe(link_section = ".data.hot")]
static FPU_OWNER: Global<usize> = Global::new(NOBODY);
const NOBODY: usize = usize::MAX;
/// CR0.TS as the kernel last set it.
#[unsafe(link_section = ".data.hot")]
static FPU_TRAPS: Global<bool> = Global::new(false);
/// The FS base last written (sched::switch writes it only when it has to change).
#[unsafe(link_section = ".data.hot")]
static FS_NOW: Global<u64> = Global::new(0);
/// The GS base last written, as FS_NOW.
static GS_NOW: Global<u64> = Global::new(0);

/// Registers as at reset (XSAVE's header all zero: every part as at reset, MXCSR as written).
fn reset_area(area: &mut [u8; arch::REGISTERS]) {
    area.fill(0);
    area[0..2].copy_from_slice(&0x037fu16.to_le_bytes());
    area[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
}

/// A new thread's registers: as at reset.
fn fpu_reset(slot: usize) {
    reset_area(unsafe { &mut (*FPU.get())[slot].0 });
}

/// CR0.TS on (a use of the registers traps) or off; written only when it changes.
fn fpu_traps(on: bool) {
    let traps = unsafe { &mut *FPU_TRAPS.get() };
    if *traps != on {
        unsafe { arch::set_cr0(if on { arch::cr0() | 1 << 3 } else { arch::cr0() & !(1 << 3) }) };
        *traps = on;
    }
}

/// The registers in the CPU become slot `next`'s (or clean, for NOBODY): the owner's are
/// kept first. Interrupts are off.
#[unsafe(link_section = ".text.hot")]
fn fpu_hand_over(next: usize) {
    let owner = unsafe { &mut *FPU_OWNER.get() };
    if *owner == next {
        return;
    }
    fpu_traps(false); // saving and restoring trap too with TS on
    unsafe {
        let areas = &mut *FPU.get();
        if *owner != NOBODY {
            arch::save_registers(areas[*owner].0.as_mut_ptr());
        }
        if next == NOBODY {
            arch::restore_registers((*FPU_CLEAN.get()).0.as_ptr());
        } else {
            arch::restore_registers(areas[next].0.as_ptr());
        }
    }
    *owner = next;
}

/// A task used the floating point or SSE registers for the first time (#NM with CR0.TS
/// on): from now on they are its own, and the instruction runs again.
pub fn fpu_first_use() -> bool {
    let s = sched();
    let i = s.current;
    let Some(t) = s.slots[i].as_mut().filter(|t| t.user && !t.fpu_user) else { return false };
    t.fpu_user = true;
    fpu_hand_over(i);
    fpu_traps(false);
    true
}

/// The MXCSR bits this CPU has (fxrstor faults on any other): from `fxsave`, at boot.
static MXCSR_MASK: Global<u32> = Global::new(0xffbf);

/// The running task's floating point and SSE registers, as `fxsave` leaves them (for a
/// signal's frame, hito N7).
pub fn fpu_state(out: &mut [u8; 512]) {
    let mut all = [0u8; arch::REGISTERS];
    fpu_registers(&mut all);
    out.copy_from_slice(&all[..512]);
}

/// The running task's registers, the whole area (fork and clone, hito N13: AVX's too).
fn fpu_registers(out: &mut [u8; arch::REGISTERS]) {
    let s = sched();
    let i = s.current;
    let Some(t) = s.slots[i].as_ref() else { return };
    if !t.fpu_user {
        out.copy_from_slice(unsafe { &(*FPU_CLEAN.get()).0 });
        return;
    }
    let areas = unsafe { &mut *FPU.get() };
    if unsafe { *FPU_OWNER.get() } == i {
        fpu_traps(false);
        unsafe { arch::save_registers(areas[i].0.as_mut_ptr()) };
    }
    out.copy_from_slice(&areas[i].0);
}

/// The running task's floating point and SSE registers become `state` (with only the MXCSR
/// bits the CPU has), or clean with `None`, at once.
pub fn set_fpu_state(state: Option<&[u8; 512]>) {
    let s = sched();
    let i = s.current;
    let Some(t) = s.slots[i].as_mut() else { return };
    if state.is_none() && !t.fpu_user {
        return; // clean already
    }
    let area = unsafe { &mut (*FPU.get())[i].0 };
    match state {
        Some(state) => {
            // FXSAVE's form, as a signal's frame keeps it: x87 and SSE from it (XSAVE's header
            // says so), AVX's upper halves as at reset.
            area.fill(0);
            area[..512].copy_from_slice(state);
            area[512..520].copy_from_slice(&3u64.to_le_bytes());
            let mxcsr = u32::from_le_bytes(area[24..28].try_into().unwrap()) & unsafe { *MXCSR_MASK.get() };
            area[24..28].copy_from_slice(&mxcsr.to_le_bytes());
        }
        None => reset_area(area),
    }
    t.fpu_user = true;
    let owner = unsafe { &mut *FPU_OWNER.get() };
    fpu_traps(false);
    unsafe {
        if *owner != i && *owner != NOBODY {
            arch::save_registers((*FPU.get())[*owner].0.as_mut_ptr());
        }
        arch::restore_registers(area.as_ptr());
    }
    *owner = i;
}

struct Scheduler {
    slots: Vec<Option<Thread>>,
    /// One past the highest slot in use: the slots are taken from the first free one, so the
    /// round, and every search, looks at `slots[..top]` and not at all 512 (with 512, a switch
    /// with little to run walked 448 empty slots more than with 64: M11.1 went up).
    top: usize,
    current: usize,
    next_id: u64,
}

impl Scheduler {
    /// The slots that may hold a thread.
    #[inline(always)]
    fn used(&mut self) -> &mut [Option<Thread>] {
        &mut self.slots[..self.top]
    }
}

#[unsafe(link_section = ".data.hot")]
static SCHED: Global<Option<Scheduler>> = Global::new(None);
/// Read while the timer changes it: atomic.
#[unsafe(link_section = ".data.hot")]
static SWITCHES: AtomicU64 = AtomicU64::new(0);

#[inline(always)]
fn sched() -> &'static mut Scheduler {
    unsafe { (*SCHED.get()).as_mut().expect("scheduler not started") }
}

#[inline(always)]
fn current() -> Option<&'static mut Thread> {
    let s = sched();
    s.slots[s.current].as_mut()
}

fn find(id: u64) -> Option<&'static mut Thread> {
    sched().used().iter_mut().flatten().find(|t| t.id == id)
}

/// What a task is, as /proc/helix/tasks says it (ampliacion.md, A1).
pub struct TaskInfo {
    pub id: u64,
    pub name: &'static str,
    pub personality: Personality,
    pub user: bool,
    pub ended: bool,
    pub frozen: bool,
    pub limited: bool,
    pub syscalls: u64,
}

/// Every task there is now (not the idle thread), in the order of the slots.
pub fn tasks() -> Vec<TaskInfo> {
    without_interrupts(|| {
        sched()
            .used()
            .iter()
            .flatten()
            .filter(|t| !t.idle)
            .map(|t| TaskInfo {
                id: t.id,
                name: t.name,
                personality: t.personality,
                user: t.user,
                ended: t.ending.is_some(),
                frozen: t.frozen,
                limited: t.limited,
                syscalls: t.syscalls,
            })
            .collect()
    })
}

/// The name of task `id`, if it is there.
pub fn name_of(id: u64) -> Option<&'static str> {
    without_interrupts(|| find(id).map(|t| t.name))
}

/// The code running now becomes thread 0, the boot thread.
pub fn init() {
    without_interrupts(|| {
        let mut slots: Vec<Option<Thread>> = (0..MAX_THREADS).map(|_| None).collect();
        slots[0] = Some(Thread::new("boot", core::ptr::null_mut(), memory::root(), None));
        unsafe { *SCHED.get() = Some(Scheduler { slots, top: 1, current: 0, next_id: 1 }) };
        reset_area(unsafe { &mut (*FPU_CLEAN.get()).0 });
        // What MXCSR may hold here: the mask fxsave writes (0 means the old default).
        let mut probe = FpuArea([0; arch::REGISTERS]);
        let traps = unsafe { *FPU_TRAPS.get() };
        fpu_traps(false);
        unsafe { arch::fxsave(probe.0.as_mut_ptr()) };
        fpu_traps(traps);
        let mask = u32::from_le_bytes(probe.0[28..32].try_into().unwrap());
        unsafe { *MXCSR_MASK.get() = if mask == 0 { 0xffbf } else { mask } };
    });
    new_kernel_thread("idle", idle, 0, false, true).expect("no kernel stack for the idle thread");
}

/// What runs when nothing else can: it waits for the next interrupt.
extern "sysv64" fn idle(_: u64) -> ! {
    loop {
        arch::halt();
    }
}

fn insert(thread: Thread) -> Option<u64> {
    insert_at(thread).map(|(id, _)| id)
}

/// As `insert`, and which slot it went to.
fn insert_at(mut thread: Thread) -> Option<(u64, usize)> {
    without_interrupts(|| {
        let s = sched();
        let free = s.slots.iter().position(|t| t.is_none())?;
        fpu_reset(free);
        thread.id = s.next_id;
        s.next_id += 1;
        let id = thread.id;
        // A new Linux process (spawn_linux, fork: its pid still 0) has its first thread's
        // number as its pid before it can run. A kernel thread that starts one may lose the CPU
        // as soon as it is in, and the process saw a pid of 0 (N12's first run).
        if let Some(l) = thread.linux.as_deref_mut()
            && l.pid == 0
        {
            l.pid = id;
            // G1: one the kernel starts leads its own group and session; fork's child has its
            // parent's.
            if l.pgid == 0 {
                (l.pgid, l.sid) = (id, id);
            }
        }
        s.slots[free] = Some(thread);
        s.top = s.top.max(free + 1);
        Some((id, free))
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
/// with its stack at `rsp` and the capabilities `caps` in its first slots, as a task of
/// `personality` (with what a Linux one has besides, `linux`). The thread owns the
/// address space from here on; a Linux task's process owns it (linux::Process).
#[allow(clippy::too_many_arguments)]
pub fn spawn_user(
    name: &'static str,
    root: u64,
    rip: u64,
    rsp: u64,
    arg: u64,
    caps: &[Cap],
    personality: Personality,
    linux: Option<Box<Task>>,
) -> Option<u64> {
    let owns_root = linux.is_none();
    let Some((slot, top)) = memory::alloc_kernel_stack() else {
        if owns_root {
            memory::destroy_address_space(root);
        }
        return None;
    };
    let mut thread = Thread::new(name, first_frame(top, rip, Some(rsp), arg), root, Some((slot, top)));
    thread.user = true;
    thread.personality = personality;
    thread.linux = linux;
    for (i, &cap) in caps.iter().take(ipc::SLOTS).enumerate() {
        thread.caps[i] = Some(cap);
    }
    let id = insert(thread);
    if id.is_none() {
        memory::free_kernel_stack(slot);
        if owns_root {
            memory::destroy_address_space(root);
        }
    }
    id
}

/// A copy of the running Linux task (fork, hito N7): in the address space `root` (a copy of
/// its own, memory::fork_space), with `linux`, its registers as in `frame` but rax 0, its
/// floating point registers and its thread pointer. It is limited if the running one is:
/// making a child never escapes a measure. The new process owns `root` (dropping `linux`
/// frees it, if the thread cannot be made).
pub fn fork_current(frame: &TrapFrame, root: u64, linux: Box<Task>) -> Option<u64> {
    let fs_base = current()?.fs_base;
    new_linux_thread(frame, root, fs_base, linux)
}

/// Another thread of the running Linux task's process (clone with CLONE_THREAD, hito N8): in
/// the same address space, with its registers as in `frame` but rax 0, its floating point
/// registers, `fs_base` as its thread pointer, and `linux`. It is limited if the running one
/// is.
pub fn spawn_thread(frame: &TrapFrame, fs_base: u64, linux: Box<Task>) -> Option<u64> {
    let root = current()?.root;
    new_linux_thread(frame, root, fs_base, linux)
}

fn new_linux_thread(frame: &TrapFrame, root: u64, fs_base: u64, linux: Box<Task>) -> Option<u64> {
    let (name, limited) = current().map(|t| (t.name, t.limited))?;
    let mut registers = [0u8; arch::REGISTERS];
    fpu_registers(&mut registers);
    let (slot, top) = memory::alloc_kernel_stack()?;
    let at = ((top - 8 - size_of::<TrapFrame>() as u64) & !0xf) as *mut TrapFrame;
    unsafe { at.write(TrapFrame { rax: 0, ..*frame }) };
    let mut thread = Thread::new(name, at, root, Some((slot, top)));
    thread.user = true;
    thread.personality = Personality::Linux;
    thread.linux = Some(linux);
    thread.fs_base = fs_base;
    // As on Linux, a new thread or process starts with the GS base of the one that made it.
    thread.gs_base = current().map_or(0, |t| t.gs_base);
    thread.limited = limited;
    thread.fpu_user = current().is_some_and(|t| t.fpu_user);
    let Some((id, i)) = insert_at(thread) else {
        memory::free_kernel_stack(slot);
        return None;
    };
    unsafe { (*FPU.get())[i].0.copy_from_slice(&registers) };
    Some(id)
}

/// The running task runs another program from now on (execve, hito N7): the address space
/// `root` instead of its own (its process frees the old one); its name, `name`; no thread
/// pointer, and clean floating point registers.
pub fn replace_image(root: u64, name: &'static str) {
    let s = sched();
    let i = s.current;
    let t = s.slots[i].as_mut().expect("a task runs another program");
    t.root = root;
    t.name = name;
    t.fs_base = 0;
    t.gs_base = 0;
    unsafe { arch::set_cr3(root) };
    arch::wrmsr(arch::FS_BASE, 0);
    arch::wrmsr(arch::GS_BASE, 0);
    unsafe {
        *FS_NOW.get() = 0;
        *GS_NOW.get() = 0;
    }
    t.fpu_user = false;
    fpu_hand_over(NOBODY);
    fpu_reset(i);
    fpu_traps(true);
}

/// Gives the CPU to the next thread that can run (not ended, asleep, waiting on a channel
/// or frozen; a limited one only on its turn), or to the idle thread if none can, and
/// says which frame to resume.
#[unsafe(link_section = ".text.hot")]
fn switch() -> *mut TrapFrame {
    loop {
        let frame = switch_once();
        // A Linux task with a signal to take, not in the middle of a call it makes again: it
        // takes it now (signals.rs). If that ended it, the next one runs instead.
        let t = current().expect("a thread was chosen");
        if !t.signal_ready || t.restarting {
            return frame;
        }
        if crate::signals::on_resume(frame) {
            return frame;
        }
    }
}

#[inline(always)]
fn switch_once() -> *mut TrapFrame {
    let s = sched();
    let from = s.current;
    let now = TICKS.load(Ordering::Relaxed);
    let held = PERSON.load(Ordering::Relaxed);
    let mut next = None;
    let top = s.top;
    for step in 1..=top {
        let i = (from + step) % top;
        let Some(t) = s.slots[i].as_mut() else { continue };
        if t.ending.is_some() || t.idle || t.wake_at > now || t.frozen || t.stopped || (held && t.linux.is_some()) {
            continue;
        }
        if t.blocked_on.is_some() {
            // Waiting, unless its time limit has come.
            if t.deadline == 0 || t.deadline > now {
                continue;
            }
            t.blocked_on = None;
            t.deadline = 0;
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
    let next = next.or_else(|| s.used().iter().position(|t| t.as_ref().is_some_and(|t| t.idle)));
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
    if t.user {
        // Its own floating point and SSE registers (kernel threads never use them): put back
        // if it uses them; clean, and trapping, if it never has.
        if t.fpu_user {
            fpu_hand_over(i);
            fpu_traps(false);
        } else {
            fpu_hand_over(NOBODY);
            fpu_traps(true);
        }
        // Its own thread pointer. Ring 3 can only ever put 0 there (no FSGSBASE, and every
        // segment of the GDT has base 0), so 0 after 0 needs no writing.
        let fs = unsafe { &mut *FS_NOW.get() };
        if t.fs_base != 0 || *fs != 0 {
            arch::wrmsr(arch::FS_BASE, t.fs_base);
            *fs = t.fs_base;
        }
        // GS the same way: ring 3 can only ever put 0 there too.
        let gs = unsafe { &mut *GS_NOW.get() };
        if t.gs_base != 0 || *gs != 0 {
            arch::wrmsr(arch::GS_BASE, t.gs_base);
            *gs = t.gs_base;
        }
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
#[unsafe(link_section = ".text.hot")]
pub fn tick(frame: *mut TrapFrame) -> *mut TrapFrame {
    if unsafe { (*SCHED.get()).is_none() } {
        return frame;
    }
    if let Some(t) = current() {
        t.frame = frame;
        // Development (wakes.rs): who had the CPU at each timer tick, and where.
        if SAMPLING.load(Ordering::Relaxed) && unsafe { (*frame).vector } == crate::trap::TIMER {
            let f = unsafe { &*frame };
            let at = SAMPLED.fetch_add(1, Ordering::Relaxed) as usize % SAMPLES;
            unsafe { (*SAMPLE.get())[at] = (t.id, if f.cs & 3 == 3 { f.rip } else { 0 }) };
        }
    }
    switch()
}

/// Development (wakes.rs): the timer's samples, a ring of (thread, its rip in ring 3, or 0 in
/// ring 0), and how many were taken.
pub const SAMPLES: usize = 16384;
pub static SAMPLING: AtomicBool = AtomicBool::new(false);
pub static SAMPLED: AtomicU64 = AtomicU64::new(0);
static SAMPLE: Global<[(u64, u64); SAMPLES]> = Global::new([(0, 0); SAMPLES]);

/// The sample `n` (of SAMPLED's count), if it is still in the ring.
pub fn sample(n: u64) -> Option<(u64, u64)> {
    let taken = SAMPLED.load(Ordering::Relaxed);
    (n < taken && taken - n <= SAMPLES as u64).then(|| unsafe { (*SAMPLE.get())[n as usize % SAMPLES] })
}

/// Development (wakes.rs): thread `id`'s name, and if it is a Linux one its process and its own
/// name (prctl).
pub fn describe(id: u64) -> (&'static str, u64, Option<(u64, Vec<u8>)>) {
    match find(id) {
        Some(t) => {
            (t.name, t.syscalls, t.linux.as_deref().map(|p| (p.pid, p.thread_name.clone().unwrap_or_default())))
        }
        None => ("?", 0, None),
    }
}

/// The running thread gives the CPU up (a system call).
pub fn yield_now(frame: *mut TrapFrame) -> *mut TrapFrame {
    tick(frame)
}

/// The running task gives the CPU to task `id`, which runs next if it can (one a signal woke,
/// signals.rs); the running one goes on at its next turn, from `frame`.
pub fn yield_to(id: u64, frame: *mut TrapFrame) -> *mut TrapFrame {
    if let Some(t) = current() {
        t.frame = frame;
    }
    let s = sched();
    if let Some(i) = s.used().iter().position(|t| t.as_ref().is_some_and(|t| t.id == id)) {
        // The round goes on from the one before it.
        s.current = (i + s.top - 1) % s.top;
    }
    switch()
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
    for t in sched().used().iter_mut().flatten() {
        if t.blocked_on == Some(channel) {
            t.blocked_on = None;
        }
    }
}

/// The running task waits for an answer only it is given (`wake_task`), then makes the same
/// system call again, as after `block_on`.
pub fn wait_for_answer(frame: *mut TrapFrame) -> *mut TrapFrame {
    block_on(u16::MAX, frame)
}

/// Task `id`'s answer came: it runs again.
pub fn wake_task(id: u64) {
    if let Some(t) = find(id) {
        t.blocked_on = None;
        t.deadline = 0;
    }
}

/// The running task waits as `wait_for_answer`, but no later than tick `until` (hito N8).
pub fn wait_until(until: u64, frame: *mut TrapFrame) -> *mut TrapFrame {
    if let Some(t) = current() {
        t.deadline = until.max(1);
    }
    wait_for_answer(frame)
}

/// The running task makes the same system call again later: it gives its turn up now.
pub fn retry_later(frame: *mut TrapFrame) -> *mut TrapFrame {
    unsafe { (*frame).rip -= 2 };
    if let Some(t) = current() {
        t.restarting = true;
    }
    tick(frame)
}

/// The running task sleeps until tick `until`, then makes the same system call again (a
/// Linux sleep that a signal can cut short, hito N7).
pub fn sleep_restart(until: u64, frame: *mut TrapFrame) -> *mut TrapFrame {
    unsafe { (*frame).rip -= 2 };
    if let Some(t) = current() {
        t.wake_at = until;
        t.restarting = true;
        t.frame = frame;
    }
    switch()
}

/// The running kernel thread sleeps for `ticks`, unless `busy` says it has work: checked
/// with interrupts off, so that a `wake_thread` in between is never lost.
pub fn nap(ticks: u64, busy: impl FnOnce() -> bool) {
    let sleeps = without_interrupts(|| {
        if busy() {
            return false;
        }
        if let Some(t) = current() {
            t.wake_at = TICKS.load(Ordering::Relaxed) + ticks;
        }
        true
    });
    if sleeps {
        unsafe { core::arch::asm!("int 0x81") };
    }
}

/// Kernel thread `id` stops sleeping.
pub fn wake_thread(id: u64) {
    without_interrupts(|| {
        if let Some(t) = find(id) {
            t.wake_at = 0;
        }
    })
}

/// Linux task `id` has a signal to take: it runs, whatever it waited for (it finds the same
/// wait again if the signal does not cut it short).
pub fn interrupt(id: u64) {
    if let Some(t) = find(id) {
        t.signal_ready = true;
        t.blocked_on = None;
        t.deadline = 0;
        t.wake_at = 0;
    }
}

/// Whether the running task has a signal to take when it next gets the CPU.
pub fn set_signal_ready(ready: bool) {
    if let Some(t) = current() {
        t.signal_ready = ready;
    }
}

/// What Linux task `id` has as a Linux thread, while it is not freed (also once it ended).
pub fn linux_of(id: u64) -> Option<&'static mut Task> {
    find(id)?.linux.as_deref_mut()
}

/// Each Linux task that is not freed: its id, whether it ended, and what it has.
pub fn each_linux(mut f: impl FnMut(u64, bool, &mut Task)) {
    for t in sched().used().iter_mut().flatten() {
        let ended = t.ending.is_some();
        if let Some(p) = t.linux.as_deref_mut() {
            f(t.id, ended, p);
        }
    }
}

/// Development (wakes.rs): each Linux thread that waits in a call for its answer
/// (`wait_for_answer`, `wait_until`): its id, its name, how many calls it has made (the same
/// number while it waits in the same one), its frame and what it has.
pub fn each_waiting_linux(mut f: impl FnMut(u64, &'static str, u64, &TrapFrame, &mut Task)) {
    for t in sched().used().iter_mut().flatten() {
        if t.ending.is_some() || t.blocked_on != Some(u16::MAX) {
            continue;
        }
        let (id, name, calls, frame) = (t.id, t.name, t.syscalls, t.frame);
        if let Some(p) = t.linux.as_deref_mut() {
            f(id, name, calls, unsafe { &*frame }, p);
        }
    }
}

/// Where `pages` pages shared with the running task go.
pub fn received_room(pages: u64) -> u64 {
    let t = current().expect("a task receives");
    let at = t.received_at;
    t.received_at += pages * memory::PAGE;
    at
}

/// When thread `id` ends, thread `keeper` is woken.
pub fn keep(id: u64, keeper: u64) {
    without_interrupts(|| {
        if let Some(t) = find(id) {
            t.keeper = keeper;
        }
    })
}

/// Counts a system call of the running thread; false if it is a receive made again after
/// waiting (not a new call).
#[inline(always)]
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
#[inline(always)]
pub fn current_task() -> (u64, &'static str) {
    sched().slots[sched().current].as_ref().map_or((0, "?"), |t| (t.id, t.name))
}

pub fn current_name() -> &'static str {
    current_task().1
}

#[inline(always)]
pub fn current_personality() -> Personality {
    current().map_or(Personality::Helix, |t| t.personality)
}

/// What the running task has as a Linux thread, if it is one.
pub fn linux_task() -> Option<&'static mut Task> {
    current()?.linux.as_deref_mut()
}

/// The running task's thread pointer, from now on.
pub fn set_fs_base(base: u64) {
    if let Some(t) = current() {
        t.fs_base = base;
        arch::wrmsr(arch::FS_BASE, base);
        unsafe { *FS_NOW.get() = base };
    }
}

pub fn fs_base() -> u64 {
    current().map_or(0, |t| t.fs_base)
}

/// The running task's GS base, from now on (hito N9).
pub fn set_gs_base(base: u64) {
    if let Some(t) = current() {
        t.gs_base = base;
        arch::wrmsr(arch::GS_BASE, base);
        unsafe { *GS_NOW.get() = base };
    }
}

pub fn gs_base() -> u64 {
    current().map_or(0, |t| t.gs_base)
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

/// The immune system's measures: they only ever tighten. On a Linux task they reach every
/// thread of its process (hito N8): another thread never escapes them, and a new one is
/// limited if the one that makes it is.
pub fn limit(id: u64) {
    without_interrupts(|| each_of_process(id, |t| t.limited = true))
}

pub fn freeze(id: u64) {
    without_interrupts(|| each_of_process(id, |t| t.frozen = true))
}

/// Only a person undoes them (R3; docs/ampliacion.md, P1): task `id`, and every thread of its
/// process, runs as any other again.
pub fn thaw(id: u64) {
    without_interrupts(|| {
        each_of_process(id, |t| {
            t.frozen = false;
            t.limited = false;
        })
    })
}

/// While the person's console is open (P1), no Linux task runs: nothing can draw over it, or
/// imitate it.
pub static PERSON: AtomicBool = AtomicBool::new(false);

/// `f` for thread `id`, and for every other thread of its process if it is a Linux task.
fn each_of_process(id: u64, mut f: impl FnMut(&mut Thread)) {
    let pid = find(id).and_then(|t| t.linux.as_deref().map(|l| l.pid));
    for t in sched().used().iter_mut().flatten() {
        let same = match (pid, t.linux.as_deref()) {
            (Some(pid), Some(l)) => l.pid == pid,
            _ => t.id == id,
        };
        if same {
            f(t);
        }
    }
}

/// G1: Linux thread `id` stops (its process was stopped by a signal), or goes on (SIGCONT).
pub fn set_stopped(id: u64, stopped: bool) {
    without_interrupts(|| {
        if let Some(t) = find(id) {
            t.stopped = stopped;
        }
    })
}

pub fn frozen(id: u64) -> bool {
    without_interrupts(|| find(id).is_some_and(|t| t.frozen))
}

/// The thread the boot thread waits for (`wait`): when it ends, the boot thread runs again
/// at once, not at its next tick.
#[unsafe(link_section = ".data.hot")]
static WAITED: AtomicU64 = AtomicU64::new(0);

/// Thread `t` has ended: whoever waits for it runs, and if it is a Linux task, the
/// personality closes what it had open and tells its parent (processes.rs).
fn mark_ended(t: &mut Thread, ending: Ending) {
    t.ending = Some(ending);
    let id = t.id;
    if id == WAITED.load(Ordering::Relaxed)
        && let Some(boot) = sched().slots[0].as_mut()
    {
        boot.wake_at = 0;
    }
    let keeper = t.keeper;
    if keeper != 0
        && let Some(k) = find(keeper)
    {
        k.wake_at = 0;
    }
    if t.linux.is_some() {
        crate::processes::ended(id, ending);
    }
}

fn end_current(ending: Ending) -> *mut TrapFrame {
    if let Some(t) = current() {
        mark_ended(t, ending);
    }
    switch()
}

/// The running Linux task ends, as a signal does it (hito N7).
pub fn signaled_current(signal: u8) -> *mut TrapFrame {
    end_current(Ending::Signaled(signal))
}

/// Linux thread `id`, which is not the one running, ends with `ending` (its process's
/// exit_group, a signal, or another thread's execve).
pub fn end_thread(id: u64, ending: Ending) {
    without_interrupts(|| {
        if let Some(t) = find(id).filter(|t| t.ending.is_none()) {
            mark_ended(t, ending);
        }
    })
}

/// The process `pid` ended (its last thread): if the boot thread waits for it, it runs.
pub fn wake_waiter(pid: u64) {
    if pid == WAITED.load(Ordering::Relaxed)
        && let Some(boot) = sched().slots[0].as_mut()
    {
        boot.wake_at = 0;
    }
}

/// Whether thread `id` has ended (and is not freed yet).
pub fn ended(id: u64) -> bool {
    without_interrupts(|| find(id).is_some_and(|t| t.ending.is_some()))
}

/// The running task ends, as a signal does it, from where it is about to run (switch): the
/// next thread is chosen by whoever called.
pub fn signaled_now(signal: u8) {
    if let Some(t) = current() {
        mark_ended(t, Ending::Signaled(signal));
    }
}

/// The running thread called exit.
pub fn exit_current(code: u64) -> *mut TrapFrame {
    end_current(Ending::Exited(code))
}

/// The running task faulted: it is stopped, the cause goes to the serial port, and the
/// next thread runs. A page fault just below its stack is its stack running out. A thread of a
/// Linux process ends its whole process (hito N13), as a fault's signal does on Linux when it
/// has no handler: its other threads end too, not only it.
pub fn kill_current(vector: u64, error: u64, rip: u64, address: u64) -> *mut TrapFrame {
    let overflow = vector == 14
        && ((crate::task::STACK_GUARD..crate::task::STACK_BOTTOM).contains(&address)
            || (crate::linux::STACK_GUARD..crate::linux::STACK_LOWEST).contains(&address));
    let name = NAMES.get(vector as usize).copied().unwrap_or("interrupt");
    let cause = if overflow { "stack overflow" } else { name };
    let task = current_name();
    if vector == 14 {
        kprintln!("HELIX-KERNEL: task `{task}` stopped: {cause} (error {error:#x}) at {rip:#x}, address {address:#x}");
    } else {
        kprintln!("HELIX-KERNEL: task `{task}` stopped: {cause} (vector {vector}, error {error:#x}) at {rip:#x}");
    }
    let ending = Ending::Stopped { vector, error, rip, address, overflow };
    if let Some(pid) = linux_task().map(|t| t.pid) {
        crate::processes::end_group(pid, ending);
    }
    end_current(ending)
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
            mark_ended(t, Ending::Ended);
        }
    })
}

/// Waits for thread `id` to end, frees all it had, and says how it ended. From the boot
/// thread only: it sleeps until the thread ends.
pub fn wait(id: u64) -> Option<Ending> {
    wait_full(id).map(|(ending, _)| ending)
}

/// As `wait`, and gives back what the task wrote, if it was a Linux process.
pub fn wait_full(id: u64) -> Option<(Ending, Option<Output>)> {
    reap_or_wait(id, true)
}

/// Frees thread `id` if it has ended, and says how; `None` if it is still running or there
/// is no such thread. From any kernel thread, or a system call: it never waits.
pub fn reap(id: u64) -> Option<Ending> {
    reap_or_wait(id, false).map(|(ending, _)| ending)
}

/// As `reap`, and gives back what the task wrote, if it was a Linux process.
pub fn reap_full(id: u64) -> Option<(Ending, Option<Output>)> {
    reap_or_wait(id, false)
}

/// Linux tasks not freed yet: (running, ended).
pub fn linux_tasks() -> (usize, usize) {
    without_interrupts(|| {
        let (mut running, mut ended) = (0, 0);
        each_linux(|_, done, _| if done { ended += 1 } else { running += 1 });
        (running, ended)
    })
}

fn reap_or_wait(id: u64, wait: bool) -> Option<(Ending, Option<Output>)> {
    loop {
        let done = without_interrupts(|| {
            let s = sched();
            let Some(i) = s.used().iter().position(|t| t.as_ref().is_some_and(|t| t.id == id)) else {
                return Some(None);
            };
            // A Linux process's first thread is freed with the process: once every other
            // thread has ended too (processes.rs).
            let ended = s.slots[i].as_ref().and_then(|t| t.ending).filter(|_| {
                s.slots[i].as_ref().and_then(|t| t.linux.as_deref()).is_none_or(|l| crate::processes::reapable(id, l))
            });
            let Some(ending) = ended else {
                if !wait {
                    return Some(None);
                }
                // Not yet: sleep until it ends (end_current wakes this thread), or a while.
                WAITED.store(id, Ordering::Relaxed);
                if let Some(t) = current() {
                    t.wake_at = TICKS.load(Ordering::Relaxed) + 100;
                }
                return None;
            };
            let t = s.slots[i].take()?;
            while s.top > 1 && s.slots[s.top - 1].is_none() {
                s.top -= 1;
            }
            if let Some((slot, _)) = t.stack {
                memory::free_kernel_stack(slot);
            }
            if t.user && t.linux.is_none() {
                memory::destroy_address_space(t.root); // a Linux process frees its own
            }
            // Its registers do not stay in the CPU for the next one.
            if unsafe { *FPU_OWNER.get() } == i {
                unsafe { *FPU_OWNER.get() = NOBODY };
                let traps = unsafe { *FPU_TRAPS.get() };
                fpu_traps(false);
                unsafe { arch::restore_registers((*FPU_CLEAN.get()).0.as_ptr()) };
                fpu_traps(traps);
            }
            Some(Some((ending, t.personality, t.linux)))
        });
        match done {
            Some(Some((ending, personality, mut linux))) => {
                crate::immune::ended(id, personality);
                let mut output = None;
                let mut ending = ending;
                if let Some(l) = linux.as_deref_mut() {
                    crate::storage::ended(id);
                    crate::net::ended(id);
                    ending = crate::processes::status(id, l).unwrap_or(ending);
                    output = crate::processes::reaped(id, l);
                }
                drop(linux);
                return Some((ending, output));
            }
            Some(None) => return None,
            None => unsafe { core::arch::asm!("int 0x81") },
        }
    }
}

/// System calls thread `id` has made so far.
pub fn syscalls(id: u64) -> u64 {
    without_interrupts(|| find(id).map_or(0, |t| t.syscalls))
}

/// Whether thread `id` is still running (has not ended).
pub fn running(id: u64) -> bool {
    without_interrupts(|| find(id).is_some_and(|t| t.ending.is_none()))
}

/// Whether task `id` is there and runs in ring 3 (hito N12: a driver is not the kernel's code).
pub fn in_ring3(id: u64) -> bool {
    without_interrupts(|| find(id).is_some_and(|t| t.user && t.ending.is_none()))
}

/// The address space of thread `id`.
pub fn root_of(id: u64) -> Option<u64> {
    without_interrupts(|| find(id).map(|t| t.root))
}

/// Context switches so far.
pub fn switches() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}
