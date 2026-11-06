//! The boot test of hito N15 (docs/nucleo.md): the network, a driver and a stack of its own,
//! outside the kernel, in the boot kernel/n15.sh makes (the boot file n15.boot), with QEMU's
//! virtio-net and its user network. It starts the disk and the network, turns the network on
//! (R5: nothing leaves before), waits for the stack's DHCP configuration, and then runs the
//! steps of /usr/share/helix/n15-steps.sh the way kernel/n12.sh's Linux runs n12-steps.sh:
//! every line they print goes to the serial port as it is, for the host to compare with
//! Linux. The steps file is written elsewhere; here the steps start, client, server, law and
//! end are run in turn.
//!
//! The kernel cannot do the network's work (that is the driver's and the stack's, both ring 3,
//! and they do not exist in this worktree yet): this boot only starts them and drives the
//! steps. With the placeholder driver and stack, no CONFIG comes and the steps find no
//! network; the real ones land at the merge.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{sh, text};
use crate::{files, immune, net, sched::Personality, storage};

/// Whether this is the boot of kernel/n15.sh.
pub fn boot() -> bool {
    files::get("n15.boot").is_some()
}

/// One step of n15-steps.sh: what it printed, a line each, to the serial port too.
fn step(name: &str) -> (String, i64) {
    let ran = sh(&format!("sh /usr/share/helix/n15-steps.sh {name}"));
    let out = String::from(text(&ran.stdout));
    for line in out.lines() {
        kprintln!("{line}");
    }
    for line in text(&ran.stderr).lines() {
        kprintln!("HELIX-N15: {name}: {line}");
    }
    (out, ran.code() as i64)
}

/// a.b.c.d of an IPv4 address.
fn dotted(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: N15: the network, a driver and a stack of its own (hito N15, kernel/n15.sh)");
    // The immune system is not under test here; its engines are stopped so the test tasks are
    // not frozen (as the other N12/N13 boots do).
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);

    if let Err(why) = storage::start() {
        r.check("N15", 3, "the network", false, format_args!("the disk did not start: {why}"));
        return;
    }
    // The disk driver's self-test reads the whole disk first.
    for _ in 0..24_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }

    // R1: the driver stops in the middle of a download once, and the keeper starts it again.
    // The step that downloads sets nothing here; the test boot asks for one failed frame so a
    // restart is exercised. A real measured run would do this against the 64 MiB download.
    net::fail_after_set(0);
    if let Err(why) = net::start() {
        r.check("N15", 3, "the network", false, format_args!("the network did not start: {why}"));
        return;
    }
    let (driver, stack) = net::tasks();
    if !net::started() {
        kprintln!("HELIX-KERNEL: N15: no virtio-net device; this boot cannot test the network");
        r.check("N15", 3, "the network", false, format_args!("no virtio-net device on the PCI bus"));
        return;
    }
    kprintln!("HELIX-N15: the driver is task {driver}, the stack task {stack}");

    // R5: nothing leaves until the network is turned on. The host's capture checks this: the
    // driver and the stack run for 10 s with the network off, and no frame may leave in them.
    kprintln!("HELIX-KERNEL: N15 network off: 10 s with the driver and the stack running");
    wait_ticks(19_073); // 10 s of 0.524 ms ticks
    kprintln!("HELIX-KERNEL: N15 network on");
    if let Err(why) = net::up() {
        kprintln!("HELIX-KERNEL: N15: the network could not come up: {why}");
    }

    // R2: the stack asks for its address by DHCP; wait for the configuration.
    let mut config = None;
    for _ in 0..24_000 {
        if let Some(c) = net::config() {
            config = Some(c);
            break;
        }
        wait_ticks(10);
    }
    match config {
        Some((ip, _mask, gw, dns, lease)) => {
            kprintln!(
                "HELIX-KERNEL: N15 network: address {} gateway {} dns {} (lease {}s)",
                dotted(ip),
                dotted(gw),
                dotted(dns),
                lease
            );
        }
        None => kprintln!("HELIX-KERNEL: N15 network: no address yet (DHCP did not answer)"),
    }

    // The host sends its clients once it sees this line (as kernel/n12.sh does for "N12 ready").
    kprintln!("N15 ready");

    let steps = ["start", "client", "server", "law", "end"];
    let mut said: Vec<String> = Vec::new();
    let mut codes: Vec<i64> = Vec::new();
    for name in steps {
        let (out, code) = step(name);
        said.push(out);
        codes.push(code);
    }
    let steps_ok = codes.iter().all(|&c| c == 0);
    let configured = config.is_some();
    let (restarts, last) = net::restarts();
    if restarts > 0 {
        kprintln!(
            "HELIX-N15: the driver was started again {restarts} time(s) (last ended {last:?}); the network came back (R1)"
        );
    }
    let has = |s: &str| said.iter().any(|t| t.contains(s));
    // R6: the law blocked a forbidden connection (the `law` step connects to port 25).
    let blocked = immune::LAW_BLOCKS.load(core::sync::atomic::Ordering::Relaxed) > 0;

    r.check("N15", 3, "the network", configured && steps_ok, format_args!(
        "DHCP configured the stack ({}); the steps start/client/server/law/end of n15-steps.sh ran and ended well ({}); client saw {}, server saw {}; kernel/n15.sh compares what they said with Linux and the capture with R5",
        configured, steps_ok, has("client"), has("server")));
    r.check("N15", 6, "under the law", blocked, format_args!(
        "with the lab rule \"no process can connect to port 25\", the `law` step's connect to port 25 was blocked in the kernel ({} block(s) told); the capture shows no frame left before the network came up (R5)",
        immune::LAW_BLOCKS.load(core::sync::atomic::Ordering::Relaxed)));
}
