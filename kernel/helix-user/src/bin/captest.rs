//! Uses capabilities the wrong ways, and one right way (hito N3.2). It starts with slot 0:
//! channel X, send only; slot 1: channel Y, send and grant; slot 2: channel Z, send and
//! grant. Ends with 0 if every wrong way was refused and the right one went through, or
//! with a bit set for each that did not.
#![no_std]
#![no_main]

use helix_user::{error, exit, receive, rights, send, send_granting};

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let mut buffer = [0u8; 8];
    let checks = [
        // Slots it does not have: empty, and far out of range.
        send(5, b"x") == error::BAD_CAP,
        send(99, b"x") == error::BAD_CAP,
        // A right it does not have: receiving on X.
        receive(0, &mut buffer).len == error::NO_RIGHT,
        // Granting X, which it holds without the right to grant.
        send_granting(1, b"x", 0, rights::SEND) == error::NO_RIGHT,
        // Granting Z with more rights than it holds (it cannot receive on Z).
        send_granting(1, b"z", 2, rights::SEND | rights::RECEIVE) == error::NO_RIGHT,
        // The right way: Z, to send only, through Y.
        send_granting(1, b"z", 2, rights::SEND) == 0,
    ];
    let mut wrong = 0u64;
    for (i, ok) in checks.iter().enumerate() {
        if !ok {
            wrong |= 1 << i;
        }
    }
    exit(wrong)
}
