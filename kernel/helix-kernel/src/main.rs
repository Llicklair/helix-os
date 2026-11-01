//! The Hélix kernel (docs/nucleo.md). For now it boots, takes the machine over and runs
//! the boot test of hito N1: memory, interrupts, the timer and preemptive scheduling.
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
mod serial;
mod apic;
mod arch;
mod gdt;
mod heap;
mod memory;
mod sched;
mod screen;
mod tests;
mod trap;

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
    trap::init();
    memory::init(info); // from here on, the kernel's own page tables
    heap::init();
    screen::init(info);
    apic::init();
    sched::init();
    tests::run(info)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    arch::disable_interrupts();
    kprintln!("HELIX-KERNEL: PANIC: {info}");
    kprintln!("HELIX-KERNEL: FAIL");
    arch::exit(arch::EXIT_FAIL)
}
