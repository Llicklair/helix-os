//! Recurses until its stack runs out. The page below the stack is never mapped, so the
//! kernel sees it and stops it (hito N2.4).
#![no_std]
#![no_main]

#[inline(never)]
#[allow(unconditional_recursion)] // that is the point
fn deeper(n: u64) -> u64 {
    let room = [n; 64];
    core::hint::black_box(&room);
    deeper(n + 1).wrapping_add(room[7])
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    helix_user::exit(deeper(0))
}
