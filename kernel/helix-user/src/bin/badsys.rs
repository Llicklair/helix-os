//! Calls the kernel the wrong way on purpose: a call that does not exist, and memory that
//! is not its own. Each one has to come back as an error. Ends with 0 if all did, or with
//! a bit set for each one that did not.
#![no_std]
#![no_main]

use helix_user::{call, error, syscall};

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let mine = b"0123456789abcdef";
    let checks = [
        // A call that does not exist.
        unsafe { syscall(999, 0, 0, 0) } == error::NO_CALL,
        // The kernel's memory, memory that is nobody's, and an address that wraps around.
        unsafe { syscall(call::WRITE, 0xffff_ffff_8000_0000, 16, 0) } == error::FAULT,
        unsafe { syscall(call::WRITE, 0x5000_0000_0000, 16, 0) } == error::FAULT,
        unsafe { syscall(call::WRITE, u64::MAX - 4, 16, 0) } == error::FAULT,
        // Its own memory, but far more of it than there is.
        unsafe { syscall(call::WRITE, mine.as_ptr() as u64, 1 << 40, 0) } == error::INVALID,
        // And a right call still works.
        unsafe { syscall(call::WRITE, mine.as_ptr() as u64, 0, 0) } == 0,
    ];
    let mut wrong = 0u64;
    for (i, ok) in checks.iter().enumerate() {
        if !ok {
            wrong |= 1 << i;
        }
    }
    helix_user::exit(wrong)
}
