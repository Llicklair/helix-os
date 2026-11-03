//! The boot test of mejora 7 (docs/helixfs.md): what is written is kept on the disk.
//!
//! A boot with `m7.boot` among its boot files is one of a chain of three of the same disk,
//! m7.img, in helixfs version 2 (kernel/m7.sh): it tests only this. BusyBox's sh from that
//! disk writes, and keeps with sync (or linux-check with fsync), the scripts of
//! keep-cases.rs; a cold read of the disk (CHECK) checks every SHA-256 from the superblock
//! down after each. Boot 1 also cuts a commit after each of its requests to the driver, in
//! turn, and measures; boot 2 ends with a power cut in the middle of a commit. Each boot
//! says what it found and what it kept, and kernel/m7.sh compares one boot with the next,
//! and both with what the host reads in the image.
//!
//! In a normal boot (N1 to N9, the read-only disk), `readonly` checks that writing is still
//! as in N9 (criterion C4).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::arch::{EXIT_FAIL, EXIT_PASS};
use crate::sched::{self, Ending, Personality};
use crate::storage::protocol::{Check, DiskInfo, LAYER_INODES, Request, SLOT_DATA, error, op};
use crate::tests::{Report, wait_ticks};
use crate::{files, heap, immune, memory, storage, task};

mod cases {
    include!("../../keep-cases.rs");
}

