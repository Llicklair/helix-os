//! /proc of the Linux personality (hito N13): Hélix has no /proc of its own (the file server
//! knows nothing of it), and the personality makes, when one is opened, the files of it the
//! desktop's programs read, from what the kernel knows, as Linux's proc(5) says them:
//!
//! - /proc: a folder of the processes that have not ended (and self, thread-self, meminfo,
//!   uptime);
//! - /proc/<pid> (and self): cmdline, comm, maps, stat, statm and status. glibc reads maps to
//!   find where the first thread's stack is (pthread_getattr_np), and JavaScriptCore asks it;
//!   WebKit reads statm for its memory; BusyBox's ps and pidof, and the shell server's list of
//!   processes, the rest;
//! - /proc/meminfo and /proc/uptime, and (ampliacion.md, S2) /proc/cpuinfo (cpuinfo.rs);
//! - and of /sys, the CPUs there are (/sys/devices/system/cpu/online and possible: those the
//!   kernel started, mejora 13), which glibc, GLib and WebKit read to know how many threads to
//!   start.
//!
//! - and /proc/helix (docs/ampliacion.md, A1): what Hélix's kernel knows, one thing a line,
//!   for a program or a person to read: its tasks, the law, the immune system, the profiles, the
//!   seal, the disk, the network and the system (procfs's `helix_file`).
//!
//! The links of N10 (/proc/self, /proc/<pid>/exe) are still linux.rs's (`proc_link`), and
//! anything else of /proc is still not there.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::linux::{self, Task, What};
use crate::memory;
use crate::processes;
use crate::sched;
use crate::task::STACK_TOP;

const ENOENT: i64 = 2;
const EACCES: i64 = 13;
const DT_DIR: u8 = 4;
const DT_REG: u8 = 8;
const DT_LNK: u8 = 10;

/// What a path of /proc names: the folder itself, a process's folder or one of its files (its
/// number, and the rest of the path), or a file at the top.
enum Place<'a> {
    Top,
    Process(u64, &'a [u8]),
    File(&'a [u8]),
    /// /proc/helix (empty) or one of its files (A1).
    Helix(&'a [u8]),
}

const PROCESS_FILES: [&[u8]; 6] = [b"cmdline", b"comm", b"maps", b"stat", b"statm", b"status"];
const TOP_FILES: [&[u8]; 3] = [b"meminfo", b"uptime", b"cpuinfo"];
const HELIX_FILES: [&[u8]; 8] = [b"tasks", b"law", b"immune", b"profiles", b"seal", b"disk", b"net", b"system"];
const CPUS: [&[u8]; 2] = [b"/sys/devices/system/cpu/online", b"/sys/devices/system/cpu/possible"];

fn place<'a>(p: &Task, path: &'a [u8]) -> Option<Place<'a>> {
    if path == b"/proc" {
        return Some(Place::Top);
    }
    if path == b"/proc/helix" {
        return Some(Place::Helix(b""));
    }
    if let Some(file) = path.strip_prefix(b"/proc/helix/") {
        return HELIX_FILES.contains(&file).then_some(Place::Helix(file));
    }
    let rest = path.strip_prefix(b"/proc/")?;
    let (first, more) = match rest.iter().position(|&c| c == b'/') {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, &rest[rest.len()..]),
    };
    if more.is_empty() && TOP_FILES.contains(&first) {
        return Some(Place::File(first));
    }
    let pid = if first == b"self" || first == b"thread-self" {
        p.pid
    } else {
        core::str::from_utf8(first).ok()?.parse().ok()?
    };
    // A process that is there: its first thread has not ended.
    if pid != p.pid && processes::threads(pid).is_empty() {
        return None;
    }
    Some(Place::Process(pid, more))
}

/// The task of process `pid`'s first thread (the running one's own, if it is it).
fn first_thread(p: &Task, pid: u64) -> Option<&Task> {
    if pid == p.pid {
        return Some(p);
    }
    sched::linux_of(pid).map(|t| &*t)
}

