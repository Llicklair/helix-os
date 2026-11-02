//! Receives a capability and uses it (hito N3.2). Slot 0 is channel Y, to receive. The
//! message on Y brings a capability for channel Z, to send only: it sends on Z, and it
//! cannot pass the capability on (it came without the right to grant). Ends with 0 if
//! all of that held.
#![no_std]
#![no_main]

use helix_user::{error, exit, receive, rights, send, send_granting};

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let mut buffer = [0u8; 8];
    let Some(z) = receive(0, &mut buffer).cap else { exit(1) };
    if send(z, b"from taker") != 0 {
        exit(2);
    }
    if send_granting(z, b"again", z, rights::SEND) != error::NO_RIGHT {
        exit(3);
    }
    exit(0)
}
