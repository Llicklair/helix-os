//! The boot test of hito N5 (docs/nucleo.md): the disk and its files, outside the kernel.
//! The driver and the file server are tasks in ring 3; BusyBox reads the disk's files
//! through them, and each case writes one line that kernel/run.sh compares with Linux.
//! What the host computed of the disk comes as boot files: the image's SHA-256
//! (`disk.sha256`) and each file's (`disk.manifest`, as sha256sum writes it).

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::ipc::{self, Cap, RECEIVE, SEND};
use crate::sched::{self, Ending, Personality};
use crate::storage::{self, protocol};
use crate::tests::{Report, wait_ticks};
use crate::{arch, files, heap, immune, memory, pci, programs, task};

mod cases {
    include!("../../disk-cases.rs");
}

/// How a program ended and what it wrote, as in tests4.rs.
struct Ran {
    ending: Option<Ending>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Ran {
    fn code(&self) -> u64 {
        match self.ending {
            Some(Ending::Exited(code)) => code,
            Some(Ending::Stopped { vector, .. }) => 256 + vector,
            Some(Ending::Signaled(sig)) => 256 + sig as u64,
            Some(Ending::Ended) => 300,
            None => 999,
        }
    }
}

fn exec(name: &'static str, argv: &[&[u8]]) -> Ran {
    let started = files::get(name)
        .ok_or("it is not among the boot files")
        .and_then(|(elf, phys)| task::spawn_linux(name, elf, Some(phys), None, argv, cases::ENV, Vec::new()));
    let id = match started {
        Ok(id) => id,
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `{name}`: {why}");
            return Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() };
        }
    };
    match sched::wait_full(id) {
        Some((ending, Some(p))) => Ran { ending: Some(ending), stdout: p.stdout, stderr: p.stderr },
        Some((ending, None)) => Ran { ending: Some(ending), stdout: Vec::new(), stderr: Vec::new() },
        None => Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() },
    }
}

/// Case `n` of disk-cases.rs, run; with `tell`, its line on the serial port.
fn case(n: usize, tell: bool) -> Ran {
    let ran = exec("busybox", cases::CASES[n - 1]);
    if tell {
        let mut line = String::new();
        let _ = cases::line(n, ran.code(), &ran.stdout, &ran.stderr, &mut line);
        kprintln!("{line}");
    }
    ran
}

fn text(bytes: &[u8]) -> &str {
    core::str::from_utf8(bytes).unwrap_or("?").trim_end()
}

fn hex(digest: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = core::fmt::Write::write_fmt(&mut s, format_args!("{b:02x}"));
    }
    s
}

