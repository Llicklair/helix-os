//! The boot test of mejora 8 (docs/helixfs.md): snapshots, the best of macOS (2).
//!
//! A boot with `m8.boot` among its boot files is one of a chain of three of the same disk,
//! m8.img, in helixfs version 3 (kernel/m8.sh): it tests only this. S1 writes the state A,
//! makes the snapshot `uno`, writes the state B over it and measures; S2 makes `dos`, goes
//! back to `uno` and forgets `dos`, each first cut after each of its requests to the driver in
//! turn, and ends with a power cut in the middle of `tres`; S3 forgets every snapshot left.
//! LOOK (mejora 7's) says what each boot sees, and kernel/m8.sh compares: the state A in S1,
//! after the rollback in S2, and at the start of S3.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::arch::{EXIT_FAIL, EXIT_PASS};
use crate::sched::Personality;
use crate::storage::protocol::{Check, Request, SLOT_DATA, SNAPSHOT_ENTRY, op};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ask, cold, disk_info, hex, look, ok, sh, sync, text, told};
use crate::{arch, files, immune, storage};

mod cases {
    include!("../../snap-cases.rs");
}

const NAMES: [&str; 6] = [
    "a snapshot copies nothing",
    "what changes after does not touch it, and it comes back",
    "the Merkle tree, whole, every snapshot's too",
    "the space",
    "a cut leaves the disk before or after, never a mix",
    "measured",
];

/// SNAPSHOT, ROLLBACK or FORGET of the snapshot `name`: the server's result.
fn named(op: u8, name: &str) -> i64 {
    let request = Request { op, slot: 0, tag: 0, handle: 0, position: 0, length: 0, path: 0, confined: 0 };
    match storage::call(request, Some(name.as_bytes())) {
        Ok((n, slot)) => {
            storage::free(slot);
            n
        }
        Err(_) => -5,
    }
}

fn op_name(op: u8) -> &'static str {
    match op {
        op::SNAPSHOT => "SNAPSHOT",
        op::ROLLBACK => "ROLLBACK",
        _ => "FORGET",
    }
}

/// The disk's list of snapshots, in order: each name, and its table's SHA-256.
fn entries() -> Vec<(String, [u8; 32])> {
    let (n, data) = ask(op::SNAPSHOTS, SLOT_DATA);
    let mut out = Vec::new();
    for e in data.chunks(SNAPSHOT_ENTRY).take(n.max(0) as usize) {
        let name: Vec<u8> = e[..64].iter().copied().take_while(|&c| c != 0).collect();
        out.push((String::from_utf8_lossy(&name).into_owned(), e[96..128].try_into().unwrap()));
    }
    out
}

/// The names in the disk's list of snapshots, in order.
fn list() -> Vec<String> {
    entries().into_iter().map(|e| e.0).collect()
}

/// The cold read is good, and is what the server has mounted, its snapshots included.
fn as_mounted(c: &Check) -> bool {
    let live = disk_info();
    c.good == 1
        && c.generation == live.generation
        && c.table_sha256 == live.table_sha256
        && c.list_sha256 == live.list_sha256
        && c.snapshots == live.snapshots
        && c.free_blocks == live.free_blocks
}

/// What the disk is as mounted, on the serial port (kernel/m8.sh compares it).
fn say_disk(what: &str) {
    let d = disk_info();
    kprintln!(
        "HELIX-KERNEL: M8: {what}: generation {}, table SHA-256 {}, {} snapshots ({:?}), list SHA-256 {}, free blocks {}",
        d.generation,
        hex(&d.table_sha256),
        d.snapshots,
        list(),
        hex(&d.list_sha256),
        d.free_blocks
    );
}

/// The number in `m8.boot`, if this boot is one of mejora 8's chain.
pub fn chain_boot() -> Option<u64> {
    let (bytes, _) = files::get("m8.boot")?;
    text(bytes).trim().parse().ok()
}

