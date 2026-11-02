//! Tries to read the kernel's memory. The kernel has to stop it there.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let kernel = 0xffff_ffff_8000_0000 as *const u64;
    let seen = unsafe { kernel.read_volatile() };
    helix_user::exit(seen | 1) // only if the read went through
}