pub fn run(r: &mut Report) {
    let fail_all = |r: &mut Report, why: &str| {
        for n in 1..=6 {
            r.check("N5", n, "the disk and its files", false, format_args!("{why}"));
        }
    };
    let Some((expected_image, _)) = files::get("disk.sha256") else {
        return fail_all(r, "disk.sha256 has to be a boot file (\\HELIX\\PROGRAMS)");
    };
    let Some((manifest, _)) = files::get("disk.manifest") else {
        return fail_all(r, "disk.manifest has to be a boot file (\\HELIX\\PROGRAMS)");
    };
    let expected_image = text(expected_image).split_whitespace().next().unwrap_or("");
    // N4's engine for Linux tasks learned N4's cases; these are other work, and it would
    // rightly judge them. N5 tests the disk.
    immune::stop(Personality::Linux);
    kprintln!("HELIX-KERNEL: immune: the engine for Linux tasks stops here (N4 is done)");

    // --- N5.1 (a) a driver that touches what is not its own is stopped there, with its cause.
    let device = match storage::find_device() {
        Ok(device) => device,
        Err(why) => return fail_all(r, why),
    };
    let d = pci::get(device).expect("found");
    kprintln!(
        "HELIX-KERNEL: pci: {} devices; the disk is {:04x}:{:04x} at {:02x}:{:02x}.{}, BARs {:x?}",
        pci::count(),
        d.vendor,
        d.device,
        d.bus,
        d.slot,
        d.function,
        d.bars
    );
    let rogue = storage::rogue_driver().map(sched::wait).unwrap_or(None);
    let beyond = |address: u64| {
        d.bars.iter().enumerate().any(|(i, &(_, size))| size > 0 && address == storage::driver_bar_at(i) + size)
    };
    let rogue_stopped =
        matches!(rogue, Some(Ending::Stopped { vector: 14, error, address, .. }) if error & 1 == 0 && beyond(address));

    // (b) the driver and the file server start; the driver reads the whole disk first.
    let (frames_start, _) = memory::frame_counts();
    if let Err(why) = storage::start() {
        return fail_all(r, why);
    }
    let mut report = None;
    for _ in 0..12_000 {
        report = storage::report();
        if report.is_some() {
            break;
        }
        wait_ticks(10);
    }
    let (driver, fs) = storage::tasks();
    let Some(report) = report else {
        return fail_all(r, "the driver's self-test never reported");
    };
    let image = hex(&report.sha256);
    let image_ok = image == expected_image;
    // virtio-blk, or nvme (ampliacion.md, D1), or ahci (D6).
    let name = storage::driver_name().unwrap_or("?");
    r.check("N5", 1, "the driver, outside", rogue_stopped && image_ok && sched::running(driver), format_args!(
        "no disk code in ring 0: the kernel enumerated PCI and gave `{name}` (task {driver}) its device by a capability, its registers mapped and {} pages for DMA; it read the whole image in ring 3, {} bytes, SHA-256 {image}, the host's {expected_image} ({}); a `{name}` that touched the byte after its device's registers: {rogue:?} ({}); the driver and the kernel went on",
        pci::dma_frames(device), report.bytes, ok(image_ok), ok(rogue_stopped)));

    // --- N5.2 every file read by `fs` from helixfs, checked against its inode and the host.
    let (lines, verify_result) = match storage::verify() {
        Ok((n, data)) => (String::from_utf8_lossy(&data).into_owned(), n),
        Err(why) => (String::from(why), -1),
    };
    // Since hito N15 the disk has some 6,000 files: only the lines that do not say "ok" go to
    // the log, and how many there were.
    for line in lines.lines().filter(|l| !l.ends_with(" ok")) {
        kprintln!("HELIX-KERNEL: fs: {line}");
    }
    kprintln!(
        "HELIX-KERNEL: fs: VERIFY: {} lines, {} of them ok",
        lines.lines().count(),
        lines.lines().filter(|l| l.ends_with(" ok")).count()
    );
    // Each file of the manifest: the same SHA-256, said good by the server against its inode.
    let (matched, wanted, said) = against_manifest(text(manifest), &lines);
    let files_ok = verify_result > 0 && wanted > 0 && matched == wanted && said == wanted;
    r.check("N5", 2, "the files, outside, in Hélix's own format", files_ok, format_args!(
        "`fs` (task {fs}) read every file and folder of helixfs through the driver, and checked the inode table against its superblock and each against its inode's SHA-256: {} ({verify_result}); {matched} of {wanted} files with the SHA-256 the host computed",
        if verify_result > 0 { "all good" } else { "FAILED" }));

    // --- N5.3 BusyBox with files: the cases (compared with Linux outside), and the law.
    let ran: Vec<Ran> = (1..=cases::CASES.len()).map(|n| case(n, true)).collect();
    let exited = ran.iter().filter(|r| matches!(r.ending, Some(Ending::Exited(_)))).count();
    let rule = "busybox cannot read /disk/etc/os-release";
    immune::set_law(rule).expect("the law parses");
    let blocks_before = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    let forbidden = exec("busybox", &[b"busybox", b"cat", b"/disk/etc/os-release"]);
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed) - blocks_before;
    immune::set_law("").expect("an empty law parses");
    let law = forbidden.code() == 1 && text(&forbidden.stderr).contains("Permission denied") && blocks == 1;
    r.check("N5", 3, "Linux programs with files", exited == cases::CASES.len() && law, format_args!(
        "Ubuntu's BusyBox read the disk in {exited} of {} cases, which ran and exited; their lines (HELIX-DISK 1-{}) are compared byte for byte with Linux 6.8 by kernel/run.sh; with \"{rule}\", the law in the kernel answered first: `{}`, {blocks} block told ({})",
        cases::CASES.len(), cases::CASES.len(), text(&forbidden.stderr), ok(law)));

    // --- N5.4 pages shared by capabilities.
    let (frames_before, _) = memory::frame_counts();
    let (to_borrower, to_lender, elsewhere) = (channel(), channel(), channel());
    let lender = task::spawn(
        "lender",
        programs::LENDER,
        0,
        false,
        &[Cap { channel: to_borrower, rights: SEND }, Cap { channel: to_lender, rights: RECEIVE }],
    )
    .expect("lender starts");
    let borrower = task::spawn(
        "borrower",
        programs::BORROWER,
        0,
        false,
        &[
            Cap { channel: to_borrower, rights: RECEIVE },
            Cap { channel: to_lender, rights: SEND },
            Cap { channel: elsewhere, rights: SEND },
        ],
    )
    .expect("borrower starts");
    let (le, be) = (sched::wait(lender), sched::wait(borrower));
    let (frames_after, _) = memory::frame_counts();
    let stopped_reading = matches!(be, Some(Ending::Stopped { vector: 14, error, address, .. }) if error & 7 == 7 && address == 0x4000_0000_0000);
    let shared_ok = le == Some(Ending::Exited(0))
        && stopped_reading
        && ipc::queued(elsewhere) == 0
        && frames_after == frames_before;
    r.check("N5", 4, "memory shared by capabilities", shared_ok, format_args!(
        "`lender` was refused memory nobody has, the kernel's, its code to be written and no pages, then shared a page to read and one to write ({le:?}: 0 is all as it should be); `borrower` read the one, wrote the other (seen by `lender`), was refused passing the first on, and writing it stopped it: {be:?}; free frames {frames_before} -> {frames_after}"));

    // --- N5.5 (a) health: 1000 opens, reads and closes.
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    // What it said is kept on the stack: left on the heap, it would count as lost.
    let (thousand, said, said_len) = {
        let ran = exec("linux-check", &[b"linux-check", b"files"]);
        let mut said = [0u8; 128];
        let n = ran.stdout.len().min(said.len());
        said[..n].copy_from_slice(&ran.stdout[..n]);
        (ran.code(), said, n)
    };
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let health = thousand == 0 && frames_after == frames_before && heap_after == heap_before;
    // (b) the driver stopped in the middle of a read: started again, the same output.
    let (restarts_before, _) = storage::restarts();
    let (frames_before_crash, _) = memory::frame_counts();
    // Mejora 11: the 8 MiB file was just read, and the file server keeps it: from the disk again.
    cold_cache();
    let failing = storage::fail_after(20);
    let again = case(3, false);
    let (restarts, stopped) = storage::restarts();
    for _ in 0..200 {
        if sched::running(storage::tasks().0) {
            break;
        }
        wait_ticks(10);
    }
    let (frames_after_crash, _) = memory::frame_counts();
    let crashed = matches!(stopped, Some(Ending::Stopped { vector: 14, .. }));
    let recovered = failing
        && restarts == restarts_before + 1
        && crashed
        && again.code() == ran[2].code()
        && again.stdout == ran[2].stdout
        && frames_after_crash == frames_before_crash;
    r.check("N5", 5, "health and failures", health && recovered, format_args!(
        "{}; free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes; the driver, stopped in the middle of its 20th read from then ({stopped:?}), was started again by the kernel ({} time(s)), and `sha256sum` of the 8 MiB file gave the same as before ({}); free frames across it {frames_before_crash} -> {frames_after_crash}",
        text(&said[..said_len]), restarts - restarts_before, ok(again.stdout == ran[2].stdout)));

    // --- N5.6 measured.
    for _ in 0..2 {
        case(3, false);
    }
    // From the disk, through the driver, as it says (mejora 11: not from the file server's cache).
    cold_cache();
    let t0 = arch::cycles();
    let timed = case(3, false);
    let sha_cycles = arch::cycles() - t0;
    r.check("N5", 6, "measured", report.cycles_8mib > 0 && timed.code() == 0, format_args!(
        "reading 8 MiB of the raw disk, the driver in ring 3: {} cycles (reads of {} KiB; the whole image of {} bytes, {} cycles); `busybox sha256sum` of the 8 MiB file from the disk, through `fs` and the driver: {sha_cycles} cycles (start to end, rdtsc in the kernel); Linux's side by kernel/run.sh, this emulated machine; what the disk takes (its two tasks, their DMA and transfer pages): {} frames",
        report.cycles_8mib, storage::block::WINDOW_PAGES * 4, report.bytes, report.cycles,
        frames_start as i64 - memory::frame_counts().0 as i64));
}

