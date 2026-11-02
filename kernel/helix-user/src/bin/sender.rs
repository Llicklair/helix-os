//! Sends `count` one-byte messages through slot 0 and ends with how they went: the number
//! that went through, plus the number the law refused times 2^32 (hito N3.3).
#![no_std]
#![no_main]

use helix_user::{error, exit, send};

#[unsafe(no_mangle)]
pub extern "C" fn _start(count: u64) -> ! {
    let (mut sent, mut forbidden) = (0u64, 0u64);
    for i in 0..count {
        match send(0, &[i as u8]) {
            0 => sent += 1,
            error::FORBIDDEN => forbidden += 1,
            _ => {}
        }
    }
    exit(sent | forbidden << 32)
}
