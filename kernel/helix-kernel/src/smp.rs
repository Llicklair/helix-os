//! Mejora 13: the other CPUs (docs/nucleo.md). The MADT says which there are (acpi.rs).
//! Each one starts with INIT, start-up, start-up, in real mode in the page the loader kept below
//! 1 MiB; the trampoline copied there takes it to long mode, on page tables of its own that map
//! that page one to one and share the kernel's half, and on to `ap_main`, on a stack of its own.
//! There it loads its own GDT and task state (with its own interrupt stacks), the shared IDT and
//! the kernel's page tables, says it is up, and joins the scheduler (phase 2): it waits with
//! nothing to run until another CPU wakes it (`wake_one`), and from then on runs threads as the
//! boot CPU does, with one CPU at a time inside the kernel (bkl.rs).
//!
//! Each CPU has a block of its own (`PerCpu`). Inside the kernel GS is that block: `swapgs` on
//! every entry from ring 3 and before every way back to it (trap.rs), so that a task's own GS
//! base (Wine's thread block, hito N9) waits in `KERNEL_GS_BASE` meanwhile.

use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering, fence};

use helix_bootinfo::BootInfo;

use crate::arch::{self, Global};
use crate::memory::{self, BORROWED, KERNEL_STACK_PAGES, PAGE, WRITABLE};
use crate::trap::TrapFrame;
use crate::{acpi, apic, gdt, trap};

/// The most CPUs the kernel uses. Any more in the MADT are left as the firmware left them, and
/// said (`Summary::left_out`).
pub const MAX_CPUS: usize = 16;

/// `PerCpu::current` while a CPU runs no thread: it waits in its idle loop.
pub const IDLE: usize = usize::MAX;

/// A CPU's own block. What the entry code reads from assembly comes first, at fixed offsets
/// (trap.rs): 0 `this`, 8 `kernel_rsp`, 16 `user_rsp`, 24 `exit`, 32 `current`, 40 `leaving`,
/// 48 `root`.
#[repr(C, align(64))]
pub struct PerCpu {
    /// The block's own address: inside the kernel `gs:[0]` is a pointer to it.
    pub this: u64,
    /// The top of the running thread's kernel stack, where a system call lands (sched.rs keeps
    /// it up to date).
    pub kernel_rsp: u64,
    /// The task's own stack pointer while the system call entry swaps stacks.
    pub user_rsp: u64,
    /// What trap_common does on the way out, once it is on the stack of what it goes back to,
    /// in one word that is 0 on most ways out: EXIT_RELEASE, let the big kernel lock go (bkl.rs);
    /// EXIT_SWITCHED, it switched (sched::switch_once): `root` into CR3, which flushes the whole
    /// TLB, and `leaving` back to usize::MAX.
    pub exit: u64,
    /// The slot of the thread it runs (sched.rs), or IDLE.
    pub current: usize,
    /// The slot of the thread it is leaving, until trap_common is off that thread's stack (then
    /// usize::MAX): nothing frees that stack meanwhile (sched::bury).
    pub leaving: usize,
    /// The address space it runs now: its thread's, or the kernel's while idle.
    pub root: u64,
    /// The thread it runs may have to leave it (another CPU ended, froze or stopped it, or the
    /// person's console opened): the next entry from ring 3 looks (sched::must_leave). Only
    /// then, so that the usual entry costs one load.
    pub leave: bool,
    /// Its number: 0 is the boot CPU, the others go in the MADT's order.
    pub index: u32,
    /// Its local APIC id, as the MADT says.
    pub apic_id: u32,
    /// Whether it has the big kernel lock (bkl.rs).
    pub holds_bkl: bool,
    /// It was sent a WAKE it has not taken yet: no other is sent to it meanwhile.
    pub kicked: bool,
    /// Where its idle loop goes on: a frame on the CPU's own stack.
    pub idle_frame: *mut TrapFrame,
    /// The slot its round of the threads goes on from.
    pub turn: usize,
    /// The FS base and the task's GS base it last wrote (sched.rs writes them only on change).
    pub fs_now: u64,
    pub gs_now: u64,
    /// Since boot: switches to a task on it, and timer ticks that found ring 3 running on it
    /// (M13-dev lines, in the boot test).
    pub to_task: u64,
    pub user_ticks: u64,
    /// It is in the scheduler: started, and in its idle loop or running threads.
    pub online: AtomicBool,
    /// Phase 3 (S3, tlb.rs): flushes of its TLB other CPUs asked for, and the ones it has done.
    /// While they differ it owes one.
    pub flush_wanted: AtomicU64,
    pub flush_done: AtomicU64,
    /// S6: the times it waited for the big kernel lock, and the cycles it waited (bkl.rs).
    pub lock_waits: AtomicU64,
    pub lock_cycles: AtomicU64,
}

