//! The boot test of A3 (docs/ampliacion.md): installing programs of Ubuntu, in the boot
//! kernel/a3.sh makes (the boot file a3.boot), with the sealed disk, a data volume, QEMU's user
//! network with the test archive at 10.0.2.2:8080 (kernel/a3-archive.sh), its virtio keyboard and
//! QMP, which plays the person (kernel/a3.py) when the boot says `HELIX-A3: person <n> approve` (or
//! `reject`). On the boot partition, a3.hello is what hello says on Linux and a3.hashes the SHA-256
//! of hello and of its library, as the host worked them out.
//!
//! helix-get runs as ana, in the background (it waits for the person), and the boot reads what it
//! wrote. Before anything: with the network off, nothing goes out. Then A3.2 (a bad signature),
//! A3.3 (a changed package), A3.4 (rejected), A3.1 (approved, and hello runs) and A3.5 (removed):
//! after each but A3.1, ana's home is as it was.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_b1::kernel_text;
use crate::tests_m7::{ok, sh};
use crate::{approvals, files, immune, input, net, person, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
const ANA: &str = "/usr/bin/linux-check entra ana puerta-ana /usr/bin/busybox sh -c";
const GET: &str = "/usr/bin/helix-get";

/// Whether this boot is kernel/a3.sh's.
pub fn boot() -> bool {
    files::get("a3.boot").is_some()
}

/// A boot file's text.
fn boot_text(name: &str) -> String {
    files::get(name).map(|(t, _)| String::from_utf8_lossy(t).trim().to_string()).unwrap_or_default()
}

/// Waits at most `seconds` until `test` says yes: whether it did.
fn until(seconds: u64, mut test: impl FnMut() -> bool) -> bool {
    for _ in 0..seconds * 2 {
        if test() {
            return true;
        }
        wait_ticks(SECOND / 2);
    }
    test()
}

/// How many commands `start` started: each has its own files.
static STARTED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// `command`, as ana (her home and her ~/.local/bin first), in the background: what it writes goes
/// to /tmp/a3-<name>-<n>.out, and how it ended to /tmp/a3-<name>-<n>.code; that name.
fn start(name: &str, command: &str) -> String {
    let n = STARTED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let name = format!("{name}-{n}");
    sh(&format!(
        "{ANA} 'HOME=/home/ana; PATH=/home/ana/.local/bin:/usr/bin:/bin; export HOME PATH; ({command}) > /tmp/a3-{name}.out 2>&1; echo $? > /tmp/a3-{name}.code' > /dev/null 2>&1 &"
    ));
    name
}

/// What `start(name, ...)` wrote, once it ended (at most `seconds`): its status and its output,
/// both to the serial port too.
fn ended(name: &str, seconds: u64) -> (Option<i64>, String) {
    let path = format!("/tmp/a3-{name}.code");
    let done = until(seconds, || !kernel_text(&path).trim().is_empty());
    let out = kernel_text(&format!("/tmp/a3-{name}.out"));
    for line in out.lines() {
        kprintln!("HELIX-A3: [{name}] {line}");
    }
    let code = if done { kernel_text(&path).trim().parse().ok() } else { None };
    kprintln!("HELIX-A3: [{name}] ended: {code:?}");
    (code, out)
}

/// `command` as ana, and what it wrote, once it ended.
fn ana(name: &str, command: &str, seconds: u64) -> (Option<i64>, String) {
    let name = start(name, command);
    ended(&name, seconds)
}

/// The proposals' numbers whose title starts so, in the kernel's listing.
fn proposals(title: &str) -> Vec<u32> {
    let listing = String::from_utf8_lossy(&person::listing()).into_owned();
    listing
        .lines()
        .filter_map(|l| l.strip_prefix("proposal "))
        .filter_map(|l| {
            let (n, rest) = l.split_once(' ')?;
            rest.starts_with(title).then(|| n.parse().ok()).flatten()
        })
        .collect()
}

/// Proposal `id`'s block, as /dev/helix/proposals says it.
fn block(id: u32) -> String {
    let listing = String::from_utf8_lossy(&person::listing()).into_owned();
    let head = format!("proposal {id} ");
    let mut out = String::new();
    let mut inside = false;
    for line in listing.lines() {
        if line.starts_with(&head) {
            inside = true;
        }
        if inside {
            out.push_str(line);
            out.push('\n');
            if line == "end" {
                break;
            }
        }
    }
    out
}

/// Asks the person to decide on proposal `id` (kernel/a3.py presses Ctrl+Alt+H, A or R, and Esc),
/// and waits until they did: whether it is now as asked.
fn person_decides(id: u32, approve: bool) -> bool {
    kprintln!("HELIX-A3: person {id} {}", if approve { "approve" } else { "reject" });
    let wanted = if approve { "approved" } else { "rejected" };
    until(240, || block(id).lines().next().is_some_and(|l| l.ends_with(wanted)))
}

/// A new package proposal, after the `before` there were: its number.
fn new_package(before: usize, seconds: u64) -> Option<u32> {
    let mut found = None;
    until(seconds, || {
        found = proposals("package ").get(before).copied();
        found.is_some()
    });
    found
}

/// Ana's home, as `find` lists it.
fn home() -> String {
    let (_, out) = ana("home", "/usr/bin/busybox find /home/ana | /usr/bin/busybox sort", 120);
    out
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: A3: installing programs of Ubuntu (docs/ampliacion.md, kernel/a3.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("A3", 1, "installs", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let keyboards = input::start();
    until(30, || input::exists(0));
    // The network as the system has it (R1): started, and off until the person says.
    net::service();
    let told = until(60, || net::state().is_some());
    kprintln!(
        "HELIX-A3: input {keyboards:?}, the data volume: {}, the network told its state: {}",
        ok(storage::data_volume()),
        ok(told)
    );
    let hashes = boot_text("a3.hashes");
    let hello_sha = hashes.lines().find_map(|l| l.strip_prefix("hello ")).unwrap_or("").to_string();
    let lib_sha = hashes.lines().find_map(|l| l.strip_prefix("libsaludo ")).unwrap_or("").to_string();
    let linux_said = boot_text("a3.hello");
    let source = |m: &str| format!("deb [signed-by=/tmp/a3-key.gpg] http://10.0.2.2:8080/{m} noble main");

    // R9: with the network off, helix-get cannot reach the archive, says so, and nothing goes out.
    ana("lists", &format!("echo \"{}\" > /tmp/a3-bueno.list", source("bueno")), 120);
    let (code, out) = ana("off", &format!("{GET} --fuentes /tmp/a3-bueno.list instalar hello"), 600);
    let sent = net::state().map_or(u64::MAX, |s| s.tx_frames);
    let quiet = code.is_some_and(|c| c != 0) && out.contains("is the network on") && sent == 0;
    kprintln!("HELIX-A3: with the network off: helix-get said why ({}), frames sent {sent}", ok(quiet));

    // The person turns the network on.
    sh("printf 'network on\\nA3: the test archive is outside, at 10.0.2.2\\n' > /dev/helix/proposals");
    let on = match proposals("network on").first() {
        Some(&id) => person_decides(id, true) && until(120, || net::state().is_some_and(|s| s.address != [0; 4])),
        None => false,
    };
    let (_, out) = ana(
        "key",
        &format!(
            "/usr/bin/busybox wget -q -O /tmp/a3-key.gpg http://10.0.2.2:8080/key.gpg; echo \"{}\" > /tmp/a3-firma-mala.list; echo \"{}\" > /tmp/a3-deb-malo.list; /usr/bin/busybox wc -c < /tmp/a3-key.gpg",
            source("firma-mala"),
            source("deb-malo")
        ),
        300,
    );
    let keyed = out.trim().parse::<u64>().is_ok_and(|n| n > 0);
    kprintln!("HELIX-A3: the network on ({}), the test key fetched ({})", ok(on), ok(keyed));
    let before = home();

    // A3.2: a byte of InRelease's signed text changed: nothing is installed, and it says why.
    let (code, out) = ana("sig", &format!("{GET} --fuentes /tmp/a3-firma-mala.list instalar hello"), 900);
    let refused =
        code.is_some_and(|c| c != 0) && out.contains("signature is not good") && out.contains("BAD signature");
    let same = home() == before && proposals("package ").is_empty();
    r.check(
        "A3",
        2,
        "a bad signature",
        refused && same,
        format_args!(
            "gpgv refused InRelease and helix-get said so ({}); no proposal, and ana's home as it was ({})",
            ok(refused),
            ok(same)
        ),
    );

    // A3.3: a package whose SHA-256 is not the index's: nothing is installed.
    let (code, out) = ana("deb", &format!("{GET} --fuentes /tmp/a3-deb-malo.list instalar hello"), 900);
    let refused =
        code.is_some_and(|c| c != 0) && out.contains("signed index says") && out.contains("nothing is installed");
    let same = home() == before && proposals("package ").is_empty();
    r.check(
        "A3",
        3,
        "a changed package",
        refused && same,
        format_args!(
            "hello's package is not the one of the signed index, and helix-get said so ({}); no proposal, and ana's home as it was ({})",
            ok(refused),
            ok(same)
        ),
    );

    // A3.4: the person rejects it: nothing stays.
    let no = start("no", &format!("{GET} --fuentes /tmp/a3-bueno.list instalar hello"));
    let rejected = match new_package(0, 900) {
        Some(id) => person_decides(id, false),
        None => false,
    };
    let (code, out) = ended(&no, 300);
    let refused = rejected && code.is_some_and(|c| c != 0) && out.contains("rejected");
    let after = home();
    let same = after == before;
    let (_, runs) = ana("no-hello", "hello; echo exit $?", 120);
    let absent = !runs.contains("Hello, world!") && !runs.contains("exit 0");
    r.check(
        "A3",
        4,
        "without the person, nothing",
        refused && same && absent,
        format_args!(
            "the person rejected the proposal, and helix-get said so ({}); ana's home as it was ({}), and no hello ({})",
            ok(refused),
            ok(same),
            ok(absent)
        ),
    );
    if !same {
        for line in after.lines().filter(|l| !before.lines().any(|b| b == *l)) {
            kprintln!("HELIX-A3: left after A3.4: {line}");
        }
    }

    // A3.1: approved, hello says what it says on Linux, with its library.
    let yes = start("yes", &format!("{GET} --fuentes /tmp/a3-bueno.list instalar hello"));
    let proposal = new_package(1, 900);
    let text = proposal.map(block).unwrap_or_default();
    for line in text.lines() {
        kprintln!("HELIX-A3: {line}");
    }
    let hashed = !hello_sha.is_empty()
        && text.lines().any(|l| l.starts_with("text file hello ") && l.contains(&hello_sha))
        && text.lines().any(|l| l.starts_with("text file libsaludo1 ") && l.contains(&lib_sha));
    let approved = proposal.is_some_and(|id| person_decides(id, true));
    let (code, out) = ended(&yes, 300);
    let installed = approved && code == Some(0) && out.contains("installed hello");
    let (_, said) = ana("hello", "hello", 120);
    let same_as_linux = !linux_said.is_empty() && said.trim() == linux_said;
    let (_, more) = ana(
        "more",
        &format!(
            "{GET} lista; {GET} --fuentes /tmp/a3-bueno.list buscar \"GNU hello\"; /usr/bin/busybox cp /home/ana/.local/share/helix-get/apps/hello/usr/bin/hello /tmp/a3-hello-copy"
        ),
        600,
    );
    let listed = more.contains("hello 2.10-3build1helix1") && more.contains("libsaludo1 1.0-1 (it came with another)");
    r.check("A3", 1, "installs", installed && hashed && same_as_linux, format_args!(
        "the proposal had the SHA-256 of hello and of libsaludo.so.1 the host worked out ({}); approved, and helix-get installed it ({}); hello says {:?}, as on Linux ({}); helix-get lista and buscar say it ({})",
        ok(hashed), ok(installed), said.trim(), ok(same_as_linux), ok(listed)));

    // A3.5: removed: its files, its scripts and its approvals; ana's home as before A3.1.
    let (code, out) = ana("quit", &format!("{GET} quitar hello"), 600);
    let removed = code == Some(0) && out.contains("removed hello, libsaludo1");
    let after = home();
    let same = after == before;
    let (_, copy) = ana("copy", "/tmp/a3-hello-copy; echo exit $?", 120);
    let refused = copy.contains("Permission denied") && copy.contains("exit 126");
    let shas: Vec<[u8; 32]> = [&hello_sha, &lib_sha].iter().filter_map(|h| unhex(h)).collect();
    let forgotten = shas.len() == 2 && shas.iter().all(|s| !approvals::approved_now(s));
    // The list on the data volume, once the approvals' thread kept it.
    let kept = until(60, || {
        let disk = kernel_text("/home/.helix/programs");
        !disk.contains(&hello_sha) && !disk.contains(&lib_sha)
    });
    let forgets = proposals("forget ").len();
    r.check("A3", 5, "removed", removed && same && refused && forgotten && kept, format_args!(
        "helix-get quitar removed hello and libsaludo1 ({}); ana's home as before A3.1 ({}); a copy of hello made before does not run ({}): its approvals are gone, in memory ({}) and on the data volume ({}), {forgets} forget(s) said in /dev/helix/proposals",
        ok(removed), ok(same), ok(refused), ok(forgotten), ok(kept)));
    if !same {
        for line in after.lines().filter(|l| !before.lines().any(|b| b == *l)) {
            kprintln!("HELIX-A3: left after A3.5: {line}");
        }
    }
    // Not a criterion of A3, but R9's: with the network off, helix-get went nowhere and said why.
    r.check(
        "A3",
        6,
        "nothing out unasked",
        quiet,
        format_args!(
            "with the network off, helix-get said it could not reach the archive, and the card sent {sent} frames"
        ),
    );
    kprintln!("HELIX-A3: done");
}

/// A SHA-256 written in hexadecimal.
fn unhex(h: &str) -> Option<[u8; 32]> {
    if h.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(h.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}