/// The start of every boot of the chain, as mejora 7's: the disk the driver reads is the
/// host's, and VERIFY says of each file what the host says. (a disk of version 3 that can be
/// written, the files good, what was said)
fn start(r: &mut Report) -> Option<(bool, bool, String)> {
    let host_image =
        files::get("m8.sha256").map(|(b, _)| String::from(text(b).split_whitespace().next().unwrap_or("")));
    let manifest = files::get("m8.manifest").map(|(b, _)| String::from(text(b)));
    let (Some(host_image), Some(manifest)) = (host_image, manifest) else {
        r.check("M8", 3, NAMES[2], false, format_args!("m8.sha256 and m8.manifest have to be boot files"));
        return None;
    };
    immune::stop(Personality::Linux);
    if let Err(why) = storage::start() {
        r.check("M8", 3, NAMES[2], false, format_args!("the disk did not start: {why}"));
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
        r.check("M8", 3, NAMES[2], false, format_args!("the driver's self-test never reported"));
        return None;
    };
    let image = hex(&report.sha256);
    let image_ok = image == host_image;
    let (n, data) = ask(op::VERIFY, SLOT_DATA);
    let lines = String::from_utf8_lossy(&data[..n.max(0) as usize]).into_owned();
    let (mut wanted, mut matched) = (0, 0);
    for entry in manifest.lines() {
        let mut parts = entry.split_whitespace();
        let (Some(sha), Some(path)) = (parts.next(), parts.next()) else { continue };
        wanted += 1;
        if lines.lines().any(|l| l == alloc::format!("{sha} {} ok", path.trim_start_matches('.'))) {
            matched += 1;
        }
    }
    let files_ok = n > 0 && wanted > 0 && matched == wanted && lines.lines().count() == wanted;
    let d = disk_info();
    let c = cold();
    let mut said = String::new();
    let _ = write!(
        said,
        "the driver read the whole image, SHA-256 {}, the host's ({}); helixfs version {}, {}, generation {}, {} snapshots; VERIFY: {matched} of {wanted} files with the host's SHA-256 ({}); the cold read: {}",
        &image[..16],
        ok(image_ok),
        d.version,
        if d.writable == 1 { "writable" } else { "NOT writable" },
        d.generation,
        d.snapshots,
        ok(files_ok),
        told(&c)
    );
    say_disk("found");
    Some((image_ok && d.version == 3 && d.writable == 1, files_ok && as_mounted(&c), said))
}

pub fn run(r: &mut Report, boot: u64) {
    kprintln!("HELIX-KERNEL: M8: boot {boot} of the chain of snapshots (mejora 8)");
    let Some((disk_ok, good, said)) = start(r) else { return };
    match boot {
        1 => s1(r, disk_ok, good, &said),
        2 => s2(r, disk_ok, good, &said),
        _ => s3(r, disk_ok, good, &said),
    }
}

/// S1: the state A, the snapshot `uno`, the state B over it, and what it all costs.
fn s1(r: &mut Report, disk_ok: bool, mut good: bool, said: &str) {
    let a = sh(cases::SCRIPT_A);
    good &= as_mounted(&cold());
    let looked_a = look("A");
    let before = disk_info();
    let t0 = arch::cycles();
    let made = named(op::SNAPSHOT, "uno");
    let snapshot_cycles = arch::cycles() - t0;
    let d = disk_info();
    let c = cold();
    good &= as_mounted(&c) && c.snapshots == 1;
    let b = sh(cases::SCRIPT_B);
    let after_b = disk_info();
    // I4 (a): nothing of `uno` freed: what B's commit wrote outside the superblocks, and no more.
    let expected = d.free_blocks.saturating_sub(after_b.last_blocks.saturating_sub(1));
    let space_ok = b.code() == 0 && after_b.commits == d.commits + 1 && after_b.free_blocks == expected;
    good &= as_mounted(&cold());
    // A commit of 1 MiB, against which the snapshots are measured.
    let w = sh(cases::MEASURE_WRITE);
    let t1 = arch::cycles();
    let synced = sync();
    let commit_cycles = arch::cycles() - t1;
    let m = disk_info();
    let removed = sh(cases::MEASURE_REMOVE);
    good &= as_mounted(&cold());
    let looked_end = look("end");
    say_disk("kept");
    r.check("M8", 1, NAMES[0], made == 0 && d.last_blocks == 2, format_args!(
        "SNAPSHOT uno of a disk with {} blocks in use (state A): {} blocks written ({} requests to the driver), {} million cycles",
        before.blocks - before.free_blocks, d.last_blocks, d.last_requests, snapshot_cycles / 1_000_000));
    r.check("M8", 2, NAMES[1], disk_ok && a.code() == 0 && looked_a && looked_end && made == 0, format_args!(
        "the state A written (exit {}) and seen (LOOK A), and `uno` made of it; the state B over it (exit {}); kernel/m8.sh compares A with what S2 and S3 see",
        a.code(), b.code()));
    r.check("M8", 3, NAMES[2], good, format_args!(
        "{said}; after A, the snapshot, B and the measure, the cold read good and as mounted, with its snapshots ({})",
        ok(good)));
    r.check("M8", 4, NAMES[3], space_ok, format_args!(
        "(a) with `uno`, free blocks {}; B's one commit wrote {} blocks, its superblock among them: free {} (to be {expected}, nothing of `uno` freed: {})",
        d.free_blocks, after_b.last_blocks, after_b.free_blocks, ok(space_ok)));
    r.check(
        "M8",
        6,
        NAMES[5],
        made == 0 && synced == 0 && w.code() == 0 && removed.code() == 0,
        format_args!(
            "SNAPSHOT: {} million cycles, {} blocks; a commit of 1 MiB: {} million cycles, {} blocks, {} requests",
            snapshot_cycles / 1_000_000,
            d.last_blocks,
            commit_cycles / 1_000_000,
            m.last_blocks,
            m.last_requests
        ),
    );
}