/// Mejora 11: the file server's cache emptied, so that what is read next comes from the disk,
/// through the driver.
fn cold_cache() {
    let request = protocol::Request {
        op: protocol::op::CACHE,
        slot: 0,
        tag: 0,
        handle: 0,
        position: 0,
        length: 1,
        path: 0,
        confined: 0,
        cred: 0,
    };
    if let Ok((_, slot)) = storage::call(request, None) {
        storage::free(slot);
    }
}

fn channel() -> u16 {
    ipc::create().expect("no room for another channel")
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

/// VERIFY's lines against a host's manifest ("<sha256>  ./<path>" lines, as sha256sum writes
/// them): (files of the manifest the server said good with the same SHA-256, files of the
/// manifest, lines VERIFY gave). With some 6,000 files since hito N15, a set of the lines, not a
/// search through them for each file.
pub(crate) fn against_manifest(manifest: &str, lines: &str) -> (usize, usize, usize) {
    let said: BTreeSet<&str> = lines.lines().collect();
    let (mut matched, mut wanted) = (0, 0);
    for entry in manifest.lines() {
        let Some((sha, path)) = entry.split_once("  ") else { continue };
        wanted += 1;
        if said.contains(alloc::format!("{sha} {} ok", path.trim_start_matches('.')).as_str()) {
            matched += 1;
        }
    }
    (matched, wanted, lines.lines().count())
}