/// A thread's name, as /proc's comm says it: what prctl gave it, or its program's file name, 15
/// bytes of it at most (as Linux's TASK_COMM_LEN).
pub fn comm_of(t: &Task) -> Vec<u8> {
    if let Some(name) = &t.thread_name {
        return name.clone();
    }
    let exe = t.exe.as_slice();
    let base = exe.rsplit(|&c| c == b'/').next().unwrap_or(exe);
    base[..base.len().min(15)].to_vec()
}

/// Mejora 13, S4: the CPUs of `mask` as Linux's cpulist says them ("0-3", "0,2-3"), with its
/// new line: online and possible are both the CPUs the kernel started (it never takes one out
/// or puts one in).
fn cpu_list(mask: u64) -> Vec<u8> {
    use core::fmt::Write;
    let mut out = alloc::string::String::new();
    let mut i = 0;
    while i < 64 {
        if mask & 1 << i == 0 {
            i += 1;
            continue;
        }
        let first = i;
        while i + 1 < 64 && mask & 1 << (i + 1) != 0 {
            i += 1;
        }
        let comma = if out.is_empty() { "" } else { "," };
        let _ = if first == i { write!(out, "{comma}{first}") } else { write!(out, "{comma}{first}-{i}") };
        i += 1;
    }
    out.push('\n');
    out.into_bytes()
}

/// What `path` (absolute, made plain) is if it is the personality's: the file or folder, or an
/// error; none if it is not (a link of N10, or nothing: the file server says so).
pub fn open(p: &Task, path: &[u8], writes: bool) -> Option<Result<What, i64>> {
    // ampliacion.md, R1: /sys/class/net, /proc/net and /etc/resolv.conf (netif.rs).
    if let Some(made) = crate::netif::open(path, writes) {
        return Some(made);
    }
    // ampliacion.md, U2: /etc/passwd and /etc/group, with the data volume's accounts.
    if let Some(made) = crate::accounts::open(path, writes) {
        return Some(made);
    }
    if CPUS.contains(&path) {
        let made = cpu_list(crate::smp::online_mask());
        return Some(if writes {
            Err(-EACCES)
        } else {
            Ok(What::Made(core::cell::RefCell::new((made, 0)), path.to_vec()))
        });
    }
    let made = match place(p, path)? {
        Place::Top => {
            let mut entries: Vec<(Vec<u8>, u8)> =
                alloc::vec![(b".".to_vec(), DT_DIR), (b"..".to_vec(), DT_DIR), (b"self".to_vec(), DT_LNK)];
            entries.push((b"thread-self".to_vec(), DT_LNK));
            entries.push((b"helix".to_vec(), DT_DIR));
            entries.extend(TOP_FILES.iter().map(|f| (f.to_vec(), DT_REG)));
            entries.extend(processes::pids().into_iter().map(|pid| (format!("{pid}").into_bytes(), DT_DIR)));
            return Some(if writes { Err(-EACCES) } else { Ok(folder(entries)) });
        }
        Place::Process(_, b"") => {
            let mut entries: Vec<(Vec<u8>, u8)> = alloc::vec![(b".".to_vec(), DT_DIR), (b"..".to_vec(), DT_DIR)];
            entries.push((b"exe".to_vec(), DT_LNK));
            entries.extend(PROCESS_FILES.iter().map(|f| (f.to_vec(), DT_REG)));
            return Some(if writes { Err(-EACCES) } else { Ok(folder(entries)) });
        }
        Place::Process(pid, file) if PROCESS_FILES.contains(&file) => {
            let Some(t) = first_thread(p, pid) else { return Some(Err(-ENOENT)) };
            process_file(t, pid, file)
        }
        Place::Process(..) => return None,
        Place::Helix(b"") => {
            let mut entries: Vec<(Vec<u8>, u8)> = alloc::vec![(b".".to_vec(), DT_DIR), (b"..".to_vec(), DT_DIR)];
            entries.extend(HELIX_FILES.iter().map(|f| (f.to_vec(), DT_REG)));
            return Some(if writes { Err(-EACCES) } else { Ok(folder(entries)) });
        }
        Place::Helix(file) => helix_file(file),
        Place::File(b"meminfo") => meminfo(),
        Place::File(b"cpuinfo") => crate::cpuinfo::text(),
        Place::File(_) => uptime(),
    };
    Some(if writes { Err(-EACCES) } else { Ok(What::Made(core::cell::RefCell::new((made, 0)), path.to_vec())) })
}

