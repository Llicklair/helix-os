//! The boot test of hito N11 (docs/nucleo.md): the sealed system. In the normal boots, with
//! the sealed disk: the seal (N11.1), only sealed programs run (N11.4), the system does not
//! change (N11.5), and what checking costs (N11.6). In the boots of a disk the host changed
//! (kernel/n11.sh, with the boot file n11.boot), only those: T1, what was changed is not read
//! (N11.2); T2, a disk that is not the sealed one is not served (N11.3).

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::sched::{self, Ending, Personality};
use crate::storage::protocol::{Request, SLOT_DATA, op};
use crate::tests::{Report, wait_ticks};
use crate::{arch, files, immune, seal, storage, task, tests9};

// Only N4's environment, as N9's cases have it.
#[allow(dead_code)]
mod cases {
    include!("../../file-cases.rs");
}

/// How a program ended and what it wrote, as in tests9.rs.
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

    fn err(&self) -> &str {
        core::str::from_utf8(&self.stderr).unwrap_or("?").trim_end()
    }
}

/// BusyBox's sh from the disk (/bin/sh) with `script`, N4's environment and no input, in /.
fn sh(script: &str) -> Ran {
    let id = match task::spawn_from_disk(b"/bin/sh", &[b"sh", b"-c", script.as_bytes()], cases::ENV, Vec::new()) {
        Ok(id) => id,
        Err(why) => {
            kprintln!("HELIX-KERNEL: cannot start `sh`: {why}");
            return Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() };
        }
    };
    match sched::wait_full(id) {
        Some((ending, Some(p))) => Ran { ending: Some(ending), stdout: p.stdout, stderr: p.stderr },
        Some((ending, None)) => Ran { ending: Some(ending), stdout: Vec::new(), stderr: Vec::new() },
        None => Ran { ending: None, stdout: Vec::new(), stderr: Vec::new() },
    }
}

fn text(bytes: &[u8]) -> &str {
    core::str::from_utf8(bytes).unwrap_or("")
}

fn hex(digest: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((b & 15) as u32, 16).unwrap());
    }
    s
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

fn request(op: u8, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle: 0, position: 0, length, path: 0, confined: 0 }
}

/// What the file server says of the seal (SEAL, fs-protocol.rs).
struct SealState {
    sealed: bool,
    checked: u64,
    checked_bytes: u64,
    bad: u64,
    all_bytes: u64,
    places: Vec<String>,
}

fn seal_state() -> Option<SealState> {
    let (n, slot) = storage::call(request(op::SEAL, SLOT_DATA as u64), None).ok()?;
    let mut data = alloc::vec![0u8; n.max(0) as usize];
    storage::data(slot, 0, &mut data);
    storage::free(slot);
    if data.len() < 40 {
        return None;
    }
    let value = |i: usize| u64::from_le_bytes(data[i * 8..i * 8 + 8].try_into().unwrap());
    Some(SealState {
        sealed: value(0) == 1,
        checked: value(1),
        checked_bytes: value(2),
        bad: value(3),
        all_bytes: value(4),
        places: text(&data[40..]).lines().map(String::from).collect(),
    })
}

/// VERIFY: its lines ("<sha256> <path> ok|BAD"), and its result.
fn verify() -> (String, i64) {
    match storage::call(request(op::VERIFY, 0), None) {
        Ok((n, slot)) => {
            let mut data = alloc::vec![0u8; n.max(0) as usize];
            storage::data(slot, 0, &mut data);
            storage::free(slot);
            (String::from_utf8_lossy(&data).into_owned(), n)
        }
        Err(why) => (String::from(why), -1),
    }
}

/// The SHA-256 the host's manifest (disk.manifest, a boot file) says `path` has.
fn host_sha256(path: &str) -> Option<String> {
    let (manifest, _) = files::get("disk.manifest")?;
    text(manifest).lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        let (sha, at) = (parts.next()?, parts.next()?);
        (at.trim_start_matches('.') == path).then(|| String::from(sha))
    })
}

const NAMES: [&str; 6] = [
    "the seal",
    "what was changed is not read",
    "a disk that is not the sealed one does not start",
    "only sealed programs run",
    "the system does not change",
    "measured",
];

