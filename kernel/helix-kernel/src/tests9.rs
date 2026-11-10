//! The boot test of hito N9 (docs/nucleo.md): what Wine asks of Linux. BusyBox's sh, from the
//! disk (/bin/sh), runs the cases of file-cases.rs in /tmp, which the file server's writable
//! layer holds, and linux-check its modes of N9; each case writes one line that kernel/run.sh
//! compares with Linux. Then what may not be done, the health of writing, and what it costs.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::sched::{self, Ending, Personality};
use crate::storage::protocol::{LAYER_INODES, Request, op};
use crate::tests::Report;
use crate::{heap, immune, linux, memory, processes, storage, task};

mod cases {
    include!("../../file-cases.rs");
}

/// How a program ended and what it wrote, as in tests8.rs.
struct Ran {
    ending: Option<Ending>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Ran {
    fn code(&self) -> u64 {
        match self.ending {
            Some(Ending::Exited(code)) => code,
            Some(Ending::Signaled(sig)) => 256 + sig as u64,
            Some(Ending::Stopped { vector, .. }) => 256 + vector,
            Some(Ending::Ended) => 300,
            None => 999,
        }
    }

    fn out(&self) -> &str {
        core::str::from_utf8(&self.stdout).unwrap_or("?").trim_end()
    }
}

/// The program at `path` on the disk, with `argv`, N4's environment and no input, in `dir`;
/// how it ended.
fn run_in(dir: &str, path: &[u8], argv: &[&[u8]]) -> Ran {
    let id = match task::spawn_from_disk_in(dir.as_bytes(), path, argv, cases::ENV, Vec::new()) {
        Ok(id) => id,
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `{}`: {why}", core::str::from_utf8(path).unwrap_or("?"));
            return Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() };
        }
    };
    match sched::wait_full(id) {
        Some((ending, Some(p))) => Ran { ending: Some(ending), stdout: p.stdout, stderr: p.stderr },
        Some((ending, None)) => Ran { ending: Some(ending), stdout: Vec::new(), stderr: Vec::new() },
        None => Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() },
    }
}

fn sh(dir: &str, script: &str) -> Ran {
    run_in(dir, b"/bin/sh", &[b"sh", b"-c", script.as_bytes()])
}

fn check(argv: &[&[u8]]) -> Ran {
    run_in("/", b"/usr/bin/linux-check", argv)
}

/// /tmp, emptied, as each case starts.
fn empty_tmp() {
    sh("/", "rm -rf /tmp/* /tmp/.[!.]*");
}

/// Case `n` of file-cases.rs, in an empty /tmp; with `tell`, its line on the serial port.
fn case(n: usize, tell: bool) -> Ran {
    empty_tmp();
    let ran = sh(cases::DIR, cases::SCRIPTS[n - 1]);
    if tell {
        let mut line = String::new();
        let _ = cases::line(n, ran.code(), &ran.stdout, &ran.stderr, &mut line);
        kprintln!("{line}");
    }
    ran
}

fn request(op: u8, handle: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position: 0, length, path: 0, confined: 0, cred: 0 }
}

/// What the server's writable layer holds: its pages, nodes, open handles, names and
/// whiteouts.
pub fn layer() -> [u64; 5] {
    let mut values = [0u64; 5];
    if let Ok((n, slot)) = storage::call(request(op::STATS, 0, 0), None) {
        let mut data = [0u8; 40];
        storage::data(slot, 0, &mut data);
        storage::free(slot);
        if n == 40 {
            for (i, v) in values.iter_mut().enumerate() {
                *v = u64::from_le_bytes(data[i * 8..i * 8 + 8].try_into().unwrap());
            }
        }
    }
    values
}

