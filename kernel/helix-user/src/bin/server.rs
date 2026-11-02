//! Answers requests: a number in, the next one out. Slot 0 is where requests come, slot 1
//! where answers go; u64::MAX ends it. As `service`, it is what the kernel's immune system
//! learns (hito N3.4).
#![no_std]
#![no_main]

use helix_user::{exit, receive, send};

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let mut buffer = [0u8; 8];
    loop {
        if receive(0, &mut buffer).len != 8 {
            exit(1);
        }
        let n = u64::from_le_bytes(buffer);
        if n == u64::MAX {
            exit(0);
        }
        if send(1, &(n + 1).to_le_bytes()) != 0 {
            exit(2);
        }
    }
}
