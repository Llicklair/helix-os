//! Mejora 13 (a dev line of the boot test, M13.3-dev, not a criterion): each task's x87, SSE and
//! AVX registers stay its own across many switches and CPUs, now that they are saved and
//! restored on every switch, and the parts found as at reset are brought back as such (arch.rs).
//! With a seed, it fills ST0, the 16 XMM registers and, if the system keeps AVX, their upper
//! halves, with values made from the seed; with 0 it leaves them all as at reset. Then it gives
//! its turn up TURNS times and after each turn checks them. Exits with how many times they were
//! not as it left them.
//!
//! The program is built without SSE, so nothing but this code touches those registers:
//! whatever is in them when it gets its turn back is what the kernel put back.
#![no_std]
#![no_main]

use core::arch::asm;

use helix_user::{exit, yield_now};

const TURNS: u64 = 10_000;

/// The 16 YMM registers as memory: 32 bytes each, the XMM half first.
#[repr(C, align(32))]
#[derive(PartialEq)]
struct Registers([u64; 64]);

/// Whether the system keeps AVX: CPUID says AVX and OSXSAVE, and XCR0 has SSE and AVX.
fn avx() -> bool {
    #[allow(unused_unsafe)]
    let ecx = unsafe { core::arch::x86_64::__cpuid(1) }.ecx;
    if ecx & (1 << 27) == 0 || ecx & (1 << 28) == 0 {
        return false;
    }
    let xcr0: u32;
    unsafe { asm!("xgetbv", in("ecx") 0u32, out("eax") xcr0, out("edx") _, options(nomem, nostack, preserves_flags)) };
    xcr0 & 6 == 6
}

fn fill(r: &Registers, wide: bool) {
    let p = r.0.as_ptr();
    unsafe {
        if wide {
            asm!(
                "vmovdqu ymm0, [{p}]", "vmovdqu ymm1, [{p} + 32]", "vmovdqu ymm2, [{p} + 64]", "vmovdqu ymm3, [{p} + 96]",
                "vmovdqu ymm4, [{p} + 128]", "vmovdqu ymm5, [{p} + 160]", "vmovdqu ymm6, [{p} + 192]", "vmovdqu ymm7, [{p} + 224]",
                "vmovdqu ymm8, [{p} + 256]", "vmovdqu ymm9, [{p} + 288]", "vmovdqu ymm10, [{p} + 320]", "vmovdqu ymm11, [{p} + 352]",
                "vmovdqu ymm12, [{p} + 384]", "vmovdqu ymm13, [{p} + 416]", "vmovdqu ymm14, [{p} + 448]", "vmovdqu ymm15, [{p} + 480]",
                p = in(reg) p,
                options(nostack, readonly, preserves_flags),
            )
        } else {
            asm!(
                "movdqu xmm0, [{p}]", "movdqu xmm1, [{p} + 32]", "movdqu xmm2, [{p} + 64]", "movdqu xmm3, [{p} + 96]",
                "movdqu xmm4, [{p} + 128]", "movdqu xmm5, [{p} + 160]", "movdqu xmm6, [{p} + 192]", "movdqu xmm7, [{p} + 224]",
                "movdqu xmm8, [{p} + 256]", "movdqu xmm9, [{p} + 288]", "movdqu xmm10, [{p} + 320]", "movdqu xmm11, [{p} + 352]",
                "movdqu xmm12, [{p} + 384]", "movdqu xmm13, [{p} + 416]", "movdqu xmm14, [{p} + 448]", "movdqu xmm15, [{p} + 480]",
                p = in(reg) p,
                options(nostack, readonly, preserves_flags),
            )
        }
    }
}

fn read(r: &mut Registers, wide: bool) {
    let p = r.0.as_mut_ptr();
    unsafe {
        if wide {
            asm!(
                "vmovdqu [{p}], ymm0", "vmovdqu [{p} + 32], ymm1", "vmovdqu [{p} + 64], ymm2", "vmovdqu [{p} + 96], ymm3",
                "vmovdqu [{p} + 128], ymm4", "vmovdqu [{p} + 160], ymm5", "vmovdqu [{p} + 192], ymm6", "vmovdqu [{p} + 224], ymm7",
                "vmovdqu [{p} + 256], ymm8", "vmovdqu [{p} + 288], ymm9", "vmovdqu [{p} + 320], ymm10", "vmovdqu [{p} + 352], ymm11",
                "vmovdqu [{p} + 384], ymm12", "vmovdqu [{p} + 416], ymm13", "vmovdqu [{p} + 448], ymm14", "vmovdqu [{p} + 480], ymm15",
                p = in(reg) p,
                options(nostack, preserves_flags),
            )
        } else {
            asm!(
                "movdqu [{p}], xmm0", "movdqu [{p} + 32], xmm1", "movdqu [{p} + 64], xmm2", "movdqu [{p} + 96], xmm3",
                "movdqu [{p} + 128], xmm4", "movdqu [{p} + 160], xmm5", "movdqu [{p} + 192], xmm6", "movdqu [{p} + 224], xmm7",
                "movdqu [{p} + 256], xmm8", "movdqu [{p} + 288], xmm9", "movdqu [{p} + 320], xmm10", "movdqu [{p} + 352], xmm11",
                "movdqu [{p} + 384], xmm12", "movdqu [{p} + 416], xmm13", "movdqu [{p} + 448], xmm14", "movdqu [{p} + 480], xmm15",
                p = in(reg) p,
                options(nostack, preserves_flags),
            )
        }
    }
}

/// ST0 as a double (the value it was loaded with comes back exactly), without taking it off.
fn st0() -> u64 {
    let mut value = 0u64;
    unsafe { asm!("fst qword ptr [{}]", in(reg) &mut value, options(nostack, preserves_flags)) };
    value
}

/// The x87 tag word: 0xffff while every register is empty, as at reset.
fn tags() -> u16 {
    let mut env = [0u16; 14];
    unsafe { asm!("fnstenv [{}]", in(reg) env.as_mut_ptr(), options(nostack, preserves_flags)) };
    env[4]
}

#[unsafe(no_mangle)]
extern "sysv64" fn _start(seed: u64) -> ! {
    let wide = avx();
    let mut mine = Registers([0; 64]);
    // A double in [1, 2) made from the seed: loading it into ST0 and storing it back is exact.
    let x87 = seed >> 12 | 0x3ff0_0000_0000_0000;
    if seed != 0 {
        for (i, word) in mine.0.iter_mut().enumerate() {
            // Without AVX only the XMM halves are filled (and read back).
            *word =
                if wide || i % 4 < 2 { seed.rotate_left(i as u32 * 7) ^ (i as u64 * 0x9e37_79b9_7f4a_7c15) } else { 0 };
        }
        fill(&mine, wide);
        unsafe { asm!("fld qword ptr [{}]", in(reg) &x87, options(nostack, preserves_flags)) };
    }
    let mut seen = Registers([0; 64]);
    let mut wrong = 0;
    for _ in 0..TURNS {
        yield_now();
        read(&mut seen, wide);
        let x87_right = if seed != 0 { st0() == x87 } else { tags() == 0xffff };
        if seen != mine || !x87_right {
            wrong += 1;
            fill(&mine, wide);
        }
    }
    exit(wrong)
}
