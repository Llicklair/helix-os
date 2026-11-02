//! Tries an instruction that only the kernel may run: 0 `cli`, 1 `hlt`, 2 `out`.
#![no_std]
#![no_main]

use core::arch::asm;

#[unsafe(no_mangle)]
pub extern "C" fn _start(which: u64) -> ! {
    unsafe {
        match which {
            0 => asm!("cli"),
            1 => asm!("hlt"),
            _ => asm!("out dx, al", in("dx") 0x3f8u16, in("al") b'!'),
        }
    }
    helix_user::exit(1) // only if the instruction ran
}
