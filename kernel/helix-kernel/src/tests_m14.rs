//! Mejora 14 (docs/nucleo.md): the kernel on a real PC. So far:
//! - P5's part of the kernel: the internal disks, only read. The kernel finds each NVMe and
//!   AHCI controller on the PCI bus by its class, and starts its driver that only reads
//!   (`nvme-read`, `ahci-read`, in ring 3; D1's `nvme` and D6's `ahci` also write) with the
//!   device and a channel for its reports, as storage.rs starts `virtio-blk`. Each driver
//!   hashes each disk's first MiB, reads so many MiB more timed (P8) and ends; the kernel knows
//!   nothing of NVMe or ATA. Whether the hashes are the disks' is for the host to say
//!   (kernel/m14.sh in QEMU, against the images it gave; on the PC, against Linux before and
//!   after).
//! - On the way to P1, a line that is not a check yet (`M14.1-dev`): a minute of the kernel's
//!   ticks, against the RTC.
//! - On a boot from the stick (stick.boot): P2's refusal (M14.2) and P4's keyboard (M14.4).
//! - The PC's boot (real.boot with stick.boot, `real`): in one boot, what P1 to P6 ask.
//!
//! A boot with the boot file `m14-disks.boot` tests only the internal disks (kernel/m14.sh).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::ipc::{self, Cap, DEVICE, SEND};
use crate::linux::NS_PER_TICK;
use crate::sched::{self, Ending};
use crate::storage::block;
use crate::tests::Report;
use crate::{files, net, pci, programs, task, tests, timebase, trap};

/// The MiB of each disk read and timed, after its first MiB alone.
const TIMED_MIB: u64 = 64;

const NVME: [u8; 3] = [0x01, 0x08, 0x02];
const AHCI: [u8; 3] = [0x01, 0x06, 0x01];

pub fn disks_boot() -> bool {
    files::get("m14-disks.boot").is_some()
}

/// The PC's boot (kernel/real.sh; kernel/m14.sh boots the same stick in QEMU): its boot file
/// says what P6 downloads, "fetch URL SHA256".
pub fn real_boot() -> Option<String> {
    files::get("real.boot").map(|(f, _)| String::from_utf8_lossy(f).into_owned())
}

/// The PC's boot, after N1 (tests.rs): N2 and N3 (P1), N5, N6 and N11 on the stick's disk (P3),
/// the internal disks only read and a minute against the RTC (P5, P1), the stick's driver
/// refusing (P2), the network (P6), and last the keyboard (P4), which waits for a person. Then
/// the verdict saves the log on the stick and starts the PC again.
pub fn real(r: &mut Report, boot: &str) {
    kprintln!("HELIX-KERNEL: M14: the kernel on a real PC (docs/nucleo.md, mejora 14)");
    if sched::spawn_kernel("real watchdog", watchdog, 0, false).is_none() {
        kprintln!("HELIX-KERNEL: M14: no thread for the watchdog");
    }
    crate::tests2::run(r);
    crate::tests3::run(r);
    // As N4 does first in a normal boot (tests4.rs): N3's engine for Hélix tasks learned one
    // service, and the drivers that come next are not that: it would freeze them.
    crate::immune::stop(crate::sched::Personality::Helix);
    kprintln!("HELIX-KERNEL: immune: the engine for Hélix tasks stops here (N3 is done)");
    crate::tests5::run(r);
    crate::tests6::run(r);
    crate::tests11::run(r);
    disks(r);
    stick(r);
    network(r, boot);
    keyboard(r);
}

/// The PC's boot ends in this long, or the watchdog ends it.
const REAL_LIMIT_SECONDS: u64 = 1800;

/// The PC's boot that has not ended in REAL_LIMIT_SECONDS ends anyway: a FAIL, the log saved
/// if the stick still can be written, and the PC started again (P1). On the PC, a boot that
/// hangs would otherwise leave nothing saved and the PC on.
extern "sysv64" fn watchdog(_: u64) -> ! {
    tests::wait_ticks(REAL_LIMIT_SECONDS * 1_000_000_000 / NS_PER_TICK);
    kprintln!("HELIX-KERNEL: M14 watchdog: FAIL (the boot had not ended after {REAL_LIMIT_SECONDS} s)");
    kprintln!("HELIX-KERNEL: FAIL");
    let saved = crate::storage::save_log();
    kprintln!("log: the watchdog's save: {saved:?}");
    crate::arch::outl(0xf4, crate::arch::EXIT_FAIL);
    crate::power::reboot()
}

/// The host and the path of an http:// URL.
fn http(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("http://")?;
    let slash = rest.find('/')?;
    Some((&rest[..slash], &rest[slash..]))
}

fn dotted(a: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3])
}

