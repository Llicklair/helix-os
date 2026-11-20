//! The boot test of I1 (docs/ampliacion.md): the installer, in the two boots kernel/i1.sh makes
//! (the boot file i1.boot says which). QEMU's virtio keyboard and QMP play the person
//! (kernel/i1.py), when the boot says "HELIX-I1: reject N" or "HELIX-I1: approve N".
//! - Boot 1, the medium: the sealed disk, a data volume and an empty third disk (2 GiB, serial
//!   helix-destino). Nobody may open that disk; helix-install proposes `install 2`, the person
//!   rejects it, and nothing is written; it proposes again, the person approves, and it installs.
//!   The host reads the disk afterwards (I1.2: kernel/i1.py).
//! - Boot 2, the installed disk alone, with i1.boot added to its ESP: the volumes found by their
//!   partition types, the seal good, the first person's home theirs and 0700, and the person
//!   enters with their password (which needs U2). Then the system starts, for the screenshot of the
//!   login screen (I1.3, judged as L1 judges it).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::sched::Personality;
use crate::storage::protocol::{Request, SLOT_DATA, op};
use crate::tests::{Report, wait_ticks};
use crate::tests_b1::{SESSIONS_LOG, kernel_text, until};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, person, storage, system};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// The disk the test installs on (the third virtio-blk), its size, and who it installs for.
const TARGET: usize = 2;
const TARGET_BYTES: u64 = 2 << 30;
const USER: &str = "marcos";
const PASSWORD: &str = "puerta-marcos";
const UID: u32 = 1002;
/// How long the greeter may take to load, under QEMU with no KVM (N13, L1).
const LOADS: u64 = 2400;

/// Which boot of kernel/i1.sh this is, if it is one.
pub fn boot() -> Option<u32> {
    let (text, _) = files::get("i1.boot")?;
    core::str::from_utf8(text).ok()?.trim().parse().ok()
}

/// What `command` writes, out and error, as `sh -c` in a process the kernel starts (helix's), to
/// the serial port too.
fn out(command: &str) -> String {
    let ran = sh(command);
    let mut text = String::from_utf8_lossy(&ran.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&ran.stderr));
    for line in text.lines() {
        kprintln!("HELIX-I1: {line}");
    }
    text
}

/// The id of the newest proposal to install on disk `n` that is pending, once there is one (up
/// to `seconds`).
fn pending_install(n: usize, after: u32, seconds: u64) -> Option<u32> {
    let wanted = format!(" install {n} pending");
    for _ in 0..seconds * 2 {
        let listed = String::from_utf8_lossy(&person::listing()).into_owned();
        let found = listed
            .lines()
            .filter(|l| l.starts_with("proposal ") && l.ends_with(&wanted))
            .filter_map(|l| l.split(' ').nth(1)?.parse::<u32>().ok())
            .filter(|&id| id > after)
            .max();
        if found.is_some() {
            return found;
        }
        wait_ticks(SECOND / 2);
    }
    None
}

/// Proposal `id`'s state, once the person decided it (up to `seconds`).
fn decided(id: u32, seconds: u64) -> Option<person::State> {
    for _ in 0..seconds * 2 {
        if let Some((_, state)) = person::states().into_iter().find(|(i, s)| *i == id && *s != person::State::Pending) {
            return Some(state);
        }
        wait_ticks(SECOND / 2);
    }
    None
}

/// What helix-install wrote to `log` so far; its new lines go to the serial port.
fn follow(log: &str, said: &mut usize) -> String {
    let ran = sh(&format!("cat {log} 2>/dev/null"));
    let text = String::from_utf8_lossy(&ran.stdout).into_owned();
    for line in text.lines().skip(*said) {
        kprintln!("HELIX-I1: | {line}");
    }
    *said = text.lines().count();
    text
}

/// Waits for helix-install's last line in `log` (`I1 done`, `I1 rejected` or `I1 error`), up to
/// `seconds`: what it wrote.
fn finished(log: &str, seconds: u64) -> String {
    let mut said = 0;
    for _ in 0..seconds / 2 {
        let text = follow(log, &mut said);
        if text.lines().any(|l| l == "I1 done" || l == "I1 rejected" || l.starts_with("I1 error")) {
            return text;
        }
        wait_ticks(2 * SECOND);
    }
    follow(log, &mut said)
}

