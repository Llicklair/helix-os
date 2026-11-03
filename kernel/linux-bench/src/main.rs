//! The init of a Linux that does nothing else (kernel/linux-bench/boot.sh): measures what a
//! system call costs, the same way helix-user's bench does on the Hélix kernel (rdtsc
//! around 100 000 calls, after a warm-up), and what a round trip between two processes
//! costs through pipes, as helix-user's client measures one through channels (hitos N2.6
//! and N3.6). Then Linux's side of hito N4: the cases of linux-cases.rs, one line each, as
//! the Hélix kernel writes them, and what getppid and a program's whole life cost here.
//! And Linux's side of hito N5: the cases of disk-cases.rs on the same tree (in the
//! initramfs, at /disk), and what reading 8 MiB of the same raw disk costs Linux's own driver
//! (/dev/vda, without its cache). And hito N6's: the cases of dynamic-cases.rs, Ubuntu's
//! coreutils from /usr/bin with Ubuntu's glibc, and what a dynamic program's whole life costs.
//! And hito N7's: the cases of sh-cases.rs, BusyBox's sh running pipelines of those programs,
//! and what fork, execve and wait4 cost from sh, and 8 MiB through a pipe. And hito N8's: the
//! cases of thread-cases.rs (threads and local sockets), and what they cost. And hito N9's: the
//! cases of file-cases.rs (BusyBox's sh at /bin/sh writing in /tmp, a tmpfs, and linux-check's
//! modes of N9), and what writing a file and a signal cost. And hito N10's: the cases of
//! windows-cases.rs (Windows programs on Ubuntu's Wine, as user 1000, in a session), and what
//! starting the session and each case cost. And mejora 7's: what writing 1 MiB and keeping it
//! with fsync costs on ext4.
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

mod disk_cases {
    include!("../../disk-cases.rs");
}

mod dynamic_cases {
    include!("../../dynamic-cases.rs");
}

mod sh_cases {
    include!("../../sh-cases.rs");
}

mod thread_cases {
    include!("../../thread-cases.rs");
}

mod file_cases {
    include!("../../file-cases.rs");
}

