//! The Hélix kernel (docs/nucleo.md). For now it boots, takes the machine over and runs
//! the boot tests of hitos N1 (memory, interrupts, the timer, preemptive scheduling), N2
//! (user tasks in ring 3, isolation, system calls, W^X), N3 (capability messages, the law
//! and the immune engine inside the kernel), N4 (the Linux personality), N5 (the disk and
//! its files, outside the kernel), N6 (dynamic Linux programs, from the disk), N7 (Linux
//! processes: fork, execve, wait, pipes and signals) and N8 (Linux threads and local sockets).
//! Mejora 13 starts the other CPUs (smp.rs), which run threads too, with one CPU at a time inside
//! the kernel (bkl.rs).
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
mod serial;
mod acpi;
mod alarms;
mod apic;
mod arch;
mod bkl;
mod clock;
mod copy;
mod cpuinfo;
mod fifo;
mod files;
mod font;
mod futex;
mod gdt;
mod heap;
mod immune;
mod inotify;
mod inotify_logic;
mod input;
mod ipc;
mod learning;
mod linux;
mod log;
// ampliacion.md, D8: USB sticks.
mod media;
mod memory;
mod net;
// ampliacion.md, R1: the network as programs see it.
/// D3: the devices' interrupts (MSI, MSI-X).
mod irq;
mod netif;
mod pci;
mod person;
mod pidfd;
mod pipes;
mod power;
mod processes;
mod procfs;
mod profiles;
mod programs;
mod rescue;
mod sched;
mod screen;
mod seal;
mod shm;
mod signals;
mod smp;
mod sockets;
mod sound;
mod space;
mod storage;
mod syscall;
mod system;
mod task;
mod tests;
mod tests10;
mod tests11;
mod tests2;
mod tests3;
mod tests4;
mod tests5;
mod tests6;
mod tests7;
mod tests8;
mod tests9;
mod tests_a1;
// ampliacion.md, A3: installing programs of Ubuntu.
mod tests_a3;
mod tests_both;
mod tests_c1;
mod tests_d4;
mod tests_d5;
mod tests_d6;
mod tests_d7;
// ampliacion.md, D8: USB sticks.
mod slots;
mod tests_d8;
mod tests_e1;
mod tests_h1;
mod tests_j1;
mod tests_k1;
mod tests_m10;
mod tests_m11;
mod tests_m12;
mod tests_m13;
mod tests_m14;
mod tests_m7;
mod tests_m8;
mod tests_m9;
mod tests_n12;
mod tests_n13;
mod tests_n15;
mod tests_n16;
mod tests_n17;
mod tests_n18;
mod tests_o1;
mod tests_p1;
mod tests_r1;
mod tests_settings;
mod tests_sys;
mod tests_u1;
// A boot for a person to use, not a test (kernel/preview.sh).
mod preview;
// A boot for development, not a test: lost wakeups (kernel/wakes.sh).
mod tests_v1;
mod timebase;
mod timers;
mod tlb;
#[cfg(feature = "trace")]
mod trace;
mod trap;
mod tty;
mod users;
mod wakes;
// U1: entering as a user, and the SHA-256 it checks passwords with (helix-user's own, the same
// file).
mod login;
// A1: the programs the person approved.
mod approvals;
#[allow(dead_code)]
#[path = "../../helix-user/src/sha256.rs"]
mod sha256;

// ampliacion.md, the fourth batch: B1 (the system boot, its boot screen and the consoles) and U2
// (passwords and new accounts), and their tests with L1's.
mod accounts;
mod accounts_text;
mod bootscreen;
mod consoles;
mod startup;
mod tests_b1;
mod tests_l1;
mod tests_u2;
// F1 and T1: F1.2, F1.3 and T1.3's boot test, in the system boot.
mod tests_f1;
// I1: the disks, and one of them whole for the installer the person approved; and its boot test.
mod disks;
mod tests_i1;
mod tests_w2;
// ampliacion.md, X1: the boot test of the programs of X11.
mod tests_x1;

use helix_bootinfo::{BootInfo, MAGIC};

/// Where helix-boot jumps, with interrupts off, on the loader's page tables and stack.
#[unsafe(no_mangle)]
extern "sysv64" fn _start(info: &'static BootInfo) -> ! {
    serial::init();
    kprintln!("HELIX-KERNEL: Hélix kernel {} starting", env!("CARGO_PKG_VERSION"));
    if info.magic != MAGIC {
        panic!("not started by helix-boot (boot information magic {:#x})", info.magic);
    }
    gdt::init();
    smp::early(); // mejora 13: this CPU's block in GS, before any exception can come
    // The SHA-256 the kernel shares with ring 3: never with the SSE registers in ring 0.
    sha256::plain_only();
    arch::enable_sse();
    if arch::enable_avx() {
        let (with, has) = arch::xsave_kind();
        let yes = |b: bool| if b { "yes" } else { "no" };
        kprintln!(
            "HELIX-KERNEL: AVX on: its registers are kept with {with} (the CPU has {} {}, {} {}, {} {}, {} {})",
            has[0].0,
            yes(has[0].1),
            has[1].0,
            yes(has[1].1),
            has[2].0,
            yes(has[2].1),
            has[3].0,
            yes(has[3].1)
        );
    }
    trap::init();
    trap::init_syscalls();
    smp::init(info); // mejora 13: the MADT's CPUs, before any memory is handed out
    memory::init(info); // from here on, the kernel's own page tables
    heap::init();
    files::init(info);
    screen::init(info);
    apic::init();
    sched::init();
    linux::set_realtime_base(info.time); // hito N13: the wall clock, from the firmware
    power::init(info.acpi); // ampliacion.md, E1: the ACPI tables
    slots::set_booted(info.slot); // hito N19: the slot the loader chose
    // Hito N20: whether Secure Boot was on, and whose key signed this kernel.
    slots::set_secure(info.secure == 1, &info.signer[..(info.signer_len as usize).min(info.signer.len())]);
    // Hito N21: whether the loader started this kernel as the rescue.
    slots::set_rescue(info.rescue == 1, info.slot_kernels);
    // Hito N21: the seal after its mark, kept for the rescue to read from this kernel's file.
    let _ = seal::mark();
    smp::start(info); // mejora 13: the other CPUs start, say so and wait for threads to run
    smp::tell_firmware(); // mejora 14: what the firmware left (x2APIC, the MADT) and what started
    tests::run(info)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    arch::disable_interrupts();
    kprintln!("HELIX-KERNEL: PANIC: {info}");
    kprintln!("HELIX-KERNEL: FAIL");
    if storage::on_stick() {
        // Mejora 14: a PC has no isa-debug-exit, and nothing is saved after a panic. The screen
        // keeps it for 15 s (by the TSC: the timer may be what failed), then the PC starts again
        // by itself (P1). In QEMU the first line ends it.
        arch::outl(0xf4, arch::EXIT_FAIL);
        let hz = timebase::rates().1.max(1_000_000_000);
        let t0 = arch::cycles();
        while arch::cycles() - t0 < 15 * hz {
            core::hint::spin_loop();
        }
        power::reboot()
    }
    arch::exit(arch::EXIT_FAIL)
}