/// The file at `path`, as the kernel reads it from the server itself: its inode, and its
/// bytes.
fn from_server(path: &[u8]) -> Option<(u64, Vec<u8>)> {
    let (handle, slot) = storage::call(request(op::OPEN, 0, 0), Some(path)).ok()?;
    let attributes = storage::attributes(slot);
    storage::free(slot);
    if handle < 0 {
        return None;
    }
    let (n, slot) = storage::call(Request { position: 0, ..request(op::READ_AT, handle as u64, 4096) }, None).ok()?;
    let mut bytes = alloc::vec![0u8; n.max(0) as usize];
    storage::data(slot, 0, &mut bytes);
    storage::free(slot);
    if let Ok((_, slot)) = storage::call(request(op::CLOSE, handle as u64, 0), None) {
        storage::free(slot);
    }
    Some((attributes.inode, bytes))
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

pub fn run(r: &mut Report) {
    if !storage::started() {
        for n in 1..=5 {
            r.check("N9", n, "what Wine asks of Linux", false, format_args!("the disk did not start (N5)"));
        }
        return;
    }
    immune::stop(Personality::Linux);

    // --- N9.1: the cases.
    let vforks = processes::VFORKS.load(Ordering::Relaxed);
    let ran: Vec<Ran> = (1..=cases::SCRIPTS.len()).map(|n| case(n, true)).collect();
    let vforks = processes::VFORKS.load(Ordering::Relaxed) - vforks;
    let exited = ran.iter().filter(|r| matches!(r.ending, Some(Ending::Exited(_)))).count();
    r.check("N9", 1, "the same as Linux", exited == cases::SCRIPTS.len() && vforks > 0, format_args!(
        "{exited} of {} cases of `sh -c` ran and exited, each in an empty /tmp; their lines (HELIX-FILES 1-{}) are compared byte for byte with Linux 6.8, with the same tree as its root and /tmp a tmpfs, by kernel/run.sh; clone with CLONE_VM | CLONE_VFORK, {vforks} times (posix_spawn, case 12)",
        cases::SCRIPTS.len(), cases::SCRIPTS.len()));

    // --- N9.2: what is written, the file server keeps; and /proc/self/exe.
    empty_tmp();
    let before = layer();
    let wrote = sh("/", "echo hola > /tmp/fuera");
    let after = layer();
    let kept = from_server(b"/tmp/fuera");
    let (inode, bytes) = kept.clone().unwrap_or((0, Vec::new()));
    let outside = wrote.code() == 0 && inode >= LAYER_INODES && bytes == b"hola\n" && after[1] == before[1] + 1;
    let exe = check(&[b"linux-check", b"procexe"]);
    let exe_ok = exe.code() == 0 && exe.out() == "procexe: /usr/bin/linux-check";
    empty_tmp();
    r.check("N9", 2, "files outside the kernel", outside && exe_ok, format_args!(
        "`echo hola > /tmp/fuera`: the file server keeps it in its writable layer, in ring 3: inode {inode:#x} (the layer's start at 2^32), read back by the kernel from the server {:?} ({}); the layer's nodes {} -> {}, pages {} -> {}; no file code in ring 0 (N1.6, kernel/run.sh); `linux-check procexe`: {} ({})",
        String::from_utf8_lossy(&bytes), ok(outside), before[1], after[1], before[0], after[0], exe.out(), ok(exe_ok)));

    // --- N9.3: no extra rights. (a) The law, on writing.
    let rule = "sh cannot write /tmp/secreto";
    immune::set_law(rule).expect("the law parses");
    let blocks_before = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let law = sh("/tmp", "echo x > /tmp/secreto; echo $?; echo y > /tmp/otro; cat /tmp/otro");
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks_before;
    immune::set_law("").expect("an empty law parses");
    let denied = String::from_utf8_lossy(&law.stderr).contains("Permission denied");
    let law_ok = law.code() == 0 && law.out() == "1\ny" && denied && blocks >= 1;
    empty_tmp();
    // (b) W^X as in N4.
    let wx = check(&[b"linux-check", b"wx"]);
    // (c) With leave to alternate: never writable and executable at once, and 3 changes.
    let (flips, both) = (linux::ALTERNATIONS.load(Ordering::Relaxed), linux::BOTH_AT_ONCE.load(Ordering::Relaxed));
    let flip = run_in("/", b"/usr/bin/linux-check-wx", &[b"linux-check-wx", b"wxflip"]);
    let flips = linux::ALTERNATIONS.load(Ordering::Relaxed) - flips;
    let both = linux::BOTH_AT_ONCE.load(Ordering::Relaxed) - both;
    let flip_ok = flip.code() == 0 && flips == 3 && both == 0;
    // (d) The same, without leave.
    let refused = check(&[b"linux-check", b"wxflip"]);
    let refused_ok = refused.code() == 2 && refused.out() == "wxflip: mmap writable and executable: EACCES";
    r.check("N9", 3, "no extra rights", law_ok && wx.code() == 0 && flip_ok && refused_ok, format_args!(
        "(a) with \"{rule}\": {:?} out, {:?} said, {blocks} block(s) told ({}); (b) `linux-check wx`: exit {} ({}); (c) `linux-check-wx wxflip`: {:?}, exit {}; the kernel changed the page {flips} times, and after {both} of them it was writable and executable at once ({}); (d) `linux-check wxflip`: {:?}, exit {} ({})",
        law.out(), String::from_utf8_lossy(&law.stderr).trim_end(), ok(law_ok), wx.code(), ok(wx.code() == 0),
        flip.out(), flip.code(), ok(flip_ok), refused.out(), refused.code(), ok(refused_ok)));

    // --- N9.4 health: 1000 times a file of 64 KiB in /tmp, made, written, read and removed.
    // What the programs said is kept on the stack, so that the heap is measured without it.
    empty_tmp();
    let warm = check(&[b"linux-check", b"churn", b"10"]).code();
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let layer_before = layer();
    let (churned, said) = {
        let churn = check(&[b"linux-check", b"churn", b"1000"]);
        let mut said = [0u8; 128];
        let n = churn.stdout.len().min(said.len());
        said[..n].copy_from_slice(&churn.stdout[..n]);
        (churn.code(), said)
    };
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let layer_after = layer();
    let (running, unreaped) = sched::linux_tasks();
    let said = core::str::from_utf8(&said).unwrap_or("?").trim_end_matches('\0').trim_end();
    let health = warm == 0
        && churned == 0
        && frames_after == frames_before
        && heap_after == heap_before
        && layer_after == layer_before
        && running + unreaped == 0;
    r.check("N9", 4, "health", health, format_args!(
        "`linux-check churn 1000`: {said}; free frames {frames_before} -> {frames_after} (the file server's memory among them), free heap {heap_before} -> {heap_after} bytes; the server's layer (pages, nodes, handles, names, whiteouts) {layer_before:?} -> {layer_after:?}; Linux tasks left: {running} running, {unreaped} not reaped"));

    // --- N9.5 measured.
    let measured = check(&[b"linux-check", b"measure-files"]);
    empty_tmp();
    r.check(
        "N9",
        5,
        "measured",
        measured.code() == 0,
        format_args!(
            "`linux-check measure-files`: {}; Linux's side by kernel/run.sh, this emulated machine",
            measured.out()
        ),
    );
}
