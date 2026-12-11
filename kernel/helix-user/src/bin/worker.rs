//! Works and never gives the CPU up: only the kernel's timer can take it away. Every so
//! often it asks the time, which is how the kernel sees that it is still moving.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    helix_user::write("worker: started\n");
    let mut n: u64 = 0;
    loop {
        n = n.wrapping_add(1);
        if n.is_multiple_of(1 << 14) {
            helix_user::time();
        }
        core::hint::spin_loop();
    }
}