/// How a program ended and what it wrote, as in tests9.rs (mejora 8's test uses it too).
pub(crate) struct Ran {
    ending: Option<Ending>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Ran {
    pub fn code(&self) -> u64 {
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

fn exec(path: &[u8], argv: &[&[u8]]) -> Ran {
    let id = match task::spawn_from_disk_in(b"/", path, argv, cases::ENV, Vec::new()) {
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

pub(crate) fn sh(script: &str) -> Ran {
    exec(b"/bin/sh", &[b"sh", b"-c", script.as_bytes()])
}

fn check(argv: &[&[u8]]) -> Ran {
    exec(b"/usr/bin/linux-check", argv)
}

/// Asks the file server from this kernel thread: its result, and the first `room` bytes of
/// its slot's data.
pub(crate) fn ask(op: u8, room: usize) -> (i64, Vec<u8>) {
    let request = Request { op, slot: 0, tag: 0, handle: 0, position: 0, length: 0, path: 0, confined: 0 };
    match storage::call(request, None) {
        Ok((n, slot)) => {
            let mut data = vec![0u8; room];
            storage::data(slot, 0, &mut data);
            storage::free(slot);
            (n, data)
        }
        Err(_) => (error::IO, Vec::new()),
    }
}

pub(crate) fn disk_info() -> DiskInfo {
    let (n, data) = ask(op::DISK, DiskInfo::SIZE);
    if n == DiskInfo::SIZE as i64 { DiskInfo::decode(&data) } else { DiskInfo::default() }
}

/// What a fresh mount would find, read cold from the disk.
pub(crate) fn cold() -> Check {
    let (n, data) = ask(op::CHECK, Check::SIZE);
    if n == Check::SIZE as i64 { Check::decode(&data) } else { Check::default() }
}

pub(crate) fn sync() -> i64 {
    ask(op::SYNC, 0).0
}

/// What the server's writable layer holds (STATS, as in N9.4).
fn layer() -> [u64; 5] {
    let (n, data) = ask(op::STATS, 40);
    let mut values = [0u64; 5];
    if n == 40 {
        for (i, v) in values.iter_mut().enumerate() {
            *v = u64::from_le_bytes(data[i * 8..i * 8 + 8].try_into().unwrap());
        }
    }
    values
}

pub(crate) fn hex(digest: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub(crate) fn text(bytes: &[u8]) -> &str {
    core::str::from_utf8(bytes).unwrap_or("?").trim_end()
}

pub(crate) fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

/// The cold read is good, and is what the server has mounted.
fn as_mounted(c: &Check) -> bool {
    let live = disk_info();
    c.good == 1 && c.generation == live.generation && c.table_sha256 == live.table_sha256
}

pub(crate) fn told(c: &Check) -> String {
    let mut s = String::new();
    let _ = write!(
        s,
        "generation {} (superblock {}), {} files, {} folders, {} links, {} free blocks, table {}: {}",
        c.generation,
        c.slot,
        c.files,
        c.folders,
        c.links,
        c.free_blocks,
        &hex(&c.table_sha256)[..16],
        if c.good == 1 { "all good" } else { "NOT good" }
    );
    s
}

/// The number in `m7.boot`, if this boot is one of mejora 7's chain.
pub fn chain_boot() -> Option<u64> {
    let (bytes, _) = files::get("m7.boot")?;
    text(bytes).trim().parse().ok()
}

/// LOOK, its lines on the serial port as `HELIX-KEEP <when> ...`; whether it ran well.
pub(crate) fn look(when: &str) -> bool {
    let ran = sh(cases::LOOK);
    for l in ran.stdout.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        let mut line = String::new();
        let _ = cases::look_line(when, l, &mut line);
        kprintln!("{line}");
    }
    ran.code() == 0 && ran.stderr.is_empty() && !ran.stdout.is_empty()
}

/// What the disk is as mounted, on the serial port (kernel/m7.sh compares it).
fn say_disk(what: &str) {
    let d = disk_info();
    kprintln!("HELIX-KERNEL: M7: {what}: generation {}, table SHA-256 {}", d.generation, hex(&d.table_sha256));
}

/// The writes of this boot, one line each; after each, the cold read is checked. (ran and
/// exited 0, cold reads good and as mounted)
fn writes(boot: u64) -> (usize, usize, usize) {
    let (mut exited, mut colds) = (0, 0);
    let range = cases::writes_of(boot);
    let count = range.len();
    for i in range {
        let ran = sh(cases::WRITES[i]);
        let mut line = String::new();
        let _ = cases::line(i + 1, ran.code(), &ran.stdout, &ran.stderr, &mut line);
        kprintln!("{line}");
        exited += (ran.code() == 0) as usize;
        let c = cold();
        kprintln!("HELIX-KERNEL: M7: after write {}: the cold read: {}", i + 1, told(&c));
        colds += as_mounted(&c) as usize;
    }
    (count, exited, colds)
}

/// The start of every boot of the chain: the disk the driver reads is the host's, and VERIFY
/// says of each file what the host says. (image ok, files ok, what was said)
fn start(r: &mut Report) -> Option<(bool, bool, String)> {
    let host_image =
        files::get("m7.sha256").map(|(b, _)| String::from(text(b).split_whitespace().next().unwrap_or("")));
    let manifest = files::get("m7.manifest").map(|(b, _)| String::from(text(b)));
    let (Some(host_image), Some(manifest)) = (host_image, manifest) else {
        r.check("M7", 1, "kept across boots", false, format_args!("m7.sha256 and m7.manifest have to be boot files"));
        return None;
    };
    immune::stop(Personality::Linux);
    if let Err(why) = storage::start() {
        r.check("M7", 1, "kept across boots", false, format_args!("the disk did not start: {why}"));
        return None;
    }
    let mut report = None;
    for _ in 0..12_000 {
        report = storage::report();
        if report.is_some() {
            break;
        }
        wait_ticks(10);
    }
    let Some(report) = report else {
        r.check("M7", 1, "kept across boots", false, format_args!("the driver's self-test never reported"));
        return None;
    };
    let image = hex(&report.sha256);
    let image_ok = image == host_image;
    // VERIFY, against the host's manifest, as N5.2.
    let (n, data) = ask(op::VERIFY, SLOT_DATA);
    let lines = String::from_utf8_lossy(&data[..n.max(0) as usize]).into_owned();
    let (mut wanted, mut matched) = (0, 0);
    for entry in manifest.lines() {
        let mut parts = entry.split_whitespace();
        let (Some(sha), Some(path)) = (parts.next(), parts.next()) else { continue };
        wanted += 1;
        let path = path.trim_start_matches('.');
        if lines.lines().any(|l| l == alloc::format!("{sha} {path} ok")) {
            matched += 1;
        }
    }
    let files_ok = n > 0 && wanted > 0 && matched == wanted && lines.lines().count() == wanted;
    let d = disk_info();
    let mut said = String::new();
    let _ = write!(
        said,
        "the driver read the whole image, {} bytes, SHA-256 {}, the host's {} ({}); helixfs version {}, {}, generation {}; VERIFY: {matched} of {wanted} files with the SHA-256 the host computed ({})",
        report.bytes,
        &image[..16],
        &host_image[..16.min(host_image.len())],
        ok(image_ok),
        d.version,
        if d.writable == 1 { "writable" } else { "NOT writable" },
        d.generation,
        ok(files_ok)
    );
    say_disk("found");
    Some((image_ok && d.version == 2 && d.writable == 1, files_ok, said))
}

pub fn run(r: &mut Report, boot: u64) {
    kprintln!("HELIX-KERNEL: M7: boot {boot} of the chain of one disk (mejora 7)");
    let Some((image_ok, files_ok, said)) = start(r) else { return };
    let looked = boot == 1 || look("start");
    let (count, exited, colds) = writes(boot);
    let mut c2 = files_ok && colds == count;
    let mut c2_said = String::new();
    let _ = write!(c2_said, "{said}; after each of the {count} writes, the cold read good and as mounted: {colds}");
    if boot == 1 {
        let (cut_ok, cut_said, cut_colds) = cut_in_boot();
        c2 &= cut_colds;
        r.check(
            "M7",
            3,
            "a cut commit leaves the old disk or the new, never a mix",
            cut_ok,
            format_args!("{cut_said}"),
        );
        measure(r);
        let health_cold = health(r);
        c2 &= health_cold;
        let _ =
            write!(c2_said, "; after each cut and after the 200 commits of C5, too ({})", ok(cut_colds && health_cold));
    }
    let looked_end = look("end");
    let c = cold();
    let last = as_mounted(&c);
    c2 &= last;
    say_disk("kept");
    r.check("M7", 1, "kept across boots", image_ok && exited == count && looked && looked_end, format_args!(
        "{said}; {exited} of {count} writes ran and exited 0; LOOK said what it sees at the start{} and at the end (HELIX-KEEP lines, compared with the boot before and after by kernel/m7.sh)",
        if boot == 1 { " (not in the first boot)" } else { "" }));
    r.check("M7", 2, "the Merkle tree, whole", c2, format_args!("{c2_said}; at the end: {} ({})", told(&c), ok(last)));
    if boot == 2 {
        cut_for_real(r);
    }
}

/// C3 (a): the commit of the change X cut after its request j to the driver, for j = 1, 2,
/// ... until one is not cut. After each cut, the cold read is the disk before or after X,
/// whole. (all as they should be, what was said, every cold read good)
fn cut_in_boot() -> (bool, String, bool) {
    let x = sh(cases::CUT_IN_BOOT);
    let before = cold();
    let mut outcomes: Vec<(u64, i64, Check, bool)> = Vec::new();
    let mut j = 1;
    loop {
        let (restarts, _) = storage::restarts();
        storage::fail_after(j);
        // A cut one is answered once the server has seen the driver start again (its READY),
        // so the keeper has counted it by then.
        let result = sync();
        let cut = storage::restarts().0 > restarts;
        if !cut {
            storage::fail_after(0); // the count goes back: nothing else is to be cut
        }
        let c = cold();
        kprintln!(
            "HELIX-KERNEL: M7: cut after request {j}: {}; SYNC gave {result}; the cold read: {}",
            if cut { "the driver stopped" } else { "not cut, the commit was done" },
            told(&c)
        );
        outcomes.push((j, result, c, cut));
        if !cut || j >= 200 {
            break;
        }
        j += 1;
    }
    let after = outcomes.last().map(|o| o.2).unwrap_or_default();
    let changed = after.table_sha256 != before.table_sha256 && after.generation == before.generation + 1;
    let (mut old, mut new, mut mixed) = (0, 0, 0);
    for (_, _, c, _) in &outcomes {
        let is_old = c.generation == before.generation && c.table_sha256 == before.table_sha256;
        let is_new = c.generation == after.generation && c.table_sha256 == after.table_sha256;
        match (c.good == 1, is_old, is_new) {
            (true, true, _) => old += 1,
            (true, _, true) => new += 1,
            _ => mixed += 1,
        }
    }
    let cuts = outcomes.iter().filter(|o| o.3).count();
    let all_good = outcomes.iter().all(|o| o.2.good == 1);
    let fine = x.code() == 0 && before.good == 1 && changed && mixed == 0 && cuts >= 1 && as_mounted(&after);
    let mut said = String::new();
    let _ = write!(
        said,
        "the change X (exit {}) kept with a commit cut after its request j, for j = 1 to {cuts}, then not cut (request {j}): the cold read gave the disk before X {old} times, the disk after X {new} times, and anything else {mixed} times; before: {}; after: {}; the server went on serving, and the commit not cut kept X ({})",
        x.code(),
        told(&before),
        told(&after),
        ok(fine)
    );
    (fine, said, all_good)
}

/// C6: writing 1 MiB and keeping it with fsync (linux-check commit), and what that commit
/// sent the driver.
fn measure(r: &mut Report) {
    let m = check(&[b"linux-check", b"commit", b"/keep", b"20"]);
    let d = disk_info();
    let gone = sh("rm /keep/m.bin && sync");
    let fine = m.code() == 0 && d.last_blocks > 0 && d.last_blocks <= 264 && gone.code() == 0;
    r.check("M7", 6, "measured", fine, format_args!(
        "`linux-check commit /keep 20`: {}; the last of those commits sent the driver {} requests and wrote {} blocks ({} bytes; at most 264 blocks: {}); Linux's side (ext4) by kernel/run.sh, this emulated machine",
        m.out(), d.last_requests, d.last_blocks, d.last_blocks * 4096, ok(d.last_blocks <= 264)));
}

/// C5: 200 commits in a row leave everything as it was. Whether the cold read after is good.
fn health(r: &mut Report) -> bool {
    let warm = check(&[b"linux-check", b"churn-sync", b"/keep", b"5"]).code();
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let layer_before = layer();
    let disk_before = disk_info();
    // What the program said is kept on the stack, so that the heap is measured without it.
    let (churned, said) = {
        let churn = check(&[b"linux-check", b"churn-sync", b"/keep", b"100"]);
        let mut said = [0u8; 128];
        let n = churn.stdout.len().min(said.len());
        said[..n].copy_from_slice(&churn.stdout[..n]);
        (churn.code(), said)
    };
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let layer_after = layer();
    let disk_after = disk_info();
    let c = cold();
    let cold_ok = as_mounted(&c);
    let commits = disk_after.commits - disk_before.commits;
    let said = core::str::from_utf8(&said).unwrap_or("?").trim_end_matches('\0').trim_end();
    let fine = warm == 0
        && churned == 0
        && commits == 200
        && frames_after == frames_before
        && heap_after == heap_before
        && layer_after == layer_before
        && disk_after.free_blocks == disk_before.free_blocks
        && disk_after.inodes == disk_before.inodes
        && disk_after.in_use == disk_before.in_use;
    r.check("M7", 5, "health", fine && cold_ok, format_args!(
        "`linux-check churn-sync /keep 100`: {said}; {commits} commits; free frames {frames_before} -> {frames_after} (the file server's memory among them), free heap {heap_before} -> {heap_after} bytes; the server's layer (pages, nodes, handles, names, whiteouts) {layer_before:?} -> {layer_after:?}; on the disk, free blocks {} -> {}, inodes in the table {} -> {} ({} -> {} in use); the cold read after: {} ({})",
        disk_before.free_blocks, disk_after.free_blocks, disk_before.inodes, disk_after.inodes,
        disk_before.in_use, disk_after.in_use, told(&c), ok(cold_ok)));
    cold_ok
}

/// C3 (b): the change C written, and the power cut in the middle of its commit. The verdict
/// is said before: the machine goes off and never comes back here.
fn cut_for_real(r: &mut Report) {
    let c = sh(cases::CUT_FOR_REAL);
    r.check("M7", 3, "a cut commit leaves the old disk or the new, never a mix", c.code() == 0, format_args!(
        "the change C written (exit {}), not kept yet; the power goes off in the middle of its commit, after its request {}: the next boot, and the host, say what the disk kept (kernel/m7.sh)",
        c.code(), cases::CUT_AT));
    let failed = r.failed();
    kprintln!("HELIX-KERNEL: {}", if failed { "FAIL" } else { "PASS" });
    storage::cut_power(cases::CUT_AT, if failed { EXIT_FAIL } else { EXIT_PASS });
    let result = sync();
    // Here only if the power did not go off: the commit needed fewer requests than that.
    kprintln!("HELIX-KERNEL: M7: the commit ended ({result}) and the power did not go off");
    kprintln!("HELIX-KERNEL: FAIL");
    crate::arch::exit(EXIT_FAIL);
}

/// C4, in a normal boot: on the read-only disk of N5 to N9, sync and fsync give 0 and what is
/// written stays in the memory of the server, as in N9.
pub fn readonly(r: &mut Report) {
    if !storage::started() {
        r.check("M7", 4, "as before", false, format_args!("the disk did not start (N5)"));
        return;
    }
    immune::stop(Personality::Linux);
    sh("rm -rf /tmp/* /tmp/.[!.]*");
    let before = disk_info();
    let ran = sh("echo x > /tmp/s && sync && /usr/bin/linux-check fsync /tmp/f && cat /tmp/s");
    let after = disk_info();
    let layer = layer();
    // The file, from the server: of the layer, with what was written.
    let kept = {
        let request =
            Request { op: op::OPEN, slot: 0, tag: 0, handle: 0, position: 0, length: 0, path: 0, confined: 0 };
        match storage::call(request, Some(b"/tmp/s")) {
            Ok((handle, slot)) => {
                let inode = storage::attributes(slot).inode;
                storage::free(slot);
                if handle >= 0 {
                    let close = Request { op: op::CLOSE, handle: handle as u64, ..request };
                    if let Ok((_, slot)) = storage::call(close, None) {
                        storage::free(slot);
                    }
                }
                handle >= 0 && inode >= LAYER_INODES
            }
            Err(_) => false,
        }
    };
    sh("rm -rf /tmp/* /tmp/.[!.]*");
    let said = ran.out().contains("fsync 0") && ran.out().ends_with('x');
    let fine = before.writable == 0 && ran.code() == 0 && said && kept && after.commits == 0 && layer[1] >= 2;
    r.check("M7", 4, "as before", fine, format_args!(
        "the disk of N5 to N9: helixfs version {}, {}; `echo x > /tmp/s && sync && linux-check fsync /tmp/f`: exit {}, {:?}; /tmp/s and /tmp/f stay in the server's layer ({} nodes; /tmp/s of the layer: {}), and nothing was committed ({} commits)",
        before.version, if before.writable == 1 { "writable" } else { "not writable" }, ran.code(), ran.out(), layer[1], ok(kept), after.commits));
}
