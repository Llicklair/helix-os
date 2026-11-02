//! The init of a Linux that does nothing else (kernel/linux-bench/boot.sh): measures what a
//! system call costs, the same way helix-user's bench does on the Hélix kernel (rdtsc
//! around 100 000 calls, after a warm-up), says it on the console and powers off.

use std::arch::asm;

const CALLS: u64 = 100_000;

unsafe fn syscall(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d, in("r8") e,
             out("rcx") _, out("r11") _, options(nostack));
    }
    r
}

fn cycles() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    (hi as u64) << 32 | lo as u64
}

/// Cycles per call of system call `n`, without arguments.
fn measure(n: u64) -> u64 {
    for _ in 0..1000 {
        unsafe { syscall(n, 0, 0, 0, 0, 0) };
    }
    let start = cycles();
    for _ in 0..CALLS {
        unsafe { syscall(n, 0, 0, 0, 0, 0) };
    }
    (cycles() - start) / CALLS
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_else(|_| "?".into())
}

fn main() {
    // sysfs, to say which mitigations this kernel turned on (they are part of the cost).
    unsafe { syscall(165, c"sysfs".as_ptr() as u64, c"/sys".as_ptr() as u64, c"sysfs".as_ptr() as u64, 0, 0) };
    let mut uname = [0u8; 390];
    unsafe { syscall(63, uname.as_mut_ptr() as u64, 0, 0, 0, 0) };
    let release = String::from_utf8_lossy(&uname[130..195]).trim_end_matches('\0').to_string();
    let missing = measure(1000); // a call that does not exist: entry, -ENOSYS, way back
    let getppid = measure(110); // the cheapest call that does something
    let vulnerabilities = "/sys/devices/system/cpu/vulnerabilities";
    println!(
        "HELIX-LINUX: Linux {release}: a system call that does not exist costs {missing} cycles, getppid {getppid} cycles (rdtsc in the program, {CALLS} calls); meltdown: {}; spectre_v2: {}",
        read(&format!("{vulnerabilities}/meltdown")),
        read(&format!("{vulnerabilities}/spectre_v2"))
    );
    // reboot(LINUX_REBOOT_MAGIC1, LINUX_REBOOT_MAGIC2, LINUX_REBOOT_CMD_POWER_OFF)
    unsafe { syscall(169, 0xfee1_dead, 672_274_793, 0x4321_fedc, 0, 0) };
}