/// What one operation cut after each of its requests found, then done with no cut: (all as
/// they should be, what was said, every cold read good, (cycles, blocks, requests) of the one
/// that was not cut). After each cut the disk has to be the one before, or, if the cut came
/// after its superblock, the new one: then the operation is undone (with no cut), so that the
/// next cut finds the disk as before again.
fn cut_op(op: u8, name: &str) -> (bool, String, bool, (u64, u64, u64)) {
    let (mut old, mut new, mut wrong, mut cuts) = (0, 0, 0, 0);
    let mut good = true;
    let mut cost = None;
    for j in 1..=50 {
        let before = cold();
        let listed = entries();
        let (restarts, _) = storage::restarts();
        storage::fail_after(j);
        let t0 = arch::cycles();
        let result = named(op, name);
        let spent = arch::cycles() - t0;
        let cut = storage::restarts().0 > restarts;
        if !cut {
            storage::fail_after(0); // nothing else is to be cut
        }
        let d = disk_info();
        let c = cold();
        good &= c.good == 1;
        let now = entries();
        let unchanged = c.table_sha256 == before.table_sha256 && c.list_sha256 == before.list_sha256;
        let names = |l: &[(String, [u8; 32])]| l.iter().map(|e| e.0.clone()).collect::<Vec<String>>();
        // What the disk is to be once the operation is done.
        let done_right = c.good == 1
            && match op {
                op::SNAPSHOT => {
                    let mut wanted = names(&listed);
                    wanted.push(String::from(name));
                    names(&now) == wanted
                        && c.table_sha256 == before.table_sha256
                        && now.iter().any(|e| e.0 == name && e.1 == before.table_sha256)
                }
                op::ROLLBACK => {
                    c.list_sha256 == before.list_sha256 && listed.iter().any(|e| e.0 == name && e.1 == c.table_sha256)
                }
                _ => {
                    names(&now) == names(&listed).into_iter().filter(|n| n != name).collect::<Vec<_>>()
                        && c.table_sha256 == before.table_sha256
                }
            };
        kprintln!(
            "HELIX-KERNEL: M8: {} {name}, cut after request {j}: {}; it gave {result}; the disk is {}; the cold read: {}",
            op_name(op),
            if cut { "the driver stopped" } else { "not cut" },
            if unchanged {
                "the one before"
            } else if done_right {
                "the new one"
            } else {
                "NEITHER"
            },
            told(&c)
        );
        if !cut {
            // Done with no cut: the one measured.
            if result == 0 && done_right {
                cost = Some((spent, d.last_blocks, d.last_requests));
            } else {
                wrong += 1;
            }
            break;
        }
        cuts += 1;
        if unchanged && result != 0 {
            old += 1;
            continue;
        }
        if !(done_right && result == 0) {
            wrong += 1;
            break;
        }
        new += 1;
        // Undone with no cut, for the next j.
        let undone = match op {
            op::SNAPSHOT => named(op::FORGET, name),
            op::ROLLBACK => match listed.iter().find(|e| e.1 == before.table_sha256) {
                Some(e) => named(op::ROLLBACK, &e.0),
                None => -1,
            },
            _ => named(op::SNAPSHOT, name),
        };
        let c = cold();
        good &= c.good == 1;
        kprintln!("HELIX-KERNEL: M8: undone with no cut ({undone}); the cold read: {}", told(&c));
        if undone != 0 {
            wrong += 1;
            break;
        }
    }
    let fine = cost.is_some() && cuts > 0 && wrong == 0;
    let mut said = String::new();
    let _ = write!(
        said,
        "{} {name}: {cuts} cuts, after which the disk was the one before {old} times and the new one {new} times (and undone), and {wrong} wrong; then done with no cut ({})",
        op_name(op),
        ok(cost.is_some())
    );
    (fine, said, good && as_mounted(&cold()), cost.unwrap_or_default())
}