/// P6: DHCP from whatever network the card is on (the router at home; QEMU's in kernel/m14.sh),
/// `ping` to its gateway, and `wget` of the file the boot file names, with its SHA-256. The
/// sealed disk is the same everywhere, so it has no /etc/resolv.conf for this network: the name
/// is asked of the DNS server DHCP gave (`nslookup`), and `wget` goes to that address with the
/// name in its Host header. The download is timed (P8).
fn network(r: &mut Report, boot: &str) {
    let mut words = boot.lines().find_map(|l| l.strip_prefix("fetch ")).unwrap_or("").split_whitespace();
    let (Some(url), Some(sha)) = (words.next(), words.next()) else {
        r.check("M14", 6, "the network", false, format_args!("real.boot does not say what to fetch"));
        return;
    };
    let Some((host, path)) = http(url) else {
        r.check("M14", 6, "the network", false, format_args!("not an http:// URL: {url}"));
        return;
    };
    if let Err(why) = net::start().and_then(|_| net::up()) {
        r.check("M14", 6, "the network", false, format_args!("the network did not start: {why}"));
        return;
    }
    let mut config = None;
    for _ in 0..60 {
        config = net::config();
        if config.is_some() {
            break;
        }
        tests::wait_ticks(1907 / 2);
    }
    let Some((address, _, gateway, dns, _)) = config else {
        r.check("M14", 6, "the network", false, format_args!("DHCP gave nothing in 30 s ({:?})", net::driver_name()));
        return;
    };
    let ping = crate::tests_m7::sh(&format!("/usr/bin/busybox ping -c 3 -W 5 {}", dotted(gateway)));
    let ping_out = String::from_utf8_lossy(&ping.stdout).into_owned();
    let pinged = ping_out.contains("3 packets transmitted, 3 packets received");
    // The name, if it is one, asked of DHCP's DNS server: the last address it says.
    let ip = if host.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b':') {
        String::from(host)
    } else {
        let asked = crate::tests_m7::sh(&format!("/usr/bin/busybox nslookup {host} {}", dotted(dns)));
        let said = String::from_utf8_lossy(&asked.stdout).into_owned();
        let after_name = said.split("Name:").nth(1).unwrap_or("");
        after_name
            .lines()
            .filter_map(|l| l.trim().strip_prefix("Address:"))
            .map(|a| String::from(a.trim()))
            .find(|a| a.contains('.'))
            .unwrap_or_default()
    };
    let t0 = trap::TICKS.load(core::sync::atomic::Ordering::Relaxed);
    let got = crate::tests_m7::sh(&format!(
        "/usr/bin/busybox wget -q -O /tmp/m14.download --header 'Host: {host}' 'http://{ip}{path}' && /usr/bin/sha256sum /tmp/m14.download"
    ));
    let ticks = trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) - t0;
    let sum = String::from_utf8_lossy(&got.stdout).split_whitespace().next().map(String::from).unwrap_or_default();
    let ms = ticks * NS_PER_TICK / 1_000_000;
    r.check(
        "M14",
        6,
        "the network",
        pinged && sum == sha,
        format_args!(
            "{} gave by DHCP {} (gateway {}, DNS {}); ping to the gateway: {}; {host} is {ip}; wget of {url}: SHA-256 {sum} ({}), in {ms} ms",
            net::driver_name().unwrap_or("?"),
            dotted(address),
            dotted(gateway),
            dotted(dns),
            ping_out.lines().find(|l| l.contains("packets")).unwrap_or("no answer"),
            if sum == sha { "right" } else { "WRONG" }
        ),
    );
}

/// What one driver did: how it ended, and its report for each disk.
struct Read {
    driver: &'static str,
    device: u16,
    ending: Option<Ending>,
    reports: Vec<block::Report>,
}

impl Read {
    fn ended_well(&self) -> bool {
        self.ending == Some(Ending::Exited(0)) && !self.reports.is_empty()
    }
}

/// Starts `program` for PCI device `device`, with the device and a channel for its reports,
/// waits for it to end, and takes its reports.
fn read(driver: &'static str, program: &'static [u8], device: u16) -> Result<Read, &'static str> {
    let reports = ipc::create().ok_or("no room for another channel")?;
    let caps = [Cap { channel: device, rights: DEVICE }, Cap { channel: reports, rights: SEND }];
    let id = task::spawn(driver, program, TIMED_MIB, false, &caps)?;
    let ending = sched::wait(id);
    let mut got = Vec::new();
    while let Some(m) = ipc::pop(reports) {
        if let Some(report) = block::read_report(&m.data[..m.len]) {
            got.push(report);
        }
    }
    Ok(Read { driver, device, ending, reports: got })
}

