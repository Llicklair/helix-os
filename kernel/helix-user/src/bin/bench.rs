//! What an empty system call costs: the cycles of 100 000 calls that do nothing, divided
//! by 100 000, given back as the exit code (hito N2.6).
#![no_std]
#![no_main]

const CALLS: u64 = 100_000;

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    for _ in 0..1000 {
        helix_user::nothing(); // warm up
    }
    let start = helix_user::cycles();
    for _ in 0..CALLS {
        helix_user::nothing();
    }
    let end = helix_user::cycles();
    helix_user::exit((end - start) / CALLS)
}