/// S2: `dos`, back to `uno`, `dos` forgotten, each cut first; then the power cut in `tres`.
fn s2(r: &mut Report, disk_ok: bool, mut good: bool, said: &str) {
    let looked_start = look("start");
    let found = list();
    let uno_ok = found == ["uno"];
    let (snap_ok, snap_said, snap_good, snap_cost) = cut_op(op::SNAPSHOT, "dos");
    let (back_ok, back_said, back_good, back_cost) = cut_op(op::ROLLBACK, "uno");
    let looked_back = look("rollback");
    let (forget_ok, forget_said, forget_good, forget_cost) = cut_op(op::FORGET, "dos");
    good &= snap_good && back_good && forget_good && as_mounted(&cold());
    let left = list();
    say_disk("kept");
    r.check(
        "M8",
        1,
        NAMES[0],
        snap_ok && snap_cost.1 == 2,
        format_args!("SNAPSHOT dos of a disk with more in it (the state B): {} blocks written", snap_cost.1),
    );
    r.check("M8", 2, NAMES[1], disk_ok && uno_ok && looked_start && back_ok && looked_back, format_args!(
        "`uno` came from S1 in the list ({found:?}, its tree good: {}); ROLLBACK uno done ({}), and LOOK after it (rollback), which kernel/m8.sh compares with the state A of S1",
        ok(good), ok(back_ok)));
    r.check(
        "M8",
        3,
        NAMES[2],
        good,
        format_args!(
            "{said}; after every operation and every cut, the cold read good, its snapshots too ({})",
            ok(good)
        ),
    );
    r.check(
        "M8",
        5,
        NAMES[4],
        snap_ok && back_ok && forget_ok,
        format_args!("{snap_said}; {back_said}; {forget_said}; the snapshots left: {left:?}"),
    );
    r.check(
        "M8",
        6,
        NAMES[5],
        true,
        format_args!(
            "in million cycles, blocks and requests: SNAPSHOT {:?}, ROLLBACK {:?}, FORGET {:?}",
            (snap_cost.0 / 1_000_000, snap_cost.1, snap_cost.2),
            (back_cost.0 / 1_000_000, back_cost.1, back_cost.2),
            (forget_cost.0 / 1_000_000, forget_cost.1, forget_cost.2)
        ),
    );
    // I5: the power goes off in the middle of SNAPSHOT tres. The verdict is said before: the
    // machine never comes back here.
    r.check("M8", 5, NAMES[4], true, format_args!(
        "the power goes off in the middle of SNAPSHOT tres, after its request {}: S3, and the host, say what the disk kept (kernel/m8.sh)",
        cases::CUT_AT));
    let failed = r.failed();
    kprintln!("HELIX-KERNEL: {}", if failed { "FAIL" } else { "PASS" });
    storage::cut_power(cases::CUT_AT, if failed { EXIT_FAIL } else { EXIT_PASS });
    let result = named(op::SNAPSHOT, "tres");
    kprintln!("HELIX-KERNEL: M8: SNAPSHOT tres ended ({result}) and the power did not go off");
    kprintln!("HELIX-KERNEL: FAIL");
    arch::exit(EXIT_FAIL);
}

/// S3: what S2 left, and every snapshot forgotten.
fn s3(r: &mut Report, disk_ok: bool, mut good: bool, said: &str) {
    let looked_start = look("start");
    let found = list();
    let whole = cold().good == 1;
    let mut forgot = true;
    for name in &found {
        forgot &= named(op::FORGET, name) == 0;
        good &= as_mounted(&cold());
    }
    let d = disk_info();
    let c = cold();
    let free_ok = forgot && d.snapshots == 0 && c.snapshots == 0 && c.free_blocks == d.free_blocks;
    good &= as_mounted(&c);
    let looked_end = look("end");
    say_disk("kept");
    r.check(
        "M8",
        2,
        NAMES[1],
        disk_ok && looked_start && looked_end,
        format_args!("LOOK at the start, which kernel/m8.sh compares with the state A of S1 and the rollback of S2"),
    );
    r.check(
        "M8",
        3,
        NAMES[2],
        good,
        format_args!("{said}; after each FORGET, the cold read good and as mounted ({})", ok(good)),
    );
    r.check("M8", 4, NAMES[3], free_ok, format_args!(
        "(b) the snapshots S2 left, {found:?}, forgotten ({}): free blocks {}, the cold read's {} (kernel/m8.sh compares with what the host counts)",
        ok(forgot), d.free_blocks, c.free_blocks));
    r.check(
        "M8",
        5,
        NAMES[4],
        whole && found.first().is_some_and(|n| n == "uno"),
        format_args!(
            "after the power cut in SNAPSHOT tres, the disk whole ({}), with the snapshots {found:?}",
            ok(whole)
        ),
    );
}