/// The mode stat says of `path`, if it is the personality's.
pub fn mode(p: &Task, path: &[u8]) -> Option<u32> {
    if let Some(mode) = crate::netif::mode(path) {
        return Some(mode);
    }
    if let Some(mode) = crate::accounts::mode(path) {
        return Some(mode);
    }
    if CPUS.contains(&path) {
        return Some(0o100444);
    }
    match place(p, path)? {
        Place::Top | Place::Process(_, b"") | Place::Helix(b"") => Some(0o040555),
        Place::Helix(_) => Some(0o100444),
        Place::Process(_, file) if PROCESS_FILES.contains(&file) => Some(0o100444),
        Place::Process(..) => None,
        Place::File(_) => Some(0o100444),
    }
}

fn folder(entries: Vec<(Vec<u8>, u8)>) -> What {
    What::MadeFolder(core::cell::RefCell::new((entries, 0)))
}

fn process_file(t: &Task, pid: u64, file: &[u8]) -> Vec<u8> {
    let threads = processes::threads(pid).len().max(1);
    let map = t.memory_map();
    let pages: u64 = map.iter().map(|&(s, e, _)| (e - s) / memory::PAGE).sum();
    // What is in memory, as proc(5) says: resident pages, and of them those of a file or shared
    // (not the process's own). WebKit's memory footprint is resident minus shared, and it ends
    // a web process whose footprint passes its kill threshold: with every reserved page counted
    // as resident (JavaScriptCore reserves tens of GiB it never touches), it ended every one.
    let (resident, shared) = memory::resident_in(t.root, 0, memory::USER_END);
    // Code: what is executable; data: what is writable and not of a file, and the stack.
    let text: u64 = map.iter().filter(|&&(_, _, prot)| prot & 4 != 0).map(|&(s, e, _)| (e - s) / memory::PAGE).sum();
    let data: u64 = map.iter().filter(|&&(_, _, prot)| prot & 6 == 2).map(|&(s, e, _)| (e - s) / memory::PAGE).sum();
    let ppid = if t.parent == processes::ORPHAN { 1 } else { t.parent };
    let comm = String::from_utf8_lossy(&comm_of(t)).into_owned();
    // Hito N15: a process the immune system froze is stopped, as Linux says of a stopped one.
    let frozen = processes::threads(pid).iter().any(|&id| crate::sched::frozen(id));
    // G1: and so is one a signal stopped.
    let stopped = frozen || t.stop.stopped.is_some();
    let (state, state_long) = if stopped { ('T', "T (stopped)") } else { ('R', "R (running)") };
    let (pgid, sid) = (t.pgid, t.sid);
    match file {
        b"cmdline" => t.cmdline.clone(),
        b"comm" => format!("{comm}\n").into_bytes(),
        b"maps" => {
            let mut out = String::new();
            for &(s, e, prot) in &map {
                let r = if prot & 1 != 0 { 'r' } else { '-' };
                let w = if prot & 2 != 0 { 'w' } else { '-' };
                let x = if prot & 4 != 0 { 'x' } else { '-' };
                let name = if e == STACK_TOP { "[stack]" } else if prot & linux::BREAK != 0 { "[heap]" } else { "" };
                out += &format!("{s:012x}-{e:012x} {r}{w}{x}p 00000000 00:00 0 {name}\n");
            }
            out.into_bytes()
        }
        b"statm" => format!("{pages} {resident} {shared} {text} 0 {data} 0\n").into_bytes(),
        b"stat" => format!(
            "{pid} ({comm}) {state} {ppid} {pgid} {sid} 0 -1 4194560 0 0 0 0 {} {} {} {} 20 0 {threads} 0 0 {} {resident} 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
            // C2: utime, stime, cutime and cstime, in clock ticks.
            linux::user_hz(t.cpu.user),
            linux::user_hz(t.cpu.system),
            linux::user_hz(t.cpu.children_user),
            linux::user_hz(t.cpu.children_system),
            pages * memory::PAGE
        )
        .into_bytes(),
        _ => format!(
            "Name:\t{comm}\nUmask:\t{:04o}\nState:\t{state_long}\nTgid:\t{pid}\nNgid:\t0\nPid:\t{pid}\nPPid:\t{ppid}\nTracerPid:\t0\nUid:\t{}\t{}\t{}\t{}\nGid:\t{}\t{}\t{}\t{}\nFDSize:\t64\nGroups:\t{groups}\nVmSize:\t{} kB\nVmRSS:\t{} kB\nThreads:\t{threads}\n",
            t.umask,
            t.creds.uid,
            t.creds.euid,
            t.creds.suid,
            t.creds.fsuid,
            t.creds.gid,
            t.creds.egid,
            t.creds.sgid,
            t.creds.fsgid,
            pages * 4,
            resident * 4,
            groups = t.creds.groups().iter().map(|g| format!("{g} ")).collect::<String>()
        )
        .into_bytes(),
    }
}

