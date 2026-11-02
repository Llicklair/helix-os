//! The init of a Linux that does nothing else (kernel/linux-bench/boot.sh): measures what a
//! system call costs, the same way helix-user's bench does on the Hélix kernel (rdtsc
//! around 100 000 calls, after a warm-up), and what a round trip between two processes
//! costs through pipes, as helix-user's client measures one through channels (hitos N2.6
//! and N3.6). Then Linux's side of hito N4: the cases of linux-cases.rs, one line each, as
//! the Hélix kernel writes them, and what getppid and a program's whole life cost here.
//! Says it all on the console and powers off.

use std::arch::asm;
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};

mod cases {
    include!("../../linux-cases.rs");
}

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

const ROUND_TRIPS: u64 = 10_000;

/// Cycles per round trip of 8 bytes to a child process and 8 bytes back (the number plus
/// one), through two pipes: 4 system calls, as a request and its answer on Hélix.
fn pipe_round_trip() -> u64 {
    let (mut there, mut back) = ([0i32; 2], [0i32; 2]);
    unsafe {
        syscall(22, there.as_mut_ptr() as u64, 0, 0, 0, 0); // pipe
        syscall(22, back.as_mut_ptr() as u64, 0, 0, 0, 0);
    }
    let mut buffer = [0u8; 8];
    let child = unsafe { syscall(57, 0, 0, 0, 0, 0) }; // fork
    // Each side closes the ends it does not use: a child that kept the write end of the
    // way there would never see it end, and would never exit.
    if child == 0 {
        unsafe {
            syscall(3, there[1] as u64, 0, 0, 0, 0);
            syscall(3, back[0] as u64, 0, 0, 0, 0);
        }
        loop {
            if unsafe { syscall(0, there[0] as u64, buffer.as_mut_ptr() as u64, 8, 0, 0) } != 8 {
                unsafe { syscall(60, 0, 0, 0, 0, 0) }; // exit
            }
            let answer = (u64::from_le_bytes(buffer) + 1).to_le_bytes();
            unsafe { syscall(1, back[1] as u64, answer.as_ptr() as u64, 8, 0, 0) };
        }
    }
    unsafe {
        syscall(3, there[0] as u64, 0, 0, 0, 0);
        syscall(3, back[1] as u64, 0, 0, 0, 0);
    }
    let ask = |i: u64, buffer: &mut [u8; 8]| unsafe {
        syscall(1, there[1] as u64, i.to_le_bytes().as_ptr() as u64, 8, 0, 0);
        syscall(0, back[0] as u64, buffer.as_mut_ptr() as u64, 8, 0, 0);
    };
    for i in 0..1000 {
        ask(i, &mut buffer);
    }
    let start = cycles();
    let mut wrong = 0;
    for i in 0..ROUND_TRIPS {
        ask(i, &mut buffer);
        wrong += (u64::from_le_bytes(buffer) != i + 1) as u64;
    }
    let spent = cycles() - start;
    unsafe {
        syscall(3, there[1] as u64, 0, 0, 0, 0); // close: the child's read ends
        syscall(61, child as u64, 0, 0, 0, 0); // wait4
    }
    if wrong > 0 { 0 } else { spent / ROUND_TRIPS }
}

/// Runs `argv` (its program at /<argv[0]>) with linux-cases.rs's environment and `stdin`:
/// its exit code (256 and the signal if one ended it), its output and its error.
fn run(argv: &[&[u8]], stdin: &[u8]) -> (u64, Vec<u8>, Vec<u8>) {
    let program = format!("/{}", String::from_utf8_lossy(argv[0]));
    let mut command = Command::new(program);
    command.arg0(OsStr::from_bytes(argv[0])).args(argv[1..].iter().map(|a| OsStr::from_bytes(a))).env_clear();
    for pair in cases::ENV {
        let at = pair.iter().position(|&b| b == b'=').unwrap();
        command.env(OsStr::from_bytes(&pair[..at]), OsStr::from_bytes(&pair[at + 1..]));
    }
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let Ok(mut child) = child else { return (999, Vec::new(), Vec::new()) };
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(stdin);
    }
    let Ok(out) = child.wait_with_output() else { return (999, Vec::new(), Vec::new()) };
    let code = out.status.code().map_or(256 + out.status.signal().unwrap_or(0) as u64, |c| c as u64);
    (code, out.stdout, out.stderr)
}

/// Cycles a program's whole life costs here: fork, execve of `busybox true`, wait4, as the
/// average of 100 (after 10).
fn life() -> u64 {
    let argv = [c"busybox".as_ptr(), c"true".as_ptr(), std::ptr::null()];
    let envp = [c"HOME=/".as_ptr(), c"PATH=/bin".as_ptr(), std::ptr::null()];
    let once = || unsafe {
        let child = syscall(57, 0, 0, 0, 0, 0); // fork
        if child == 0 {
            syscall(59, c"/busybox".as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64, 0, 0); // execve
            syscall(60, 127, 0, 0, 0, 0);
        }
        let mut status = 0i32;
        syscall(61, child as u64, &mut status as *mut i32 as u64, 0, 0, 0); // wait4
        status
    };
    for _ in 0..10 {
        once();
    }
    let start = cycles();
    let mut wrong = 0;
    for _ in 0..100 {
        wrong += (once() != 0) as u32;
    }
    if wrong > 0 { 0 } else { (cycles() - start) / 100 }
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
    let pipes = pipe_round_trip();
    let vulnerabilities = "/sys/devices/system/cpu/vulnerabilities";
    println!(
        "HELIX-LINUX: Linux {release}: a system call that does not exist costs {missing} cycles, getppid {getppid} cycles (rdtsc in the program, {CALLS} calls); a round trip between two processes through pipes (8 bytes each way, 4 system calls) {pipes} cycles ({ROUND_TRIPS} round trips); meltdown: {}; spectre_v2: {}",
        read(&format!("{vulnerabilities}/meltdown")),
        read(&format!("{vulnerabilities}/spectre_v2"))
    );
    // Hito N4: the cases, if their programs are here.
    if std::path::Path::new("/busybox").exists() && std::path::Path::new("/linux-check").exists() {
        for (n, (argv, input)) in cases::CASES.iter().enumerate() {
            let mut stdin = Vec::new();
            cases::input(input, &mut stdin);
            let (code, stdout, stderr) = run(argv, &stdin);
            let mut line = String::new();
            let _ = cases::line(n + 1, code, &stdout, &stderr, &mut line);
            println!("{line}");
        }
        let (_, out, _) = run(&[b"linux-check", b"bench"], b"");
        let getppid = String::from_utf8_lossy(&out).trim().to_string();
        println!(
            "HELIX-LINUX: Linux {release}: getppid costs {getppid} cycles in linux-check (the same file as on Hélix); fork, execve and wait4 of `busybox true` {} cycles (average of 100)",
            life()
        );
    }
    // reboot(LINUX_REBOOT_MAGIC1, LINUX_REBOOT_MAGIC2, LINUX_REBOOT_CMD_POWER_OFF)
    unsafe { syscall(169, 0xfee1_dead, 672_274_793, 0x4321_fedc, 0, 0) };
}
