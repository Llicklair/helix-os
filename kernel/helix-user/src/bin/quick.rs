//! Ends at once: the kernel makes and unmakes a thousand of these (hito N2.5).
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    helix_user::exit(arg)
}