/// What a driver read, for a check's line; how many disks.
fn describe(detail: &mut String, read: &Read) -> usize {
    let (vendor, device) = pci::get(read.device).map_or((0, 0), |d| (d.vendor, d.device));
    let _ = write!(detail, "{} for {vendor:04x}:{device:04x} ended {:?}: ", read.driver, read.ending);
    for (i, report) in read.reports.iter().enumerate() {
        let _ = write!(
            detail,
            "disk {i}, its first MiB SHA-256 {} ({} cycles), then {} MiB in {} cycles; ",
            crate::tests_m7::hex(&report.sha256),
            report.cycles_8mib,
            report.bytes >> 20,
            report.cycles
        );
    }
    read.reports.len()
}

pub fn disks(r: &mut Report) {
    pci::init();
    let mut reads = Vec::new();
    let mut failed: Option<&'static str> = None;
    let nvme = pci::find_all_class(NVME).into_iter().map(|n| ("nvme-read", programs::NVME_READ, n));
    let ahci = pci::find_all_class(AHCI).into_iter().map(|n| ("ahci-read", programs::AHCI_READ, n));
    for (driver, program, n) in nvme.chain(ahci) {
        match read(driver, program, n) {
            Ok(read) => reads.push(read),
            Err(why) => failed = Some(why),
        }
    }
    let mut detail = String::new();
    let disks: usize = reads.iter().map(|read| describe(&mut detail, read)).sum();
    let ok = !reads.is_empty() && reads.iter().all(Read::ended_well) && failed.is_none();
    r.check(
        "M14",
        5,
        "the internal disks, only read",
        ok,
        format_args!(
            "{} controllers, {disks} disks: {detail}a driver that did not start: {}",
            reads.len(),
            failed.unwrap_or("none")
        ),
    );
    minute();
}

/// P2's test, on a boot from the stick: asked by the kernel to write outside the results on
/// the stick's third partition, its driver says no each time. The blocks: the protective MBR,
/// the GPT's header, the boot partition's first (kernel/stick.py puts it at 1 MiB), and one
/// past any stick's end. The host then finds the stick unchanged but for the results
/// (kernel/m14.sh).
pub fn stick(r: &mut Report) {
    let mut detail = String::new();
    let mut ok = true;
    for at in [0u64, 1, 2048, u32::MAX as u64] {
        let answer = crate::storage::ask_stick_to_write(at);
        ok &= answer == Some(block::status::READ_ONLY);
        let _ = write!(detail, "block {at}: {answer:?}; ");
    }
    r.check(
        "M14",
        2,
        "the stick's driver writes only the results",
        ok,
        format_args!("asked to write outside them, it answered (0xfd is no): {detail}kernel/m14.sh looks at the stick"),
    );
}

/// What P4 asks to be typed: letters and spaces only, which are in the same places on a
/// Spanish keyboard and an English one.
pub const PHRASE: &str = "hola desde helix";

/// P4, on a boot from the stick: the screen asks for PHRASE, and a Linux program reads it off
/// the USB keyboard, through `xhci` and /dev/input (`linux-check frase`, as N12 and D5 read
/// keys). On the PC Marcos types it; in QEMU, kernel/m14.sh, through QMP.
pub fn keyboard(r: &mut Report) {
    kprintln!("HELIX-KERNEL: M14.4 on the keyboard, type: {PHRASE} (then Enter)");
    let ran = crate::tests_m7::sh("/usr/bin/linux-check frase 600");
    let said = core::str::from_utf8(&ran.stdout).unwrap_or("?").trim_end();
    let wanted = alloc::format!("M14 frase: {PHRASE}");
    r.check(
        "M14",
        4,
        "the keyboard",
        said == wanted,
        format_args!(
            "`linux-check frase` ended {:?} and said {said:?}; asked for {PHRASE:?} (stderr {:?})",
            ran.ending,
            core::str::from_utf8(&ran.stderr).unwrap_or("?").trim_end()
        ),
    );
}

/// A minute of the kernel's ticks, from the start of an RTC second, against the RTC (P1: 59
/// to 61 of its seconds is a minute, with 1 s of margin): not a check yet.
fn minute() {
    let before = timebase::rtc_seconds();
    while timebase::rtc_seconds() == before {
        sched::sleep(1);
    }
    let (rtc0, tick0) = (timebase::rtc_seconds(), trap::TICKS.load(core::sync::atomic::Ordering::Relaxed));
    tests::wait_ticks(60_000_000_000_u64.div_ceil(NS_PER_TICK));
    let ticks = trap::TICKS.load(core::sync::atomic::Ordering::Relaxed) - tick0;
    let counted = (timebase::rtc_seconds() + 86_400 - rtc0) % 86_400;
    let (apic_hz, tsc_hz) = timebase::rates();
    kprintln!(
        "HELIX-KERNEL: M14.1-dev a minute of the kernel: {} ({ticks} ticks of {NS_PER_TICK} ns; the RTC counted {counted} s; the APIC timer measured at {apic_hz} Hz, the TSC at {tsc_hz} Hz; not a check yet)",
        if (59..=61).contains(&counted) { "PASS" } else { "FAIL" }
    );
}