/// A file of /proc/helix (A1): a line a thing, its words parted by spaces; a list's lines first
/// say, after a `#`, what each word is.
fn helix_file(file: &[u8]) -> Vec<u8> {
    use crate::sched::Personality;
    let personality = |p: Personality| match p {
        Personality::Helix => "helix",
        Personality::Linux => "linux",
    };
    let yes = |b: bool| if b { "yes" } else { "no" };
    let path = |p: &[u8]| String::from_utf8_lossy(p).into_owned();
    let mut out = String::new();
    match file {
        b"tasks" => {
            out += "# id name personality kind state syscalls\n";
            for t in sched::tasks() {
                let kind = if t.user { "user" } else { "kernel" };
                let state = match (t.ended, t.frozen, t.limited) {
                    (true, ..) => "ended",
                    (_, true, _) => "frozen",
                    (_, _, true) => "limited",
                    _ => "running",
                };
                out += &format!("{} {} {} {kind} {state} {}\n", t.id, t.name, personality(t.personality), t.syscalls);
            }
        }
        b"law" => {
            out += &format!("blocks {}\n", crate::immune::LAW_BLOCKS.load(core::sync::atomic::Ordering::Relaxed));
            for rule in crate::immune::law_rules() {
                out += &format!("rule {rule}\n");
            }
        }
        b"immune" => {
            out += &format!("linux {}\n", crate::immune::mode_name(Personality::Linux));
            out += &format!("helix {}\n", crate::immune::mode_name(Personality::Helix));
            // N14.3: the first boot's learning, and the seconds of it left; the calls kept so far.
            let learning = crate::learning::state();
            out += &format!("learn {} {}\n", crate::learning::name(learning), crate::learning::left());
            for (name, p) in [("linux", Personality::Linux), ("helix", Personality::Helix)] {
                if let Some((calls, full)) = crate::immune::learning_kept(p) {
                    out += &format!("kept {name} {calls}{}\n", if full { " full" } else { "" });
                }
            }
            // N14.6: the last escalations and blocks, in the kernel's words.
            out += "# said seq ms id what program text\n";
            for d in crate::immune::said() {
                out += &format!("said {} {} {} {} {} {}\n", d.seq, d.ms, d.id, d.what, d.program, d.text);
            }
            out += "# level id name level\n";
            for (id, level) in crate::immune::levels() {
                let name = sched::name_of(id).unwrap_or("-");
                out += &format!("level {id} {name} {level:?}\n");
            }
        }
        b"profiles" => {
            out += &format!("denied {}\n", crate::profiles::DENIED.load(core::sync::atomic::Ordering::Relaxed));
            for program in crate::profiles::programs() {
                out += &format!("profile {}\n", path(&program));
            }
        }
        b"seal" => {
            out += &format!("sealed {}\n", yes(crate::seal::sealed()));
            if let Some(seal) = crate::seal::SEAL {
                let hex: String = seal.iter().map(|b| format!("{b:02x}")).collect();
                out += &format!("seal {hex}\n");
            }
            out += &format!("refused {}\n", crate::seal::REFUSED.load(core::sync::atomic::Ordering::Relaxed));
            for broken in crate::seal::broken_paths() {
                out += &format!("broken {}\n", path(&broken));
            }
        }
        b"disk" => {
            let (restarts, _) = crate::storage::restarts();
            out += &format!("started {}\n", yes(crate::storage::started()));
            out += &format!("driver {}\n", crate::storage::driver_name().unwrap_or("-"));
            out += &format!("bytes {}\n", crate::storage::disk_bytes());
            out += &format!("restarts {restarts}\n");
            // ampliacion.md, S2: each volume's blocks and free ones, as statfs says them.
            out += &crate::space::lines();
        }
        b"net" => {
            out += &format!("started {}\n", yes(crate::net::started()));
            out += &format!("driver {}\n", crate::net::driver_name().unwrap_or("-"));
            // ampliacion.md, R1: whether it is on, and the cable, as the stack last said.
            if let Some(s) = crate::net::state() {
                out += &format!("on {}\ncable {}\n", yes(s.on), if s.link { "in" } else { "out" });
            }
            if crate::net::started() {
                out += &format!("restarts {}\n", crate::net::restarts().0);
            }
            if let Some((address, mask, gateway, dns, lease)) = crate::net::last_config() {
                let ip = |a: [u8; 4]| format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3]);
                out += &format!(
                    "address {}\nmask {}\ngateway {}\ndns {}\nlease {lease}\n",
                    ip(address),
                    ip(mask),
                    ip(gateway),
                    ip(dns)
                );
            }
        }
        _ => {
            let (free, total) = memory::frame_counts();
            let ns = crate::trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) * linux::NS_PER_TICK;
            let (manager, starts) = crate::system::manager();
            out += &format!("kernel Hélix {}\n", env!("CARGO_PKG_VERSION"));
            out += &format!("uptime_ms {}\n", ns / 1_000_000);
            out += &format!("memory_kib {} {}\n", free as u64 * 4, total as u64 * 4);
            out += &format!("tasks {}\n", sched::tasks().len());
            out += &format!("manager {manager}\nmanager_starts {starts}\n");
            // ampliacion.md, S2: whether the network may put the clock in time, and when it did.
            out += &crate::clock::lines();
        }
    }
    out.into_bytes()
}