const _: () = assert!(
    core::mem::offset_of!(PerCpu, this) == 0
        && core::mem::offset_of!(PerCpu, kernel_rsp) == 8
        && core::mem::offset_of!(PerCpu, user_rsp) == 16
        && core::mem::offset_of!(PerCpu, exit) == 24
        && core::mem::offset_of!(PerCpu, current) == 32
        && core::mem::offset_of!(PerCpu, leaving) == 40
        && core::mem::offset_of!(PerCpu, root) == 48
);

/// `PerCpu::exit`'s bits.
pub const EXIT_RELEASE: u64 = 1;
pub const EXIT_SWITCHED: u64 = 2;

#[allow(clippy::declare_interior_mutable_const)] // only to fill `CPUS`, one fresh copy each
const NO_CPU: PerCpu = PerCpu {
    this: 0,
    kernel_rsp: 0,
    user_rsp: 0,
    exit: 0,
    current: IDLE,
    leaving: usize::MAX,
    root: 0,
    leave: false,
    index: 0,
    apic_id: 0,
    holds_bkl: false,
    kicked: false,
    idle_frame: core::ptr::null_mut(),
    turn: 0,
    fs_now: 0,
    gs_now: 0,
    to_task: 0,
    user_ticks: 0,
    online: AtomicBool::new(false),
    flush_wanted: AtomicU64::new(0),
    flush_done: AtomicU64::new(0),
    lock_waits: AtomicU64::new(0),
    lock_cycles: AtomicU64::new(0),
};
static CPUS: Global<[PerCpu; MAX_CPUS]> = Global::new([const { NO_CPU }; MAX_CPUS]);
/// How many blocks are in use: the boot CPU's and those of the others the kernel started.
static USED: AtomicUsize = AtomicUsize::new(1);

/// This CPU's block. With interrupts on, a kernel thread may go on on another CPU after any
/// instruction: so only with them off (or in the entry path, where they are).
#[inline(always)]
pub fn this() -> &'static mut PerCpu {
    let at: u64;
    unsafe { core::arch::asm!("mov {}, gs:[0]", out(reg) at, options(nostack, preserves_flags, readonly)) };
    unsafe { &mut *(at as *mut PerCpu) }
}

/// The slot of the thread running here (sched.rs), in one load: right even in a kernel thread
/// with interrupts on, which may go on on another CPU right after (its slot is the same there).
#[inline(always)]
pub fn current() -> usize {
    let slot: usize;
    unsafe { core::arch::asm!("mov {}, gs:[32]", out(reg) slot, options(nostack, preserves_flags, readonly)) };
    slot
}

/// CPU `index`'s block: what another CPU changes in it, only under the big kernel lock.
#[inline(always)]
pub fn cpu(index: usize) -> &'static mut PerCpu {
    unsafe { &mut (*CPUS.get())[index] }
}

/// Whether `f` holds for some CPU in the scheduler other than this one.
#[inline(always)]
pub fn any_other(mut f: impl FnMut(&PerCpu) -> bool) -> bool {
    let me = this().index as usize;
    (0..USED.load(Ordering::Relaxed)).any(|i| {
        let c = cpu(i);
        i != me && c.online.load(Ordering::Acquire) && f(c)
    })
}

