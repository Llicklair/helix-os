//! Sends `n` requests (0, 1, 2, ...) through slot 0 and checks that each answer on slot 1
//! is the next number, in order: a lost, duplicated or reordered message shows. Then ends
//! the server. `n` is the low 32 bits of its argument; with bit 63 set, it ends with the
//! cycles per round trip instead of the number of wrong answers (hito N3.6).
#![no_std]
#![no_main]

use helix_user::{cycles, error, exit, receive, send, yield_now};

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let n = arg & 0xffff_ffff;
    let measure = arg >> 63 == 1;
    let mut buffer = [0u8; 8];
    let mut wrong = 0u64;
    let start = cycles();
    for i in 0..n {
        while send(0, &i.to_le_bytes()) == error::AGAIN {
            yield_now();
        }
        let answer = receive(1, &mut buffer);
        if answer.len != 8 || u64::from_le_bytes(buffer) != i + 1 {
            wrong += 1;
        }
    }
    let spent = cycles() - start;
    send(0, &u64::MAX.to_le_bytes());
    exit(if measure { spent / n.max(1) } else { wrong })
}
