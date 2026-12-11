//! The boot test of hito N18 (docs/nucleo.md), the unification, in the boots kernel/n18.sh makes
//! with the test file n18.boot: two cards at once, QEMU's RTL8139 with Ubuntu's 8139cp.ko run by
//! linuxkpi (N16) and its virtio-net with virtio-win's NetKVM run by ndiskpi (N17), one stack with
//! an address on each, and a program of Linux (BusyBox's wget) and one of Windows (curl.exe, on
//! Wine) downloading through them at the same time, under one law and one immune system, from the
//! sealed disk. The steps are /usr/share/helix/n18-steps.sh, as N15's: every line they print goes
//! to the serial port, for n18.sh to judge and compare with Linux (N18.7).
//!
//! With n18.boot saying `sealed`, the boot of a disk whose 8139cp.ko kernel/n18.sh changed (N18.5):
//! that driver cannot be read past the seal and does not load, and the other card works.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use helix_immune::Level;

use crate::memory::{self, PAGE};
use crate::sched::{self, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh, text};
use crate::{files, immune, net, storage};

const MODULE: &[u8] = b"/usr/lib/helix/linux/8139cp.ko";
/// Ubuntu's 8139cp.ko of linux-modules-6.8.0-155-generic (tests_n16.rs).
const MODULE_SHA256: &[u8; 64] = b"401769e31a6ae9a9d4aadfeafefb620cb3be3d33bc2e737db8efd45565e6e489";
const NETKVM: &[u8] = b"/usr/lib/helix/windows/netkvm.sys";
/// virtio-win 0.1.302's NetKVM for Windows 10 on x86-64 (tests_n17.rs).
const NETKVM_SHA256: &[u8; 64] = b"d97f7017244cb73017dabfbd1a9648ecc8dc539da7312a31469a299ad6c39316";
/// The law of the boot (N18.3): one for both programs.
const LAW: &str = "no process can connect to port 25\nno process can read /etc/shadow";

pub fn boot() -> bool {
    files::get("n18.boot").is_some()
}

fn sealed_boot() -> bool {
    files::get("n18.boot").is_some_and(|(bytes, _)| bytes.starts_with(b"sealed"))
}

/// One step of n18-steps.sh: what it printed, each line to the serial port too, and its code.
fn step(args: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/n18-steps.sh {args}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-N18: {args}: {line}");
    }
    (out, ran.code() as i64)
}

/// The SHA-256 of a file of the sealed disk, in hex; None if the disk will not give it (the seal).
fn digest(path: &[u8]) -> Option<[u8; 64]> {
    let (frames, attributes, _) = storage::read_file(path).ok()?;
    let mut bytes = Vec::with_capacity(attributes.size as usize);
    for (i, &frame) in frames.iter().enumerate() {
        let n = (attributes.size as usize).saturating_sub(i * PAGE as usize).min(PAGE as usize);
        bytes.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
    }
    storage::drop_file(frames);
    Some(crate::sha256::hex(&crate::sha256::hash(&bytes)))
}

fn hex(d: &Option<[u8; 64]>) -> &str {
    d.as_ref().map_or("unreadable", |d| core::str::from_utf8(d).unwrap_or("?"))
}

fn dotted(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

/// The value after `prefix` on the first line of `out` that starts with it.
fn after<'a>(out: &'a str, prefix: &str) -> Option<&'a str> {
    out.lines().find_map(|l| l.strip_prefix(prefix)).map(str::trim)
}

/// One round of the two downloads: both ended well with the same SHA-256 (the machine outside
/// serves the same file on both networks; n18.sh checks it is that file's), and whether they
/// went on at the same time (from their N18-MEASURED times).
struct Round {
    wget: Option<String>,
    curl: Option<String>,
    overlap: bool,
}

impl Round {
    fn of(out: &str, label: &str) -> Round {
        let sum = |who: &str| {
            let failed = out.lines().any(|l| l.starts_with(&format!("N18 {label} {who} exit")));
            after(out, &format!("N18 {label} {who} sha256 ")).filter(|s| s.len() == 64 && !failed).map(String::from)
        };
        let times = |who: &str| -> Option<(f64, f64)> {
            let t = after(out, &format!("N18-MEASURED {label} {who} "))?;
            let mut w = t.split(' ').filter_map(|x| x.parse::<f64>().ok());
            Some((w.next()?, w.next()?))
        };
        let overlap = match (times("wget"), times("curl.exe")) {
            (Some((a0, a1)), Some((b0, b1))) => a0.max(b0) < a1.min(b1),
            _ => false,
        };
        Round { wget: sum("wget"), curl: sum("curl.exe"), overlap }
    }