mod windows_cases {
    include!("../../windows-cases.rs");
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
/// its exit code (256 and the signal if one ended it), its output and its error. The
/// environment of disk-cases.rs is the same.
fn run(argv: &[&[u8]], stdin: &[u8]) -> (u64, Vec<u8>, Vec<u8>) {
    run_at(&format!("/{}", String::from_utf8_lossy(argv[0])), argv, stdin)
}

/// As `run`, with its program at `program`.
fn run_at(program: &str, argv: &[&[u8]], stdin: &[u8]) -> (u64, Vec<u8>, Vec<u8>) {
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

/// As `run_at`, in the folder `dir`.
fn run_in(dir: &str, program: &str, argv: &[&[u8]]) -> (u64, Vec<u8>, Vec<u8>) {
    let mut command = Command::new(program);
    command.arg0(OsStr::from_bytes(argv[0])).args(argv[1..].iter().map(|a| OsStr::from_bytes(a))).env_clear();
    for pair in cases::ENV {
        let at = pair.iter().position(|&b| b == b'=').unwrap();
        command.env(OsStr::from_bytes(&pair[..at]), OsStr::from_bytes(&pair[at + 1..]));
    }
    command.current_dir(dir);
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let Ok(mut child) = child else { return (999, Vec::new(), Vec::new()) };
    drop(child.stdin.take());
    let Ok(out) = child.wait_with_output() else { return (999, Vec::new(), Vec::new()) };
    let code = out.status.code().map_or(256 + out.status.signal().unwrap_or(0) as u64, |c| c as u64);
    (code, out.stdout, out.stderr)
}

/// `program` with `args` (argv[0] is the program), as user 1000, in windows-cases.rs's folder
/// and with its environment, `stdin` as its input: its exit code, its output and its error, and
/// the cycles it took. Its input, output and error are files in /tmp, as in the research
/// (lab/wine/n10.sh): a process of the session that it starts and stays (Wine's services) would
/// keep a pipe open.
fn as_helix(program: &str, args: &[&str], stdin: &[u8]) -> (u64, Vec<u8>, Vec<u8>, u64) {
    use std::os::unix::process::CommandExt as _;
    let mut command = Command::new(program);
    command.args(args).env_clear().current_dir(windows_cases::DIR).uid(1000).gid(1000);
    for pair in windows_cases::ENV {
        let at = pair.iter().position(|&b| b == b'=').unwrap();
        command.env(OsStr::from_bytes(&pair[..at]), OsStr::from_bytes(&pair[at + 1..]));
    }
    let (input, output, error) = ("/tmp/n10-in", "/tmp/n10-out", "/tmp/n10-err");
    let opened = std::fs::write(input, stdin).ok().and_then(|_| {
        Some((
            std::fs::File::open(input).ok()?,
            std::fs::File::create(output).ok()?,
            std::fs::File::create(error).ok()?,
        ))
    });
    let Some((i, o, e)) = opened else { return (999, Vec::new(), Vec::new(), 0) };
    let t0 = cycles();
    let status = command.stdin(i).stdout(o).stderr(e).status();
    let spent = cycles() - t0;
    let Ok(status) = status else { return (999, Vec::new(), Vec::new(), 0) };
    let code = status.code().map_or(256 + status.signal().unwrap_or(0) as u64, |c| c as u64);
    (code, std::fs::read(output).unwrap_or_default(), std::fs::read(error).unwrap_or_default(), spent)
}

/// Wine's server with `arg`, as user 1000: its exit code.
fn wine_server(arg: &str) -> u64 {
    as_helix(windows_cases::SERVER, &[arg], b"").0
}

/// Everything in the folder `dir` goes (the folder stays).
fn empty(dir: &str) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let _ = if path.is_dir() && !path.is_symlink() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
        }
    }
}

/// Cycles a program's whole life costs here: fork, execve of `busybox true`, wait4, as the
/// average of 100 (after 10).
fn life() -> u64 {
    life_of(c"/busybox", &[c"busybox".as_ptr(), c"true".as_ptr(), std::ptr::null()])
}