/// The other CPUs that wait with nothing to run and have not been woken yet, one bit each.
#[inline(always)]
pub fn idle_mask() -> u64 {
    let me = this().index as usize;
    (0..USED.load(Ordering::Relaxed))
        .filter(|&i| {
            let c = cpu(i);
            i != me && c.online.load(Ordering::Acquire) && c.current == IDLE && !c.kicked
        })
        .fold(0, |mask, i| mask | 1 << i)
}

/// Wakes one of the CPUs of `mask` that waits with nothing to run, if there is one (a WAKE): it
/// takes the big lock and looks for a thread, and wakes the next one if more are left
/// (sched.rs).
pub fn wake_one(mask: u64) {
    let me = this().index as usize;
    for i in 0..USED.load(Ordering::Relaxed) {
        let c = cpu(i);
        if mask & 1 << i != 0 && i != me && c.online.load(Ordering::Acquire) && c.current == IDLE && !c.kicked {
            c.kicked = true;
            apic::send_vector(c.apic_id, trap::WAKE as u8);
            return;
        }
    }
}

/// Makes CPU `index` look at what it runs at once (a WAKE): its thread ended or was frozen.
pub fn wake(index: usize) {
    let c = cpu(index);
    if index != this().index as usize && c.online.load(Ordering::Acquire) {
        apic::send_vector(c.apic_id, trap::WAKE as u8);
    }
}

/// Phase 3 (S3, tlb.rs): if another CPU asked this one to flush its TLB, it does now (the whole
/// TLB: CR3 again) and says so. From a FLUSH, and from the wait for the big kernel lock, where
/// interrupts are off.
#[inline(always)]
pub fn flush_if_asked() {
    let c = this();
    let wanted = c.flush_wanted.load(Ordering::Acquire);
    if c.flush_done.load(Ordering::Relaxed) != wanted {
        unsafe { arch::set_cr3(arch::cr3()) };
        c.flush_done.store(wanted, Ordering::Release);
    }
}

/// The CPUs in the scheduler, one bit each (S4: what sched_getaffinity counts).
pub fn online_mask() -> u64 {
    (0..USED.load(Ordering::Relaxed))
        .filter(|&i| cpu(i).online.load(Ordering::Acquire))
        .fold(0, |mask, i| mask | 1 << i)
}

/// Every other CPU stops for good (a STOP): before powering off, rebooting or halting (power.rs),
/// so that no program goes on running on them. One that waits for the big kernel lock with
/// interrupts off never takes it, and never gets the lock either: it is stopped as well.
pub fn stop_others() {
    let me = this().index as usize;
    for i in 0..USED.load(Ordering::Relaxed) {
        let c = cpu(i);
        if i != me && c.online.swap(false, Ordering::AcqRel) {
            apic::send_vector(c.apic_id, trap::STOP as u8);
        }
    }
}

/// Whether some CPU is still on the kernel stack of thread slot `slot`, leaving it.
pub fn on_stack_of(slot: usize) -> bool {
    (0..USED.load(Ordering::Relaxed)).any(|i| cpu(i).leaving == slot)
}

/// Each CPU in the scheduler, in order (the boot test, M13.2-dev).
pub fn each(mut f: impl FnMut(&PerCpu)) {
    for i in 0..USED.load(Ordering::Relaxed) {
        let c = cpu(i);
        if c.online.load(Ordering::Acquire) {
            f(c);
        }
    }
}