fn fail(r: &mut Report, which: &[u32], why: &str) {
    for &n in which {
        r.check("N11", n, NAMES[n as usize - 1], false, format_args!("{why}"));
    }
}

/// The normal boots: N11.1, N11.4, N11.5 and N11.6, with the sealed disk.
pub fn run(r: &mut Report) {
    if !storage::started() {
        return fail(r, &[1, 4, 5, 6], "the disk did not start (N5)");
    }
    let Some(kernel_seal) = seal::SEAL else {
        return fail(r, &[1, 4, 5, 6], "this kernel carries no seal (built without HELIX_SEAL)");
    };
    immune::stop(Personality::Linux);

    // --- N11.1 the seal: the kernel's, the host's, and what fs says.
    let kernel_seal = hex(&kernel_seal);
    let host_seal = files::get("disk.seal").map(|(b, _)| String::from(text(b).trim())).unwrap_or_default();
    let Some(state) = seal_state() else {
        return fail(r, &[1, 4, 5, 6], "the file server did not answer SEAL");
    };
    let t0 = arch::cycles();
    let (lines, verified) = verify();
    let verify_cycles = arch::cycles() - t0;
    let contents = lines.lines().count();
    let all_good = verified > 0 && contents > 0 && lines.lines().all(|l| l.ends_with(" ok"));
    let same = !host_seal.is_empty() && kernel_seal == host_seal;
    r.check("N11", 1, NAMES[0], same && state.sealed && all_good, format_args!(
        "the kernel carries the seal {kernel_seal}, the host's helixfs.py --check says {host_seal} ({}); fs: the disk matches it ({}), data places {:?}; VERIFY: {contents} files, all good ({})",
        ok(same), ok(state.sealed), state.places, ok(all_good)));

    // --- N11.4 only sealed programs run.
    let refused = || seal::REFUSED.load(Ordering::Relaxed);
    let before = refused();
    let a = sh(
        "cp /usr/bin/busybox /tmp/bb && chmod 755 /tmp/bb && /tmp/bb echo hola; echo $?; /usr/bin/busybox echo hola",
    );
    let told_a = refused() - before;
    let a_ok = a.out() == "126\nhola" && a.err().contains("Permission denied") && told_a == 1;
    let before = refused();
    let b = sh(
        "mkdir -p /tmp/lib && cp /lib/x86_64-linux-gnu/libc.so.6 /tmp/lib/ && LD_LIBRARY_PATH=/tmp/lib /usr/bin/true; echo $?; /usr/bin/true; echo $?",
    );
    let told_b = refused() - before;
    let b_ok = b.out() == "127\n0" && told_b >= 1;
    let c = sh("printf '#!/bin/sh\\necho guion\\n' > /tmp/s && chmod 755 /tmp/s && /tmp/s");
    let c_ok = c.out() == "guion";
    sh("rm -rf /tmp/bb /tmp/lib /tmp/s");
    r.check("N11", 4, NAMES[3], a_ok && b_ok && c_ok, format_args!(
        "(a) /tmp/bb, a copy of BusyBox: {:?} out, {:?} said, {told_a} told ({}); (b) /usr/bin/true with LD_LIBRARY_PATH=/tmp/lib, a copy of the glibc, then without: {:?} out, {:?} said, {told_b} told ({}); (c) a script in /tmp: {:?} out ({})",
        a.out(), a.err(), ok(a_ok), b.out(), b.err(), ok(b_ok), c.out(), ok(c_ok)));

    // --- N11.5 the system does not change, and the data places do.
    let layer_before = tests9::layer();
    let e = sh(
        "echo x > /etc/passwd; rm /usr/bin/sort; mkdir /usr/nuevo; mv /disk/etc/os-release /disk/x; chmod 777 /usr/bin/sort; ln -s a /usr/l",
    );
    let layer_after = tests9::layer();
    let read_only = e.err().matches("Read-only file system").count();
    let sums = sh("sha256sum /usr/bin/sort /etc/passwd");
    let sums_ok = ["/usr/bin/sort", "/etc/passwd"].iter().all(|path| {
        host_sha256(path).is_some_and(|sha| sums.out().lines().any(|l| l == alloc::format!("{sha}  {path}")))
    });
    let w = sh("echo x > /tmp/y && cat /tmp/y; rm /tmp/y");
    let fine = read_only == 6 && layer_before == layer_after && sums_ok && w.out() == "x";
    r.check("N11", 5, NAMES[4], fine, format_args!(
        "6 changes of the system: {read_only} said \"Read-only file system\" ({:?}); the layer {layer_before:?} -> {layer_after:?}; /usr/bin/sort and /etc/passwd with the host's SHA-256 ({}); /tmp/y written and read: {:?}",
        e.err(), ok(sums_ok), w.out()));

    // --- N11.6 measured.
    let state = seal_state().unwrap_or(state);
    let mib = state.all_bytes as f64 / (1 << 20) as f64;
    let per_mib = if state.all_bytes > 0 { verify_cycles as f64 / mib } else { 0.0 };
    r.check("N11", 6, NAMES[5], true, format_args!(
        "VERIFY of the whole disk (every file, folder and link, {mib:.1} MiB): {} million cycles, {:.1} million cycles per MiB; checked on first read in this boot: {} disk contents, {:.1} MiB, {} that did not match; N6.6 and N10.5, above, with the seal",
        verify_cycles / 1_000_000, per_mib / 1_000_000.0, state.checked, state.checked_bytes as f64 / (1 << 20) as f64, state.bad));
}