/// The same for the program at `path` with `argv` (ended by a null).
fn life_of(path: &std::ffi::CStr, argv: &[*const std::ffi::c_char]) -> u64 {
    let envp = [c"HOME=/".as_ptr(), c"PATH=/bin".as_ptr(), std::ptr::null()];
    let once = || unsafe {
        let child = syscall(57, 0, 0, 0, 0, 0); // fork
        if child == 0 {
            syscall(59, path.as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64, 0, 0); // execve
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

/// Cycles to read the first 8 MiB of /dev/vda without the page cache (O_DIRECT), in reads
/// of 128 KiB, as Hélix's driver reads its window; 0 if it cannot.
fn raw_disk() -> u64 {
    // devtmpfs, for /dev/vda.
    unsafe { syscall(165, c"devtmpfs".as_ptr() as u64, c"/dev".as_ptr() as u64, c"devtmpfs".as_ptr() as u64, 0, 0) };
    const CHUNK: usize = 128 << 10;
    let layout = std::alloc::Layout::from_size_align(CHUNK, 4096).unwrap();
    let buffer = unsafe { std::alloc::alloc(layout) };
    let fd = unsafe { syscall(2, c"/dev/vda".as_ptr() as u64, 0o40000, 0, 0, 0) }; // open, O_DIRECT
    if fd < 0 || buffer.is_null() {
        return 0;
    }
    let t0 = cycles();
    let mut total = 0;
    while total < 8 << 20 {
        let n = unsafe { syscall(0, fd as u64, buffer as u64, CHUNK as u64, 0, 0) };
        if n <= 0 {
            return 0;
        }
        total += n as usize;
    }
    let spent = cycles() - t0;
    unsafe { syscall(3, fd as u64, 0, 0, 0, 0) };
    spent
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
    // Hito N5: the disk's cases, and the raw disk.
    if std::path::Path::new("/disk").exists() && std::path::Path::new("/busybox").exists() {
        assert_eq!(disk_cases::ENV, cases::ENV);
        for (n, argv) in disk_cases::CASES.iter().enumerate() {
            let (code, stdout, stderr) = run(argv, b"");
            let mut line = String::new();
            let _ = disk_cases::line(n + 1, code, &stdout, &stderr, &mut line);
            println!("{line}");
        }
        let sha = disk_cases::CASES[2];
        for _ in 0..2 {
            run(sha, b"");
        }
        let t0 = cycles();
        run(sha, b"");
        let sha_cycles = cycles() - t0;
        println!(
            "HELIX-LINUX: Linux {release}: reading 8 MiB of the raw disk (/dev/vda, O_DIRECT, reads of 128 KiB) costs {} cycles; `busybox sha256sum` of the 8 MiB file from memory (the initramfs) {sha_cycles} cycles (fork, execve and wait4 included)",
            raw_disk()
        );
    }
    // Hito N6: the dynamic programs, from /usr/bin, and a dynamic program's whole life.
    if std::path::Path::new("/usr/bin/true").exists() {
        assert_eq!(dynamic_cases::ENV, cases::ENV);
        for (n, (argv, input)) in dynamic_cases::CASES.iter().enumerate() {
            let mut stdin = Vec::new();
            dynamic_cases::input(input, &mut stdin);
            let program =
                format!("{}{}", String::from_utf8_lossy(dynamic_cases::BIN), String::from_utf8_lossy(argv[0]));
            let (code, stdout, stderr) = run_at(&program, argv, &stdin);
            let mut line = String::new();
            let _ = dynamic_cases::line(n + 1, code, &stdout, &stderr, &mut line);
            println!("{line}");
        }
        println!(
            "HELIX-LINUX: Linux {release}: fork, execve and wait4 of /usr/bin/true (dynamic, Ubuntu's glibc) {} cycles (average of 100)",
            life_of(c"/usr/bin/true", &[c"true".as_ptr(), std::ptr::null()])
        );
    }
    // Hito N7: BusyBox's sh, its pipelines and its signals; and what its processes cost.
    if std::path::Path::new("/usr/bin/sleep").exists() && std::path::Path::new("/busybox").exists() {
        assert_eq!(sh_cases::ENV, cases::ENV);
        let sh = |script: &str| run_at("/busybox", &[b"sh", b"-c", script.as_bytes()], b"");
        for (n, script) in sh_cases::SCRIPTS.iter().enumerate() {
            let (code, stdout, stderr) = sh(script);
            let mut line = String::new();
            let _ = sh_cases::line(n + 1, code, &stdout, &stderr, &mut line);
            println!("{line}");
        }
        let t0 = cycles();
        let (code, _, _) = sh(sh_cases::LOOP);
        let per = if code == 0 { (cycles() - t0) / sh_cases::LOOPS } else { 0 };
        let t0 = cycles();
        let (_, out, _) = sh(sh_cases::SCRIPTS[11]);
        let piped = cycles() - t0;
        println!(
            "HELIX-LINUX: Linux {release}: fork, execve and wait4 of /usr/bin/true from sh ({}) {per} cycles a round (the whole sh, / {}); case 12, 8 MiB through a pipe to wc, {piped} cycles ({})",
            sh_cases::LOOP,
            sh_cases::LOOPS,
            String::from_utf8_lossy(&out).trim()
        );
    }
    // Hito N8: threads and local sockets; and what they cost.
    if std::path::Path::new("/usr/bin/sort").exists() && std::path::Path::new("/usr/bin/linux-check").exists() {
        assert_eq!(thread_cases::ENV, cases::ENV);
        let sh = |script: &str| run_at("/busybox", &[b"sh", b"-c", script.as_bytes()], b"");
        for (n, script) in thread_cases::SCRIPTS.iter().enumerate() {
            let (code, stdout, stderr) = sh(script);
            let mut line = String::new();
            let _ = thread_cases::line(n + 1, code, &stdout, &stderr, &mut line);
            println!("{line}");
        }
        let (_, measured, _) = run_at("/usr/bin/linux-check", &[b"linux-check", b"measure"], b"");
        let t0 = cycles();
        sh(thread_cases::SCRIPTS[0]);
        let sorted = cycles() - t0;
        println!(
            "HELIX-LINUX: Linux {release}: {}; case 1 (sort --parallel=4 of 400 000 lines, and its SHA-256), the whole sh, {sorted} cycles",
            String::from_utf8_lossy(&measured).trim()
        );
    }
    // Hito N9: BusyBox's sh writing in /tmp, a tmpfs, and linux-check's modes of N9; and what
    // writing a file and a signal cost. /proc, for BusyBox: it runs its commands as
    // /proc/self/exe.
    if std::path::Path::new("/bin/sh").exists() && std::path::Path::new("/usr/bin/linux-check").exists() {
        assert_eq!(file_cases::ENV, cases::ENV);
        let _ = std::fs::create_dir_all("/proc");
        unsafe {
            syscall(165, c"proc".as_ptr() as u64, c"/proc".as_ptr() as u64, c"proc".as_ptr() as u64, 0, 0);
            syscall(165, c"tmpfs".as_ptr() as u64, c"/tmp".as_ptr() as u64, c"tmpfs".as_ptr() as u64, 0, 0);
        }
        for (n, script) in file_cases::SCRIPTS.iter().enumerate() {
            empty(file_cases::DIR);
            let (code, stdout, stderr) = run_in(file_cases::DIR, "/bin/sh", &[b"sh", b"-c", script.as_bytes()]);
            let mut line = String::new();
            let _ = file_cases::line(n + 1, code, &stdout, &stderr, &mut line);
            println!("{line}");
        }
        empty(file_cases::DIR);
        let (_, measured, _) = run_at("/usr/bin/linux-check", &[b"linux-check", b"measure-files"], b"");
        println!("HELIX-LINUX: Linux {release}: {}", String::from_utf8_lossy(&measured).trim());
    }
    // Hito N10: Windows programs on Wine, as user 1000, in a session: the server kept up, the
    // warm-up, the cases, and the server stopped; and what it cost.
    if std::path::Path::new(windows_cases::WINE).exists() {
        let t0 = cycles();
        let server = wine_server("-p");
        let (warm, _, _, _) = as_helix(windows_cases::WINE, windows_cases::WARM_UP, b"");
        let session = cycles() - t0;
        let mut spent = Vec::new();
        for (n, args) in windows_cases::CASES.iter().enumerate() {
            let input: &[u8] = if n == 0 { windows_cases::INPUT } else { b"" };
            let (code, stdout, stderr, cycles) = as_helix(windows_cases::WINE, args, input);
            let mut line = String::new();
            let _ = windows_cases::line(n + 1, code, &stdout, &stderr, &mut line);
            println!("{line}");
            spent.push(cycles / 1_000_000);
        }
        wine_server("-k");
        println!(
            "HELIX-LINUX: Linux {release}: Wine: `wineserver -p` exit {server}, the warm-up exit {warm}; starting the session {} million cycles; each case {spent:?} million",
            session / 1_000_000
        );
    }
    // Mejora 9: the same manager and services as on Hélix (/etc/helix/services in the tree):
    // what the first connection to `eco`, which starts it, costs, and one with it running.
    if std::path::Path::new("/usr/bin/helix-launch").exists() {
        let _ = std::fs::remove_dir_all("/tmp/servicios");
        if let Ok(mut manager) = Command::new("/usr/bin/helix-launch").env_clear().env("PATH", "/bin").spawn() {
            for _ in 0..100 {
                let state = std::fs::read_to_string("/tmp/servicios/estado").unwrap_or_default();
                if state.lines().any(|l| l.starts_with("latido corre")) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let ask = |text: &[u8]| {
                let (_, out, _) =
                    run_at("/usr/bin/linux-check", &[b"linux-check", b"pide", b"/tmp/servicios/eco.sock", text], b"");
                String::from_utf8_lossy(&out).trim().to_string()
            };
            let (first, warm) = (ask(b"hola"), ask(b"otra"));
            unsafe { syscall(62, manager.id() as u64, 15, 0, 0, 0) }; // kill(SIGTERM)
            let ended = manager.wait().map(|s| s.code().unwrap_or(-1)).unwrap_or(-1);
            println!(
                "HELIX-LINUX: Linux {release}: helix-launch: the first connection to eco, which starts it: {first:?}; one with eco running: {warm:?}; the manager ended with {ended} after SIGTERM"
            );
        }
    }
    // Mejora 10: an open and close of /disk/dir/a.txt, as `abre` measures it on Hélix with
    // caja's profile and without: here without restrictions, and with Landlock (Linux's
    // sandbox) leaving linux-check reading only in /disk/dir.
    if std::path::Path::new("/usr/bin/linux-check").exists() {
        let abre: [&[u8]; 4] = [b"linux-check", b"abre", b"1000", b"/disk/dir/a.txt"];
        let (_, plain, _) = run_at("/usr/bin/linux-check", &abre, b"");
        let landlock: [&[u8]; 6] = [b"linux-check", b"landlock", b"/disk/dir", b"abre", b"1000", b"/disk/dir/a.txt"];
        let (_, locked, how) = run_at("/usr/bin/linux-check", &landlock, b"");
        println!(
            "HELIX-LINUX: Linux {release}: profiles: without restrictions, {}; with Landlock, {} ({})",
            String::from_utf8_lossy(&plain).trim(),
            String::from_utf8_lossy(&locked).trim().replace('\n', "; "),
            String::from_utf8_lossy(&how).trim()
        );
    }
    // Mejora 7: writing 1 MiB and keeping it with fsync, on ext4 over a virtio disk of its own
    // (/dev/vdb, made by kernel/run.sh with mkfs.ext4), as Hélix does on its writable disk.
    if std::path::Path::new("/usr/bin/linux-check").exists() {
        unsafe {
            syscall(165, c"devtmpfs".as_ptr() as u64, c"/dev".as_ptr() as u64, c"devtmpfs".as_ptr() as u64, 0, 0)
        };
        let _ = std::fs::create_dir_all("/keep");
        let mounted = std::path::Path::new("/dev/vdb").exists()
            && unsafe {
                syscall(165, c"/dev/vdb".as_ptr() as u64, c"/keep".as_ptr() as u64, c"ext4".as_ptr() as u64, 0, 0)
            } == 0;
        if mounted {
            let (_, out, _) = run_at("/usr/bin/linux-check", &[b"linux-check", b"commit", b"/keep", b"20"], b"");
            println!("HELIX-LINUX: Linux {release}: on ext4 (/dev/vdb): {}", String::from_utf8_lossy(&out).trim());
        } else {
            println!("HELIX-LINUX: Linux {release}: no ext4 disk at /dev/vdb, mejora 7 not measured");
        }
    }
    // reboot(LINUX_REBOOT_MAGIC1, LINUX_REBOOT_MAGIC2, LINUX_REBOOT_CMD_POWER_OFF)
    unsafe { syscall(169, 0xfee1_dead, 672_274_793, 0x4321_fedc, 0, 0) };
}