    fn good(&self) -> bool {
        self.wget.is_some() && self.wget == self.curl
    }
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: N18: the unification, two foreign drivers and two programs at once (kernel/n18.sh)");
    immune::set_law(LAW).expect("the law parses");
    immune::stop(Personality::Helix);
    immune::stop(Personality::Linux);
    if let Err(why) = storage::start() {
        r.check("N18", 1, "the two drivers at once", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..24_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    if sealed_boot() {
        sealed(r);
        return;
    }

    // N18.1: the drivers on the sealed disk are the untouched ones.
    let (module, netkvm) = (digest(MODULE), digest(NETKVM));
    let untouched = module.as_ref() == Some(MODULE_SHA256) && netkvm.as_ref() == Some(NETKVM_SHA256);
    // N18.4: both engines learn from the start: the drivers' tasks (Hélix's) and the programs
    // (Linux's), as the first boot learns (learning.rs). Linux's with room for more than the
    // first boot's 2^19 calls: starting Wine alone takes most of those, and the first boot of
    // 2026-12-10 kept too little of wget's (busybox's) to know it.
    immune::learn_within(Personality::Helix, 8_192, 1 << 19);
    immune::learn_within(Personality::Linux, 8_192, 1 << 22);
    net::fail_after_set(0);
    if let Err(why) = net::start().and_then(|_| net::up()) {
        r.check("N18", 1, "the two drivers at once", false, format_args!("the network did not start: {why}"));
        return;
    }
    let cards = net::cards();
    let mut configs = [None, None];
    for _ in 0..24_000 {
        for (i, c) in configs.iter_mut().enumerate().take(cards) {
            if c.is_none() {
                *c = net::config_on(i);
            }
        }
        if configs.iter().take(cards).all(Option::is_some) {
            break;
        }
        wait_ticks(10);
    }
    let card = |i: usize| net::card(i);
    let names: Vec<&str> = (0..cards).filter_map(|i| card(i).map(|c| c.1)).collect();
    let running = (0..cards).all(|i| card(i).is_some_and(|c| sched::running(c.0)));
    for (i, c) in configs.iter().enumerate().take(cards) {
        match c {
            Some((ip, _, gw, _, _)) => kprintln!(
                "HELIX-N18: card {i}, driver {}: address {} gateway {}",
                card(i).map_or("?", |c| c.1),
                dotted(*ip),
                dotted(*gw)
            ),
            None => kprintln!("HELIX-N18: card {i}: no address (DHCP did not answer)"),
        }
    }
    let subnets: Vec<u8> = configs.iter().flatten().map(|c| c.0[2]).collect();
    let both_drivers = cards == 2 && names.contains(&"linuxkpi") && names.contains(&"ndiskpi");
    let addressed = subnets.len() == 2 && subnets[0] != subnets[1];
    r.check("N18", 1, "the two drivers at once", untouched && both_drivers && running && addressed, format_args!(
        "8139cp.ko {} ({}), netkvm.sys {} ({}); {cards} cards with {names:?}, both running ({}); an address of its own DHCP on each, subnets {subnets:?} ({})",
        hex(&module), ok(module.as_ref() == Some(MODULE_SHA256)), hex(&netkvm), ok(netkvm.as_ref() == Some(NETKVM_SHA256)),
        ok(running), ok(addressed)));
    kprintln!("N18 ready");

    // N18.2, learning: Wine's session, the downloads one after the other, then at once.
    let (wine, _) = step("wine");
    let (each, _) = step("each");
    let (both, _) = step("both");
    let (each, both) = (Round::of(&each, "each"), Round::of(&both, "both"));
    r.check("N18", 2, "the two programs at once, unmodified", each.good() && both.good() && both.overlap, format_args!(
        "curl.exe on Wine: {}; one after the other: wget {:?}, curl.exe {:?}; at once: wget {:?}, curl.exe {:?}, overlapping in time ({}); n18.sh checks each SHA-256 against the file served and each card's capture",
        after(&wine, "N18 ").unwrap_or("nothing said"), each.wget, each.curl, both.wget, both.curl, ok(both.overlap)));

    // N18.3: the same law, while the engines still learn: the kernel refuses, the programs are told.
    let blocks = immune::LAW_BLOCKS.load(core::sync::atomic::Ordering::Relaxed);
    let (law, _) = step("law");
    let blocked = immune::LAW_BLOCKS.load(core::sync::atomic::Ordering::Relaxed) - blocks;
    let said = |prefix: &str| law.lines().find(|l| l.starts_with(prefix)).unwrap_or("no line");
    let (nc, curl25, shadow) = (
        said("N18-HELIX law wget's card, port 25:"),
        said("N18-HELIX law curl.exe's card, port 25:"),
        said("N18-HELIX law /etc/shadow:"),
    );
    let refused = !nc.contains("exit 0") && !curl25.contains("exit 0") && shadow.contains(", 0 bytes");
    r.check(
        "N18",
        3,
        "the same law",
        blocked >= 3 && refused,
        format_args!("rules {LAW:?}: {blocked} block(s) told in the kernel; {nc}; {curl25}; {shadow}"),
    );

    // N18.4: trained on what they saw, the engines watch the two downloads again: each program and
    // each driver judged by its own model, and nobody above log.
    let helix = immune::watch_from(Personality::Helix, &crate::learning::settings(), 200);
    let linux = immune::watch_from(Personality::Linux, &crate::learning::settings(), 200);
    let known: Vec<(&str, bool)> = [
        (Personality::Helix, "linuxkpi"),
        (Personality::Helix, "ndiskpi"),
        (Personality::Linux, "busybox"),
        (Personality::Linux, "wine64"),
    ]
    .iter()
    .map(|&(p, name)| (name, immune::knows(p, name)))
    .collect();
    kprintln!("HELIX-N18: what Linux's engine learned, program by program: {:?}", immune::programs(Personality::Linux));
    let (watched, _) = step("both watched");
    let watched = Round::of(&watched, "watched");
    let above: Vec<(u64, Level)> = immune::levels().into_iter().filter(|&(_, l)| l > Level::Log).collect();
    immune::stop(Personality::Helix);
    immune::stop(Personality::Linux);
    let calm = helix.is_ok() && linux.is_ok() && known.iter().all(|&(_, k)| k) && above.is_empty();

    // N18.4, the rest: NetKVM's driver trespasses in the middle of its download (FAIL_AFTER, as R1
    // of N15) and the kernel stops it and starts it again; wget's download, by the other card,
    // goes on without a cut, and curl.exe's next one is whole.
    let windows = (0..cards).find(|&i| card(i).is_some_and(|c| c.1 == "ndiskpi")).unwrap_or(0);
    let restarts = card(windows).map_or(0, |c| c.2);
    let told = net::fail_after_now_on(windows, 2000);
    kprintln!("HELIX-N18: card {windows}'s driver (ndiskpi) is told to stop after 2000 more frames ({told})");
    let (cut, _) = step("both cut");
    let cut = Round::of(&cut, "cut");
    let (again, _) = step("each again");
    let again = Round::of(&again, "again");
    let after_cut = card(windows);
    let restarted = after_cut.is_some_and(|c| c.2 > restarts);
    let uncut = cut.wget.is_some() && cut.wget == each.wget;
    r.check("N18", 4, "the same immune system", calm && restarted && uncut && again.good(), format_args!(
        "trained (Hélix's {:?}, Linux's {:?}); judged by their own model: {known:?}; while watching the two downloads (both well: {}), above log: {above:?}; ndiskpi stopped mid-download and started again ({restarted}, last ended {:?}); wget's download by the other card whole meanwhile ({}); curl.exe's next one whole ({})",
        helix, linux, ok(watched.good()), after_cut.and_then(|c| c.3), ok(uncut), ok(again.good())));
    step("end");
}

/// N18.5: the boot of a disk with a byte of 8139cp.ko changed. The seal does not let it be read,
/// so linuxkpi has no driver to load; NetKVM's card works all the same.
fn sealed(r: &mut Report) {
    let (module, netkvm) = (digest(MODULE), digest(NETKVM));
    if let Err(why) = net::start().and_then(|_| net::up()) {
        r.check("N18", 5, "sealed", false, format_args!("the network did not start: {why}"));
        return;
    }
    let cards = net::cards();
    let names: Vec<&str> = (0..cards).filter_map(|i| net::card(i).map(|c| c.1)).collect();
    let mut config = None;
    for _ in 0..24_000 {
        config = net::config_on(0);
        if config.is_some() {
            break;
        }
        wait_ticks(10);
    }
    let _ = step("wine");
    let (windows, _) = step("windows");
    let sum = after(&windows, "N18 windows curl.exe sha256 ").filter(|s| s.len() == 64);
    let failed = windows.lines().any(|l| l.starts_with("N18 windows curl.exe exit"));
    step("end");
    let refused = module.is_none() && netkvm.as_ref() == Some(NETKVM_SHA256);
    let only_netkvm = names == ["ndiskpi"];
    let works = config.is_some() && sum.is_some() && !failed;
    r.check("N18", 5, "sealed", refused && only_netkvm && works, format_args!(
        "8139cp.ko changed on the disk: {} ({}); netkvm.sys {}; the cards with a driver: {names:?} ({}); NetKVM's card has an address ({}) and curl.exe's download through it: {sum:?} ({})",
        hex(&module), ok(module.is_none()), hex(&netkvm), ok(only_netkvm), ok(config.is_some()), ok(works)));
}