/// What the MADT says and what came of starting the others, for the boot test (M13.1).
#[derive(Clone, Copy)]
pub struct Summary {
    /// How many enabled CPUs the MADT lists (`None`: no MADT was found).
    pub listed: Option<usize>,
    /// Their local APIC ids, in its order (the first `MAX_CPUS`).
    pub madt: [u32; MAX_CPUS],
    /// The boot CPU's local APIC id, and whether the MADT lists it.
    pub this: u32,
    pub this_listed: bool,
    /// The CPUs the kernel uses (the boot CPU and the others, up to `MAX_CPUS`), and how many it
    /// left out.
    pub cpus: usize,
    pub left_out: usize,
    /// Of the others: how many said they were up, and how many of those found everything as it
    /// should be (`as_it_should_be`).
    pub up: usize,
    pub sound: usize,
    /// The most cycles (the boot CPU's time stamp counter) one took from its first start-up IPI
    /// to saying it was up.
    pub slowest: u64,
    /// Why the others did not all start, if they did not.
    pub stopped: Option<&'static str>,
    /// Mejora 14: IA32_APIC_BASE as the firmware left it, and how many entries of each type the
    /// MADT has (acpi::madt_kinds).
    pub apic_base: u64,
    pub kinds: Option<[u32; 16]>,
}

static SUMMARY: Global<Summary> = Global::new(Summary {
    listed: None,
    madt: [0; MAX_CPUS],
    this: 0,
    this_listed: false,
    cpus: 1,
    left_out: 0,
    up: 0,
    sound: 0,
    slowest: 0,
    stopped: None,
    apic_base: 0,
    kinds: None,
});

pub fn summary() -> Summary {
    unsafe { *SUMMARY.get() }
}

/// The local APIC id of each CPU the kernel uses, by its number (0: the boot CPU).
static APIC_IDS: Global<[u32; MAX_CPUS]> = Global::new([0; MAX_CPUS]);

/// A list of APIC ids, as the serial line says them.
pub struct Ids<'a>(pub &'a [u32]);

impl fmt::Display for Ids<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (i, id) in self.0.iter().enumerate() {
            write!(f, "{}{id}", if i == 0 { "" } else { " " })?;
        }
        Ok(())
    }
}

/// On the boot CPU, first of all (once its GDT is loaded, which zeroes the GS base): its block
/// in GS, before anything that may take an exception (trap.rs reads it on every entry). It runs
/// the boot thread with the big kernel lock (bkl.rs).
pub fn early() {
    let block = cpu(0);
    block.this = block as *const PerCpu as u64;
    block.current = 0;
    block.holds_bkl = true;
    block.online.store(true, Ordering::Release);
    arch::wrmsr(arch::GS_BASE, block.this);
    arch::wrmsr(arch::KERNEL_GS_BASE, 0);
}

/// On the boot CPU, early (before any memory is handed out, in case the firmware left a table
/// in memory the kernel may take): the MADT's CPUs.
pub fn init(info: &BootInfo) {
    let s = unsafe { &mut *SUMMARY.get() };
    s.apic_base = apic::learn_mode();
    s.kinds = acpi::madt_kinds(info.acpi);
    let me = apic::id();
    let ids = unsafe { &mut *APIC_IDS.get() };
    s.this = me;
    ids[0] = me;
    let mut n = 0;
    s.listed = acpi::cpus(info.acpi, |id| {
        if n < MAX_CPUS {
            s.madt[n] = id;
        }
        n += 1;
        if id == me {
            s.this_listed = true;
        } else if s.cpus < MAX_CPUS {
            ids[s.cpus] = id;
            s.cpus += 1;
        } else {
            s.left_out += 1;
        }
    });
    cpu(0).apic_id = me;
    match s.listed {
        Some(n) => kprintln!(
            "HELIX-KERNEL: cpus: {n} in the MADT (APIC ids {}), this one is {me}",
            Ids(&s.madt[..n.min(MAX_CPUS)])
        ),
        None => kprintln!("HELIX-KERNEL: cpus: no MADT (RSDP {:#x}), this one is {me}: only it runs", info.acpi),
    }
    if s.left_out > 0 {
        kprintln!("HELIX-KERNEL: cpus: the kernel uses {MAX_CPUS}, and leaves {} as they are", s.left_out);
    }
}

// --- The trampoline -----------------------------------------------------------------------------

