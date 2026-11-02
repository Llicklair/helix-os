//! Receives pages from `lender` (hito N5.4). Slot 0 is where they come, slot 1 answers
//! `lender`, slot 2 goes to a third party. It reads the page shared to be read, writes the
//! one shared to be written, tries to pass the first one on (it is not its own: refused),
//! tells `lender`, and then writes to the page it may only read: it must be stopped there.
#![no_std]
#![no_main]

use helix_user::error::NO_RIGHT;
use helix_user::{exit, receive, send, share};

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let mut m = [0u8; 16];
    let first = receive(0, &mut m);
    let Some((to_read, 1)) = first.pages else { exit(1) };
    let second = receive(0, &mut m);
    let Some((to_write, 1)) = second.pages else { exit(2) };
    let seen = unsafe { core::slice::from_raw_parts(to_read as *const u8, 4096) }.iter().all(|&b| b == 0x5a);
    unsafe { core::ptr::write_bytes(to_write as *mut u8, 0x77, 4096) };
    let passed_on = share(2, b"again", to_read, 1, false);
    let answer = [b'd', b'o', b'n', b'e', seen as u8, (passed_on == NO_RIGHT) as u8, 0, 0];
    send(1, &answer);
    // Read-only: this is where it stops.
    unsafe { (to_read as *mut u8).write_volatile(1) };
    exit(99)
}