/// Whether a process other than the approved one may open disk `n` (BusyBox's dd, as helix).
fn others_refused(n: usize) -> bool {
    let tried = out(&format!("/usr/bin/busybox dd if=/dev/helix/disk/{n} of=/dev/null bs=512 count=1; echo exit $?"));
    tried.contains("Permission denied") && !tried.contains("exit 0")
}

fn install(log: &str, why: &str) {
    out(&format!(
        "echo {PASSWORD} | /usr/bin/helix-install {TARGET} --user {USER} --full-name Marcos --password-stdin \
         --why '{why}' > {log} 2>&1 &"
    ));
}

pub fn run(r: &mut Report, boot: u32) {
    kprintln!("HELIX-KERNEL: I1: the installer, boot {boot} (docs/ampliacion.md, kernel/i1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("I1", 1, "without the person, nothing", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let keyboards = input::start();
    let mut waited = 0;
    while !input::exists(0) && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    kprintln!("HELIX-I1: input {keyboards:?}, the data volume: {}", ok(storage::data_volume()));
    if boot == 2 {
        installed(r);
    } else {
        medium(r);
    }
    kprintln!("HELIX-I1: done");
}

/// Boot 1: from the medium, onto the empty third disk.
fn medium(r: &mut Report) {
    let listed = out("cat /dev/helix/disks");
    let target = listed.lines().find(|l| l.starts_with(&format!("{TARGET} ")));
    let as_expected = target
        .is_some_and(|l| l.starts_with(&format!("{TARGET} free {TARGET_BYTES} empty ")) && l.contains("helix-destino"));
    let refused_before = others_refused(TARGET);

    // The person rejects the first proposal: the installer writes nothing.
    install("/tmp/i1-1.log", "I1, boot 1: to be rejected");
    let first = pending_install(TARGET, 0, 120);
    if let Some(id) = first {
        kprintln!("HELIX-I1: reject {id}");
    }
    let rejected = first.and_then(|id| decided(id, 600)) == Some(person::State::Rejected);
    let ended = finished("/tmp/i1-1.log", 120);
    let said_rejected = ended.lines().any(|l| l == "I1 rejected");
    kprintln!("HELIX-I1: rejected");
    r.check("I1", 1, "without the person, nothing", as_expected && refused_before && rejected && said_rejected, format_args!(
        "disk {TARGET} listed free and empty, {TARGET_BYTES} bytes, helix-destino ({}); another process may not open it ({}); the person rejected `install {TARGET}` ({}), and helix-install wrote nothing and said so ({}); the disk's SHA-256, unchanged, is the host's to say (kernel/i1.py)",
        ok(as_expected), ok(refused_before), ok(rejected), ok(said_rejected)));

    // The person approves the second: it installs, and still nobody else may open the disk.
    install("/tmp/i1-2.log", "I1, boot 1: to be approved");
    let second = pending_install(TARGET, first.unwrap_or(0), 120);
    if let Some(id) = second {
        kprintln!("HELIX-I1: approve {id}");
    }
    let approved = second.and_then(|id| decided(id, 600)) == Some(person::State::Approved);
    let refused_after = others_refused(TARGET);
    let ended = finished("/tmp/i1-2.log", 1800);
    let done = ended.lines().any(|l| l == "I1 done");
    let steps = ["I1 esp ", "I1 system ", "I1 data ", "I1 verify ", "I1 table"];
    let all_steps = steps.iter().all(|s| ended.lines().any(|l| l.starts_with(s)));
    r.check("I1", 2, "it installs", approved && refused_after && done && all_steps, format_args!(
        "approved by the person ({}); another process still may not open the disk ({}); helix-install wrote the ESP, the system, the data volume, checked the system and wrote the table ({}), and ended with `I1 done` ({}); what is on the disk is the host's to say (kernel/i1.py)",
        ok(approved), ok(refused_after), ok(all_steps), ok(done)));
}

/// What the file server of the system says of the seal (SEAL, fs-protocol.rs): whether the disk
/// matched it.
fn seal_matched() -> bool {
    let asked = Request {
        op: op::SEAL,
        slot: 0,
        tag: 0,
        handle: 0,
        position: 0,
        length: SLOT_DATA as u64,
        path: 0,
        confined: 0,
        cred: 0,
    };
    let Ok((n, slot)) = storage::call(asked, None) else { return false };
    let mut data = alloc::vec![0u8; n.max(0) as usize];
    storage::data(slot, 0, &mut data);
    storage::free(slot);
    data.len() >= 8 && u64::from_le_bytes(data[..8].try_into().unwrap()) == 1
}

/// Boot 2: the installed disk alone.
fn installed(r: &mut Report) {
    let parts = storage::parts();
    let by_type = parts.is_some_and(|[system, data]| system.1 > 0 && data.1 > 0) && storage::data_volume();
    let sealed = crate::seal::sealed() && seal_matched();
    let (verified, lines) = match storage::verify() {
        Ok((n, data)) => (n, String::from_utf8_lossy(&data).into_owned()),
        Err(why) => (-1, why.to_string()),
    };
    let bad: Vec<&str> = lines.lines().filter(|l| !l.ends_with(" ok")).collect();
    for line in &bad {
        kprintln!("HELIX-I1: VERIFY: {line}");
    }
    let all_good = verified > 0 && bad.is_empty();
    r.check("I1", 3, "it boots from the disk", by_type && sealed && all_good, format_args!(
        "the system and the data volume, found by their partition types: {parts:?} ({}); the seal holds on the system's partition ({}); VERIFY: {} files, all good ({})",
        ok(by_type), ok(sealed), lines.lines().count(), ok(all_good)));

    // The first person: their home, theirs and 0700; their account; and they enter.
    let home = out(&format!("/usr/bin/busybox ls -ldn /home/{USER}; /usr/bin/busybox cat /home/.helix/passwd"));
    let uid = UID.to_string();
    let theirs = home.lines().any(|l| {
        let fields: Vec<&str> = l.split_whitespace().collect();
        l.starts_with("drwx------") && fields.get(2) == Some(&uid.as_str()) && fields.get(3) == Some(&uid.as_str())
    });
    let account = home.lines().any(|l| l.starts_with(&format!("{USER}:x:{UID}:{UID}:")));
    let entered = out(&format!("/usr/bin/linux-check entra {USER} {PASSWORD} /usr/bin/busybox id"));
    let enters = entered.contains(&format!("uid={UID}"));
    r.check("I1", 4, "the first person", theirs && account && enters, format_args!(
        "/home/{USER} is {UID}'s and 0700 ({}); /home/.helix/passwd has the account ({}); `{USER}` enters with the password given to the installer ({}; needs U2's accounts on the data volume)",
        ok(theirs), ok(account), ok(enters)));

    // The system, for the login screen (I1.3), judged as L1.1 judges it: the greeter's line of
    // the people it shows, in the sessions' log. Then kernel/i1.py takes its picture. It starts
    // as the system boot starts it (startup.rs): the accounts, the consoles of the system's
    // account, and the manager with its desktop (chain 7: with `system::start` alone, no greeter).
    crate::accounts::start();
    crate::consoles::enable(crate::startup::SYSTEM_ACCOUNT);
    let started = match system::start_desktop() {
        Ok(_) => true,
        Err(why) => {
            kprintln!("HELIX-I1: the system did not start: {why}");
            false
        }
    };
    let shown = started && until(LOADS, || kernel_text(SESSIONS_LOG).contains("greeter shown"));
    until(60, || kernel_text(SESSIONS_LOG).contains("greeter: people"));
    let log = kernel_text(SESSIONS_LOG);
    let people = log.lines().rev().find(|l| l.contains("greeter: people")).unwrap_or("").to_string();
    let them = people.contains(&format!("{USER} (Marcos)")) && !people.contains("helix-system");
    r.check("I1", 3, "the login screen shows the first person", shown && them, format_args!(
        "the system up ({}), the greeter shown ({}); {people:?}: {USER} with their name, and not the system's account ({})",
        ok(started), ok(shown), ok(them)));
    kprintln!("HELIX-I1: screen");
    wait_ticks(30 * SECOND);
}
