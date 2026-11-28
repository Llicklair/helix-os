//! The boot test of F1.2, F1.3 and T1.3 (docs/ampliacion.md, F1 and T1): the person's files and
//! terminal on Hélix, in the two system boots (startup.rs) kernel/f1.sh makes of one data volume
//! (with /home/ana, and /home/helix with a file of his), with `system.boot` and the test file
//! f1.boot, which says which. QEMU's virtio keyboard and QMP play the person (kernel/f1.py): ana
//! enters at the greeter when this test says so ("HELIX-F1: enter"), and uses her desktop while
//! the rest goes on. Then, as ana, ui/test/session_check.py talks to her session's serve.py as the
//! desktop's page does, with the session's key: boot 1 writes a note as Notas does and reads it
//! with `cat` in a terminal (F1.2), asks for what is outside her home (F1.3) and runs `id` (T1.3);
//! boot 2 reads the note again (F1.2). kernel/f1.sh compares the note's token between the boots.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::tests::Report;
use crate::tests_b1::{SESSIONS_LOG, kernel_text, out, relay, until};
use crate::tests_m7::ok;
use crate::{files, startup};

const ANA_LOG: &str = "/tmp/run-1001/session.log";
/// Where her session's serve.py writes its key (helix-session's --key-file).
const KEY: &str = "/tmp/run-1001/key.json";
/// session_check.py, as the disk has it, with her session's key; each order in a terminal may
/// take 180 s under the emulation.
const CHECK: &str =
    "/usr/bin/python3.12 /usr/share/helix/ui/test/session_check.py --key-file /tmp/run-1001/key.json --timeout 180";
/// How long the desktop may take to load, under QEMU with no KVM (N13).
const LOADS: u64 = 2400;

/// Which boot of kernel/f1.sh this is, if it is one.
pub fn boot() -> Option<u32> {
    let (text, _) = files::get("f1.boot")?;
    core::str::from_utf8(text).ok()?.trim().parse().ok()
}

/// What session_check.py says of `step`, run as ana; its lines go to the serial port too.
fn check(step: &str) -> Vec<String> {
    let said = out(&format!("/usr/bin/linux-check entra ana puerta-ana {CHECK} {step}"));
    // linux-check prints what the program said as a Rust string ({:?}): its lines are joined by
    // «\n», two characters.
    let lines: Vec<String> = said.split("\\n").flat_map(str::lines).map(String::from).collect();
    for line in &lines {
        kprintln!("HELIX-F1: {line}");
    }
    lines
}

/// Whether session_check.py said `name: PASS`.
fn passed(lines: &[String], name: &str) -> bool {
    let wanted = format!("{name}: PASS");
    lines.iter().any(|l| l.contains(&wanted))
}

pub fn run(r: &mut Report, boot: u32) {
    kprintln!(
        "HELIX-KERNEL: F1: boot {boot}: the person's files and terminal (docs/ampliacion.md, F1 and T1; kernel/f1.sh)"
    );
    let up = startup::bring_up();
    let (mut s, mut a) = (0, 0);
    let shown = up && until(LOADS, || relay(SESSIONS_LOG, &mut s, "HELIX-F1: sesiones: ").contains("greeter shown"));
    // The greeter's page asks for the people once it is shown: they are on it a moment after.
    until(60, || kernel_text(SESSIONS_LOG).contains("greeter: people"));
    kprintln!("HELIX-F1: enter");
    let started =
        shown && until(300, || relay(SESSIONS_LOG, &mut s, "HELIX-F1: sesiones: ").contains("session ana started"));
    let loaded = started
        && until(LOADS, || relay(ANA_LOG, &mut a, "HELIX-F1: ana: ").contains("shell loaded: http://127.0.0.1:8090/"));
    // Its key is written once serve.py started (before the page could load), never said here.
    let keyed = loaded && until(60, || kernel_text(KEY).contains("\"cookie\""));
    kprintln!(
        "HELIX-F1: her session started ({}), her desktop loaded ({}), its key there ({})",
        ok(started),
        ok(loaded),
        ok(keyed)
    );
    let run = |step: &str| if keyed { check(step) } else { Vec::new() };
    if boot == 1 {
        let wrote = run("write");
        let read = passed(&wrote, "F1.2 written and read by cat");
        r.check("F1", 2, "written and read by cat", read, format_args!(
            "session_check.py write: a note in ~/Documentos/f1.txt by /files/write, as Notas does, and `cat` of it in a terminal of T1 ({}); kernel/f1.sh compares its token with boot 2's",
            ok(read)));
        let outside = run("outside /home/helix/secreto.txt");
        let by_serve = passed(&outside, "F1.3 outside the home, refused by serve.py");
        let by_kernel = passed(&outside, "F1.3 another person's home, refused by the kernel");
        r.check("F1", 3, "each their own", by_serve && by_kernel, format_args!(
            "what is outside her home, refused by serve.py ({}); /home/helix/secreto.txt, refused by the kernel to `cat` in her terminal ({})",
            ok(by_serve), ok(by_kernel)));
        let id = run("id ana 1001");
        let hers = passed(&id, "T1.3 the session's person");
        r.check(
            "T1",
            3,
            "the session's person",
            hers,
            format_args!("`id` in a terminal of her desktop says uid=1001(ana) ({})", ok(hers)),
        );
    } else {
        let again = run("read");
        let there = passed(&again, "F1.2 still there in this boot");
        r.check("F1", 2, "still there in the next boot", there, format_args!(
            "session_check.py read: the note, by /files/read and by `cat` in a terminal ({}); kernel/f1.sh compares its token with boot 1's",
            ok(there)));
    }
    relay(SESSIONS_LOG, &mut s, "HELIX-F1: sesiones: ");
    relay(ANA_LOG, &mut a, "HELIX-F1: ana: ");
    kprintln!("HELIX-F1: done");
}