fn meminfo() -> Vec<u8> {
    let (free, total) = memory::frame_counts();
    let (free, total) = (free as u64 * 4, total as u64 * 4);
    format!(
        "MemTotal:       {total:8} kB\nMemFree:        {free:8} kB\nMemAvailable:   {free:8} kB\nBuffers:               0 kB\nCached:                0 kB\nSwapCached:            0 kB\nSwapTotal:             0 kB\nSwapFree:              0 kB\n"
    )
    .into_bytes()
}

fn uptime() -> Vec<u8> {
    let ns = crate::trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) * linux::NS_PER_TICK;
    format!("{}.{:02} 0.00\n", ns / 1_000_000_000, ns % 1_000_000_000 / 10_000_000).into_bytes()
}

/// getdents64 of a folder of /proc: as many entries as fit in `room` bytes at `at`, from the
/// next not read yet, as linux_dirent64s; how many bytes (0 at the end).
pub fn entries(made: &core::cell::RefCell<(Vec<(Vec<u8>, u8)>, usize)>, at: u64, room: u64) -> i64 {
    let (entries, next) = &mut *made.borrow_mut();
    let mut out: Vec<u8> = Vec::new();
    while *next < entries.len() {
        let (name, kind) = &entries[*next];
        let len = (19 + name.len() + 1).div_ceil(8) * 8;
        if out.len() + len > room as usize {
            break;
        }
        let start = out.len();
        out.extend_from_slice(&(0x9000 + *next as u64).to_le_bytes()); // d_ino
        out.extend_from_slice(&(*next as u64 + 1).to_le_bytes()); // d_off
        out.extend_from_slice(&(len as u16).to_le_bytes()); // d_reclen
        out.push(*kind); // d_type
        out.extend_from_slice(name);
        out.resize(start + len, 0);
        *next += 1;
    }
    if out.is_empty() && *next < entries.len() {
        return -22; // EINVAL: not even one fits
    }
    if crate::syscall::copy_to_user(at, &out) { out.len() as i64 } else { -14 }
}