// Copied to the page the loader kept (`BootInfo::trampoline`, below 1 MiB) and run there by each
// other CPU: from real mode (as a start-up IPI leaves it: CS is the page's segment, IP 0) through
// 32-bit protected mode to long mode, then on to `ap_main`. The kernel writes in the copy what is
// only known at run time: the page's own address in the two far jumps and the GDT pointer, and
// the page tables, stack, number and entry of the CPU it starts (`args`). The 64-bit part reads
// those relative to rip; the 32-bit part, relative to ebx, the page's address.
core::arch::global_asm!(
    ".pushsection .rodata.ap_trampoline, \"a\"",
    ".balign 16",
    ".global ap_trampoline",
    "ap_trampoline:",
    // Offsets from the start, for memory operands (they take one symbol each).
    ".set ap_trampoline_gdtr_at, ap_trampoline_gdtr - ap_trampoline",
    ".set ap_trampoline_args_at, ap_trampoline_args - ap_trampoline",
    ".code16",
    "cli",
    "cld",
    "mov ax, cs",
    "mov ds, ax",
    "movzx ebx, ax",
    "shl ebx, 4",
    // A 16-bit lgdt takes 24 bits of base: enough below 1 MiB.
    "lgdt [ap_trampoline_gdtr_at]",
    "mov eax, cr0",
    "or al, 1",
    "mov cr0, eax",
    // jmp far 0x08:(page + ap_trampoline_32), with a 32-bit offset.
    ".byte 0x66, 0xea",
    "ap_trampoline_far32:",
    ".long 0",
    ".word 0x08",
    ".code32",
    "ap_trampoline_32:",
    "mov ax, 0x10",
    "mov ds, ax",
    "mov es, ax",
    "mov ss, ax",
    "mov eax, cr4",
    "or eax, 0x20", // PAE
    "mov cr4, eax",
    "mov eax, dword ptr [ebx + ap_trampoline_args_at]", // the page tables (below 4 GiB)
    "mov cr3, eax",
    "mov ecx, 0xc0000080", // EFER: long mode, and no-execute (the kernel's pages use it)
    "rdmsr",
    "or eax, 0x900",
    "wrmsr",
    // Paging, write protection (W^X holds for the kernel too), NE, ET, MP and protection; with
    // the caches on, which INIT leaves off.
    "mov eax, 0x80010033",
    "mov cr0, eax",
    // jmp far 0x18:(page + ap_trampoline_64): the 64-bit code segment, long mode.
    ".byte 0xea",
    "ap_trampoline_far64:",
    ".long 0",
    ".word 0x18",
    ".code64",
    "ap_trampoline_64:",
    "mov rsp, qword ptr [rip + ap_trampoline_args + 8]",
    "mov rdi, qword ptr [rip + ap_trampoline_args + 16]",
    "mov rax, qword ptr [rip + ap_trampoline_args + 24]",
    "xor ebp, ebp",
    "push 0", // as if called: ap_main never returns
    "jmp rax",
    ".balign 8",
    "ap_trampoline_gdt:",
    ".quad 0",
    ".quad 0x00cf9a000000ffff", // 0x08: 32-bit code
    ".quad 0x00cf92000000ffff", // 0x10: data
    ".quad 0x00af9a000000ffff", // 0x18: 64-bit code
    "ap_trampoline_gdtr:",
    ".word 31",
    ".long 0", // page + ap_trampoline_gdt
    ".balign 8",
    "ap_trampoline_args:",
    ".quad 0, 0, 0, 0", // page tables, stack top, the CPU's number, ap_main
    "ap_trampoline_end:",
    // Where each of those is, from the start: what the kernel needs to fill in a copy.
    ".balign 8",
    ".global ap_trampoline_layout",
    "ap_trampoline_layout:",
    ".quad ap_trampoline_end - ap_trampoline",
    ".quad ap_trampoline_far32 - ap_trampoline",
    ".quad ap_trampoline_32 - ap_trampoline",
    ".quad ap_trampoline_far64 - ap_trampoline",
    ".quad ap_trampoline_64 - ap_trampoline",
    ".quad ap_trampoline_gdtr - ap_trampoline",
    ".quad ap_trampoline_gdt - ap_trampoline",
    ".quad ap_trampoline_args - ap_trampoline",
    ".popsection",
);

