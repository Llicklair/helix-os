//! Mejora 13, phase 1: the other CPUs (docs/nucleo.md). The MADT says which there are (acpi.rs).
//! Each one starts with INIT, start-up, start-up, in real mode in the page the loader kept below
//! 1 MiB; the trampoline copied there takes it to long mode, on page tables of its own that map
//! that page one to one and share the kernel's half, and on to `ap_main`, on a stack of its own.
//! There it loads its own GDT and task state (with its own interrupt stacks), the shared IDT and
//! the kernel's page tables, says it is up, and parks: for now the kernel runs on the boot CPU
//! alone, as before, and the others never take an interrupt or run ring 3.
//!
//! Each CPU has a block of its own (`PerCpu`), at `KERNEL_GS_BASE`: the base `swapgs` will bring
//! into GS on every entry from ring 3 (phase 2). GS itself is still the running task's (Wine's
//! thread block, hito N9) while the kernel runs, so until then the kernel reads the MSR.

use core::fmt;
use core::sync::atomic::{AtomicU8, Ordering, fence};

use helix_bootinfo::BootInfo;

use crate::arch::{self, Global};
use crate::memory::{self, BORROWED, KERNEL_STACK_PAGES, PAGE, WRITABLE};
use crate::{acpi, apic, gdt, trap};

/// The most CPUs the kernel uses. Any more in the MADT are left as the firmware left them, and
/// said (`Summary::left_out`).
pub const MAX_CPUS: usize = 16;

/// A CPU's own block. The fields phase 2's entry code reads from assembly come first, at fixed
/// offsets: 0 `this`, 8 `kernel_rsp`, 16 `user_rsp`.
#[repr(C)]
pub struct PerCpu {
    /// The block's own address: once GS is swapped in, `gs:[0]` is a pointer to it.
    pub this: u64,
    /// The top of this CPU's kernel stack, where a system call lands (the boot CPU's still goes
    /// by `trap::SYSCALL_KERNEL_RSP`, the running thread's, until phase 2).
    pub kernel_rsp: u64,
    /// The task's own stack pointer while the system call entry swaps stacks.
    #[allow(dead_code)] // phase 2: syscall_entry, from assembly
    pub user_rsp: u64,
    /// Its number: 0 is the boot CPU, the others go in the MADT's order.
    pub index: u32,
    /// Its local APIC id, as the MADT says.
    pub apic_id: u32,
}

const _: () = assert!(
    core::mem::offset_of!(PerCpu, this) == 0
        && core::mem::offset_of!(PerCpu, kernel_rsp) == 8
        && core::mem::offset_of!(PerCpu, user_rsp) == 16
);

const NO_CPU: PerCpu = PerCpu { this: 0, kernel_rsp: 0, user_rsp: 0, index: 0, apic_id: 0 };
static CPUS: Global<[PerCpu; MAX_CPUS]> = Global::new([NO_CPU; MAX_CPUS]);

/// This CPU's block (what `init` and `ap_main` put in `KERNEL_GS_BASE`).
pub fn this() -> &'static PerCpu {
    unsafe { &*(arch::rdmsr(arch::KERNEL_GS_BASE) as *const PerCpu) }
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

/// On the boot CPU, early (before any memory is handed out, in case the firmware left a table
/// in memory the kernel may take): the MADT's CPUs, and the boot CPU's own block.
pub fn init(info: &BootInfo) {
    let me = apic::id();
    let s = unsafe { &mut *SUMMARY.get() };
    let ids = unsafe { &mut *APIC_IDS.get() };
    s.this = me;
    ids[0] = me;
    let mut n = 0;
    s.listed = acpi::cpus(info.rsdp, |id| {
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
    let block = unsafe { &mut (*CPUS.get())[0] };
    *block = PerCpu { this: block as *const PerCpu as u64, kernel_rsp: 0, user_rsp: 0, index: 0, apic_id: me };
    arch::wrmsr(arch::KERNEL_GS_BASE, block.this);
    match s.listed {
        Some(n) => kprintln!(
            "HELIX-KERNEL: cpus: {n} in the MADT (APIC ids {}), this one is {me}",
            Ids(&s.madt[..n.min(MAX_CPUS)])
        ),
        None => kprintln!("HELIX-KERNEL: cpus: no MADT (RSDP {:#x}), this one is {me}: only it runs", info.rsdp),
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
    for cpu in 1..s.cpus {
        let stacks = [0, 1, 2].map(|which| memory::alloc_cpu_stack(cpu, which));
        let [Some(stack), Some(double_fault), Some(nmi)] = stacks else {
            s.stopped = Some("no memory for their stacks");
            break;
        };
        gdt::prepare(cpu, double_fault, nmi);
        let block = unsafe { &mut (*CPUS.get())[cpu] };
        *block = PerCpu {
            this: block as *const PerCpu as u64,
            kernel_rsp: stack,
            user_rsp: 0,
            index: cpu as u32,
            apic_id: ids[cpu],
        };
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

/// Where each other CPU comes from the trampoline: long mode, interrupts off, the trampoline's
/// page tables and GDT, and its own kernel stack.
extern "sysv64" fn ap_main(cpu: u64) -> ! {
    let cpu = cpu as usize;
    let block = unsafe { &(*CPUS.get())[cpu] };
    gdt::load(cpu);
    trap::load_idt();
    unsafe { arch::set_cr3(memory::root()) };
    arch::wrmsr(arch::KERNEL_GS_BASE, block.this);
    // The boot CPU's CR4 (what the firmware set on it, and SSE and AVX for tasks), and XCR0.
    unsafe { arch::set_cr4((*LIKE.get()).cr4) };
    arch::enable_sse();
    arch::enable_avx();
    trap::init_syscalls();
    let sound = as_it_should_be(cpu, block);
    kprintln!("HELIX-KERNEL: cpu {cpu} (APIC id {}) is up", apic::id());
    STATE[cpu].store(if sound { SOUND } else { ODD }, Ordering::Release);
    // Parked: phase 2 gives it threads to run.
    loop {
        arch::disable_interrupts();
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
