//! Hito N13 (docs/nucleo.md): what kernel/n13-steps.sh asks of the machine, the same on Hélix and
//! on Linux.
//! - `now`: one line with the wall clock (CLOCK_REALTIME) and the clock since boot
//!   (CLOCK_MONOTONIC), in seconds, and the free memory sysinfo says, in KiB: E6 compares the
//!   first two, E8 the last one before and after the desktop.
//! - `kill-named NAME`: SIGKILL to every process whose /proc/<pid>/comm is NAME (E5, the web
//!   process), and how many there were.

use std::fs;

const CLOCK_REALTIME: u64 = 0;
const CLOCK_MONOTONIC: u64 = 1;
const SYS_CLOCK_GETTIME: u64 = 228;
const SYS_SYSINFO: u64 = 99;
const SYS_KILL: u64 = 62;
const SIGKILL: u64 = 9;

fn clock(which: u64) -> f64 {
    let mut ts = [0i64; 2];
    let r = unsafe { super::syscall(SYS_CLOCK_GETTIME, which, ts.as_mut_ptr() as u64, 0, 0, 0, 0) };
    if r < 0 { -1.0 } else { ts[0] as f64 + ts[1] as f64 / 1e9 }
}

/// struct sysinfo of x86_64: freeram at byte 40 and mem_unit at byte 104, as Linux's sysinfo(2).
fn free_kib() -> i64 {
    let mut info = [0u8; 112];
    let r = unsafe { super::syscall(SYS_SYSINFO, info.as_mut_ptr() as u64, 0, 0, 0, 0, 0) };
    if r < 0 {
        return r;
    }
    let free = u64::from_le_bytes(info[40..48].try_into().unwrap());
    let unit = u32::from_le_bytes(info[104..108].try_into().unwrap()).max(1) as u64;
    (free * unit / 1024) as i64
}

pub fn now() -> ! {
    println!("realtime {:.3} monotonic {:.3} free {} KiB", clock(CLOCK_REALTIME), clock(CLOCK_MONOTONIC), free_kib());
    std::process::exit(0)
}

pub fn kill_named(name: &str) -> ! {
    // comm keeps 15 bytes of the name, as Linux's TASK_COMM_LEN (16, with its ending 0).
    let name = &name[..name.len().min(15)];
    let mut killed = 0;
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u64>() else { continue };
        let comm = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if comm.trim_end() == name && unsafe { super::syscall(SYS_KILL, pid, SIGKILL, 0, 0, 0, 0) } == 0 {
            killed += 1;
        }
    }
    println!("kill-named {name}: {killed} killed");
    std::process::exit(if killed > 0 { 0 } else { 1 })
}