#[repr(C)]
struct Layout {
    size: u64,
    far32: u64,
    at32: u64,
    far64: u64,
    at64: u64,
    gdtr: u64,
    gdt: u64,
    args: u64,
}

unsafe extern "C" {
    static ap_trampoline: [u8; 0];
    static ap_trampoline_layout: Layout;
}

/// Copies the trampoline to `page` and fills in its addresses and the page tables `root`.
fn place_trampoline(page: u64, root: u64) {
    let l = unsafe { &ap_trampoline_layout };
    assert!(l.size <= PAGE && l.args.is_multiple_of(8), "the trampoline does not fit its page");
    let to = memory::virt(page);
    let put32 = |at: u64, value: u64| unsafe { (to.add(at as usize) as *mut u32).write_unaligned(value as u32) };
    unsafe { core::ptr::copy_nonoverlapping(&raw const ap_trampoline as *const u8, to, l.size as usize) };
    put32(l.far32, page + l.at32);
    put32(l.far64, page + l.at64);
    put32(l.gdtr + 2, page + l.gdt);
    set_args(page, [root, 0, 0, 0]);
}

/// The trampoline's arguments in its copy at `page`: page tables, stack top, number, entry.
fn set_args(page: u64, args: [u64; 4]) {
    let at = unsafe { ap_trampoline_layout.args };
    unsafe { (memory::virt(page + at) as *mut [u64; 4]).write_volatile(args) };
}

// --- Starting the others ------------------------------------------------------------------------

/// A CPU's state, as it says it: not up (yet), up and as it should be, up but not.
const DOWN: u8 = 0;
const SOUND: u8 = 1;
const ODD: u8 = 2;
static STATE: [AtomicU8; MAX_CPUS] = [const { AtomicU8::new(DOWN) }; MAX_CPUS];

/// The waits of the start, in periods of the timer (~0.5 ms each under QEMU): at least 10 ms
/// after INIT and 200 µs between the start-up IPIs (the Intel manual's MP start), and up to
/// about 2 s for each to say it is up. A wait of n periods lasts at least n - 1 whole ones.
const AFTER_INIT: u32 = 21;
const BETWEEN_STARTUPS: u32 = 2;
pub const TO_SAY_UP: u32 = 4000;

/// What the boot CPU is, for the others to be the same.
struct Like {
    cr4: u64,
    efer: u64,
    xcr0: u64,
}
static LIKE: Global<Like> = Global::new(Like { cr4: 0, efer: 0, xcr0: 0 });

const EFER: u32 = 0xc000_0080;
const OSXSAVE: u64 = 1 << 18;

