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

use helix_immune::Settings;

use crate::sched::{Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{sh, text};
use crate::{files, immune, net, sockets, storage};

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
    // R6: the lab's rule about the network is the law. The Linux engine learns during the steps
    // and watches only during `law`, with floors no score reaches: there it acts on the law
    // alone, so that no step's own shell is frozen for being new (the other N12/N13 boots stop
    // the engines for that reason).
    immune::set_law("no process can connect to port 25").expect("the law parses");
    immune::stop(Personality::Helix);
    immune::learn(Personality::Linux);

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

    // R1, first: a driver that reads past its device's registers is stopped there (a page
    // fault), before the network starts. Later, the `restart` step: the driver is stopped in the
    // middle of a download, and the keeper starts it again.
    let rogue = net::rogue();
    let rogue_stopped = matches!(rogue, Ok(Some(Ending::Stopped { vector: 14, .. })));
    kprintln!("HELIX-N15: a ROGUE driver, before the network: {rogue:?}");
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

    // `refused` runs while the engine only learns (R6, the law alone: nc is told EACCES), `law`
    // while it watches (R6, isolated), and `local` uses 127.0.0.1 (R7, the in-kernel pipe).
    let steps = ["start", "client", "restart", "server", "refused", "law", "local", "end"];
    let mut said: Vec<String> = Vec::new();
    let mut codes: Vec<i64> = Vec::new();
    let mut local_connects = 0;
    for name in steps {
        let connects_before = sockets::LOCAL_CONNECTS.load(core::sync::atomic::Ordering::Relaxed);
        if name == "restart" {
            // Early in the step's first download: about 2000 frames sent is a few MiB in.
            let told = net::fail_after_now(2000);
            kprintln!("HELIX-N15: the driver is told to stop after 2000 more frames ({told})");
        }
        if name == "law" {
            let law_only = Settings { floor: [1.0e6; 4], ..Settings::default() };
            match immune::watch(Personality::Linux, &law_only) {
                Ok(traces) => kprintln!(
                    "HELIX-N15: the immune system watches during `law` ({traces} traces learned; it acts on the law alone)"
                ),
                Err(why) => kprintln!("HELIX-N15: the immune system could not watch: {why}"),
            }
        }
        let (out, code) = step(name);
        if name == "law" {
            immune::stop(Personality::Linux);
        }
        if name == "local" {
            local_connects = sockets::LOCAL_CONNECTS.load(core::sync::atomic::Ordering::Relaxed) - connects_before;
        }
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
    // And the process the law stopped is isolated (frozen, keeping the evidence), while the
    // connection to port 8000 goes through.
    let isolated = has("law port 25: state T");
    let through = has("law port 8000: nc exit 0");
    // Before that, with the law alone, nc is told: EACCES, which BusyBox says "Permission denied".
    let refused = said.iter().flat_map(|t| t.lines()).find(|l| l.starts_with("N15-HELIX refused port 25:"));
    let told = refused.is_some_and(|l| l.contains("nc exit 1") && l.contains("Permission denied"));
    // R7: `local`'s wget reached its httpd on 127.0.0.1 through the in-kernel pipe.
    let local = local_connects > 0 && has("N15 local sha256") && !has("N15 local exit");
    // R1: the second download of `restart`, after the driver was stopped and started again,
    // ends well (its SHA-256 is compared with Linux's by kernel/n15.sh).
    let again = has("N15 restart sha256") && !has("N15 restart exit");

    r.check("N15", 1, "the driver, outside and with only its device", rogue_stopped && restarts > 0 && again, format_args!(
        "a ROGUE driver stopped by a page fault: {rogue_stopped} ({rogue:?}); stopped in the middle of a download and started again {restarts} time(s), the last ended {last:?}; the next download ended well: {again}"));
    r.check("N15", 3, "the network", configured && steps_ok, format_args!(
        "DHCP configured the stack ({}); the steps start/client/restart/server/refused/law/local/end of n15-steps.sh ran and ended well ({}); client saw {}, server saw {}; kernel/n15.sh compares what they said with Linux and the capture with R5",
        configured, steps_ok, has("client"), has("server")));
    r.check("N15", 6, "under the law", blocked && told && isolated && through, format_args!(
        "with the rule \"no process can connect to port 25\" ({} block(s) told in the kernel): with the law alone, `refused`'s nc was told EACCES ({}: {:?}); with the immune system watching, `law`'s nc was isolated ({}); to port 8000 it connected ({})",
        immune::LAW_BLOCKS.load(core::sync::atomic::Ordering::Relaxed), told, refused.unwrap_or("no line"), isolated, through));
    r.check("N15", 7, "127.0.0.1 inside the kernel", local, format_args!(
        "`local`'s wget reached BusyBox's httpd on 127.0.0.1:8081 through the in-kernel pipe ({local_connects} connection(s)), and its download ended; kernel/n15.sh compares its SHA-256 with Linux and finds no frame of 127.0.0.0/8 on the wire"));
}
