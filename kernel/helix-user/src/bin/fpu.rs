//! Hito N4.5: the floating point and SSE registers are each task's own. Fills the 16 XMM
//! registers with a pattern made from its argument, gives its turn up 10 000 times, and
//! after each turn checks that the registers still hold its own pattern. Exits with how
//! many times they did not.
//!
//! The program is built without SSE, so nothing but this code touches those registers:
//! whatever is in them when it gets its turn back is what the kernel put back.
#![no_std]
#![no_main]

use core::arch::asm;

use helix_user::{exit, yield_now};

const TURNS: u64 = 10_000;

/// The 16 registers as memory: 16 bytes each.
#[repr(C, align(16))]
struct Registers([u64; 32]);

fn fill(r: &Registers) {
    unsafe {
        asm!(
            "movdqu xmm0, [{p}]", "movdqu xmm1, [{p} + 16]", "movdqu xmm2, [{p} + 32]", "movdqu xmm3, [{p} + 48]",
            "movdqu xmm4, [{p} + 64]", "movdqu xmm5, [{p} + 80]", "movdqu xmm6, [{p} + 96]", "movdqu xmm7, [{p} + 112]",
            "movdqu xmm8, [{p} + 128]", "movdqu xmm9, [{p} + 144]", "movdqu xmm10, [{p} + 160]", "movdqu xmm11, [{p} + 176]",
            "movdqu xmm12, [{p} + 192]", "movdqu xmm13, [{p} + 208]", "movdqu xmm14, [{p} + 224]", "movdqu xmm15, [{p} + 240]",
            p = in(reg) r.0.as_ptr(),
            options(nostack, readonly, preserves_flags),
        )
    }
}

fn read(r: &mut Registers) {
    unsafe {
        asm!(
            "movdqu [{p}], xmm0", "movdqu [{p} + 16], xmm1", "movdqu [{p} + 32], xmm2", "movdqu [{p} + 48], xmm3",
            "movdqu [{p} + 64], xmm4", "movdqu [{p} + 80], xmm5", "movdqu [{p} + 96], xmm6", "movdqu [{p} + 112], xmm7",
            "movdqu [{p} + 128], xmm8", "movdqu [{p} + 144], xmm9", "movdqu [{p} + 160], xmm10", "movdqu [{p} + 176], xmm11",
            "movdqu [{p} + 192], xmm12", "movdqu [{p} + 208], xmm13", "movdqu [{p} + 224], xmm14", "movdqu [{p} + 240], xmm15",
            p = in(reg) r.0.as_mut_ptr(),
            options(nostack, preserves_flags),
        )
    }
}

#[unsafe(no_mangle)]
extern "sysv64" fn _start(seed: u64) -> ! {
    let mut mine = Registers([0; 32]);
    for (i, word) in mine.0.iter_mut().enumerate() {
        *word = seed.rotate_left(i as u32 * 7) ^ (i as u64 * 0x9e37_79b9_7f4a_7c15);
    }
    fill(&mine);
    let mut seen = Registers([0; 32]);
    let mut wrong = 0;
    for _ in 0..TURNS {
        yield_now();
        read(&mut seen);
        if seen.0 != mine.0 {
            wrong += 1;
            fill(&mine);
        }
    }
    exit(wrong)
}