/// On the boot CPU, once memory, the heap and the APIC run and before any thread: starts every
/// other CPU the MADT lists, one after the other, each with a stack, interrupt stacks, GDT, task
/// state and block of its own; each says it is up (`ap_main`). One that does not within the
/// limit stops the start there: the trampoline's page tables are then left as they are, since it
/// might still come.
pub fn start(info: &BootInfo) {
    let s = unsafe { &mut *SUMMARY.get() };
    if s.cpus == 1 {
        return;
    }
    let page = info.trampoline;
    if page == 0 || !page.is_multiple_of(PAGE) || page + PAGE > 0x10_0000 {
        s.stopped = Some("the loader kept no page below 1 MiB to start them in");
        return;
    }
    // Page tables for the trampoline: the kernel's half, and its page one to one, executable
    // (the kernel's own tables never map the lower half). Its root goes in CR3 in 32-bit mode.
    let Some(root) = memory::new_address_space() else {
        s.stopped = Some("no memory for the trampoline's page tables");
        return;
    };
    if root >= 1 << 32 {
        memory::destroy_address_space(root);
        s.stopped = Some("the trampoline's page tables are above 4 GiB");
        return;
    }
    memory::map(root, page, page, WRITABLE | BORROWED);
    place_trampoline(page, root);
    let cr4 = arch::cr4();
    unsafe {
        *LIKE.get() = Like { cr4, efer: arch::rdmsr(EFER), xcr0: if cr4 & OSXSAVE != 0 { arch::xcr0() } else { 0 } }
    };
    let ids = unsafe { &*APIC_IDS.get() };
    // From here on the lock is taken and let go (bkl.rs): this CPU holds it now, as it should.
    crate::bkl::SOLO.store(false, Ordering::Release);
    for cpu in 1..s.cpus {
        let stacks = [0, 1, 2].map(|which| memory::alloc_cpu_stack(cpu, which));
        let [Some(stack), Some(double_fault), Some(nmi)] = stacks else {
            s.stopped = Some("no memory for their stacks");
            break;
        };
        gdt::prepare(cpu, double_fault, nmi);
        let block = self::cpu(cpu);
        block.this = block as *const PerCpu as u64;
        block.kernel_rsp = stack;
        block.index = cpu as u32;
        block.apic_id = ids[cpu];
        block.root = memory::root();
        USED.store(cpu + 1, Ordering::Release);
        set_args(page, [root, stack, cpu as u64, ap_main as extern "sysv64" fn(u64) -> ! as usize as u64]);
        // Everything above in memory before the CPU starts reading it.
        fence(Ordering::SeqCst);
        apic::send_init(ids[cpu]);
        apic::delay(AFTER_INIT);
        let t0 = arch::cycles();
        apic::send_startup(ids[cpu], (page >> 12) as u8);
        apic::delay(BETWEEN_STARTUPS);
        // A CPU that started with the first ignores the second (it waits for one no longer).
        apic::send_startup(ids[cpu], (page >> 12) as u8);
        if !apic::wait(TO_SAY_UP, || STATE[cpu].load(Ordering::Acquire) != DOWN) {
            kprintln!("HELIX-KERNEL: cpu {cpu} (APIC id {}) did not say it was up", ids[cpu]);
            s.stopped = Some("one did not say it was up in time");
            return;
        }
        s.up += 1;
        s.sound += (STATE[cpu].load(Ordering::Acquire) == SOUND) as usize;
        s.slowest = s.slowest.max(arch::cycles() - t0);
    }
    // Every one that started is on the kernel's page tables now.
    memory::destroy_address_space(root);
}

/// What the MADT's entry types are (ACPI 6.5, 5.2.12): the ones up to 10 by name.
const KINDS: [&str; 11] = [
    "local APIC",
    "I/O APIC",
    "interrupt source override",
    "NMI source",
    "local APIC NMI",
    "local APIC address override",
    "I/O SAPIC",
    "local SAPIC",
    "platform interrupt sources",
    "local x2APIC",
    "local x2APIC NMI",
];

/// The MADT's entries by type, as the boot line says them.
struct Kinds(Option<[u32; 16]>);

impl fmt::Display for Kinds {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Some(kinds) = self.0 else { return f.write_str("no MADT") };
        write!(f, "{} entries", kinds.iter().sum::<u32>())?;
        for (kind, n) in kinds.iter().enumerate() {
            // Types 0 and 9 always, even as none: they are the CPUs.
            if *n > 0 || kind == 0 || kind == 9 {
                match KINDS.get(kind) {
                    Some(name) => write!(f, ", {n} of type {kind} ({name})")?,
                    None if kind == 15 => write!(f, ", {n} of type 15 or above")?,
                    None => write!(f, ", {n} of type {kind}")?,
                }
            }
        }
        Ok(())
    }
}

/// Mejora 14: one line of what the firmware left, for a PC the kernel has not run on yet (an
/// i7-8700 on a Z390): IA32_APIC_BASE and whether it has x2APIC mode on (EXTD), the MADT's
/// entries by type, and how many CPUs started. With x2APIC mode on the kernel uses it (apic.rs).
pub fn tell_firmware() {
    let s = summary();
    let mode = match (s.apic_base & apic::X2APIC != 0, apic::x2apic()) {
        (true, _) => "x2APIC mode on (EXTD set): the kernel reaches the local APICs by their MSRs",
        (false, true) => "x2APIC mode off (EXTD clear), put on by the dev switch",
        (false, false) => "x2APIC mode off (EXTD clear): the local APICs' memory window",
    };
    kprintln!(
        "HELIX-KERNEL: firmware: IA32_APIC_BASE {:#x}, {mode}; the MADT has {}; {} CPU(s) listed as enabled, {} running (this one and {} of the {} others the kernel uses){}{}",
        s.apic_base,
        Kinds(s.kinds),
        s.listed.unwrap_or(0),
        1 + s.up,
        s.up,
        s.cpus - 1,
        if s.stopped.is_some() { ": stopped, " } else { "" },
        s.stopped.unwrap_or("")
    );
}

