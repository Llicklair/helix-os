//! Tries to write where `owner` keeps its page. In its own address space there is nothing
//! there, and the kernel has to stop it.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    unsafe { (helix_user::OWNER_PAGE as *mut u64).write_volatile(0) };
    helix_user::exit(1) // only if the write went through
}