/// Hito N11: the boot of a disk the host changed (n11.boot says which, T1 or T2), if this is one.
pub fn changed_boot() -> Option<String> {
    let (bytes, _) = files::get("n11.boot")?;
    Some(String::from(text(bytes).trim()))
}

/// The disk starts, and the driver's self-test reads it whole (as in N5.1).
fn start_disk() -> Result<(), &'static str> {
    storage::start()?;
    for _ in 0..12_000 {
        if storage::report().is_some() {
            return Ok(());
        }
        wait_ticks(10);
    }
    Err("the driver's self-test never reported")
}

/// T1 (N11.2) or T2 (N11.3).
pub fn changed(r: &mut Report, boot: &str) {
    immune::stop(Personality::Linux);
    let which = if boot == "T1" { 2 } else { 3 };
    if !seal::sealed() {
        return fail(r, &[which], "this kernel carries no seal (built without HELIX_SEAL)");
    }
    if let Err(why) = start_disk() {
        return fail(r, &[which], why);
    }
    match boot {
        "T1" => {
            let ran = sh(
                "cat /disk/etc/os-release; echo $?; cat /disk/dir/a.txt; /usr/bin/sort --version > /dev/null; echo $?",
            );
            let mut told: Vec<String> =
                seal::broken_paths().iter().map(|p| String::from_utf8_lossy(p).into_owned()).collect();
            told.sort();
            let a_txt = "primera línea\nsegunda línea\ntercera línea";
            let out = ran.out();
            let fine = out.starts_with("1\n")
                && out.contains(a_txt)
                && !out.ends_with("\n0")
                && ran.err().matches("Input/output error").count() >= 2
                && told == ["/disk/etc/os-release", "/usr/bin/sort"];
            r.check("N11", 2, NAMES[1], fine, format_args!(
                "T1, a byte changed in /usr/bin/sort and one in /disk/etc/os-release: {out:?} out, {:?} said, exit {}; told: {told:?}",
                ran.err(), ran.code()));
        }
        "T2" => {
            let (_, fs) = storage::tasks();
            let mut waited = 0;
            while sched::running(fs) && waited < 6_000 {
                wait_ticks(10);
                waited += 10;
            }
            let fs_ended = !sched::running(fs);
            let started = task::spawn_from_disk(b"/usr/bin/true", &[b"true"], cases::ENV, Vec::new());
            let fine = fs_ended && started.is_err();
            r.check("N11", 3, NAMES[2], fine, format_args!(
                "T2, a byte changed in /usr/bin/sort and every SHA-256 above it made again: the file server ended ({}; what it said is on the serial port), and /usr/bin/true: {:?} ({})",
                ok(fs_ended), started.map(|_| "it started").unwrap_or_else(|why| why), ok(started.is_err())));
        }
        other => {
            fail(r, &[which], if other.is_empty() { "n11.boot is empty" } else { "n11.boot says neither T1 nor T2" })
        }
    }
}