/// Where each other CPU comes from the trampoline: long mode, interrupts off, the trampoline's
/// page tables and GDT, and its own kernel stack.
extern "sysv64" fn ap_main(cpu: u64) -> ! {
    let cpu = cpu as usize;
    let block = self::cpu(cpu);
    apic::match_mode(); // before anything else of its APIC (apic.rs)
    gdt::load(cpu); // which zeroes the GS base: the block goes in after
    trap::load_idt();
    unsafe { arch::set_cr3(memory::root()) };
    arch::wrmsr(arch::GS_BASE, block.this);
    arch::wrmsr(arch::KERNEL_GS_BASE, 0);
    // The boot CPU's CR4 (what the firmware set on it, and SSE and AVX for tasks), and XCR0.
    unsafe { arch::set_cr4((*LIKE.get()).cr4) };
    arch::enable_sse();
    arch::enable_avx();
    trap::init_syscalls();
    let sound = as_it_should_be(cpu, block);
    kprintln!("HELIX-KERNEL: cpu {cpu} (APIC id {}) is up", apic::id());
    // Its own timer, as the boot CPU's: what takes the CPU back from a thread that never gives
    // it up. It runs only while the CPU runs a thread (sched::switch_once): it starts idle.
    apic::init_cpu();
    apic::timer(false);
    block.online.store(true, Ordering::Release);
    STATE[cpu].store(if sound { SOUND } else { ODD }, Ordering::Release);
    // Its idle loop, on the stack it started on, without the big lock: the first WAKE takes it
    // into the scheduler, which keeps this frame as where the loop goes on (sched::tick).
    arch::enable_interrupts();
    loop {
        arch::halt();
    }
}

#[repr(C, packed)]
struct Pointer {
    _limit: u16,
    base: u64,
}

/// On another CPU that just started: whether it is what the boot CPU made it to be. Its own
/// APIC id (the MADT's), block, GDT, task state and stack; the shared IDT; the kernel's page
/// tables; and the boot CPU's CR4, EFER and XCR0.
fn as_it_should_be(cpu: usize, block: &PerCpu) -> bool {
    let (mut gdt, mut idt) = (Pointer { _limit: 0, base: 0 }, Pointer { _limit: 0, base: 0 });
    let (task, rsp): (u16, u64);
    unsafe {
        core::arch::asm!(
            "sgdt [{gdt}]",
            "sidt [{idt}]",
            "str {task:x}",
            "mov {rsp}, rsp",
            gdt = in(reg) &mut gdt,
            idt = in(reg) &mut idt,
            task = out(reg) task,
            rsp = out(reg) rsp,
            options(nostack, preserves_flags)
        )
    };
    let like = unsafe { &*LIKE.get() };
    let cr4 = arch::cr4();
    let stack = block.kernel_rsp - KERNEL_STACK_PAGES * PAGE..block.kernel_rsp;
    apic::id() == block.apic_id
        && block.index as usize == cpu
        && block.this == block as *const PerCpu as u64
        && core::ptr::eq(this(), block)
        && { gdt.base } == gdt::table(cpu)
        && task == gdt::TSS_SELECTOR
        && { idt.base } == trap::idt()
        && arch::cr3() == memory::root()
        && stack.contains(&rsp)
        && cr4 == like.cr4
        && arch::rdmsr(EFER) == like.efer
        && (cr4 & OSXSAVE == 0 || arch::xcr0() == like.xcr0)
}
