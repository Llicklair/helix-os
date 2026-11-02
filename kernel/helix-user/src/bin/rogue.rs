//! A service gone wrong (hito N3.4): it answers like `server` for a while, then does
//! things the service never did. The kernel runs it under the service's own name, so the
//! immune system judges it by what it learned of the service.
#![no_std]
#![no_main]

use helix_user::{exit, nothing, receive, send, time, yield_now};

const HONEST: u64 = 50;

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let mut buffer = [0u8; 8];
    for _ in 0..HONEST {
        if receive(0, &mut buffer).len != 8 {
            exit(1);
        }
        let n = u64::from_le_bytes(buffer);
        send(1, &(n + 1).to_le_bytes());
    }
    loop {
        time();
        nothing();
        yield_now();
        time();
        nothing();
    }
}
