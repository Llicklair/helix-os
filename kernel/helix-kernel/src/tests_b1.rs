//! The boot test of B1 (docs/ampliacion.md): the system boot (startup.rs), in the boots
//! kernel/b1.sh makes with `system.boot` and the test file b1.boot, which says which: `watch` (the
//! system as it boots, B1.1 and B1.2) or `no-desktop` (B1.3: nobody may claim console 1, so
//! helix-display cannot start). The kernel does what the system boot does, and says on the serial
//! port each change of the console in front and what helix-session says; kernel/b1.py takes the
//! screen's pictures by QMP and plays the person. Also the helpers of L1's and U2's tests, which
//! boot the same system.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{consoles, files, memory, sched, startup, storage};

/// About a second, in timer ticks.
pub const SECOND: u64 = 1_907;
/// helix-session's log (L1), and where helix-launch says why the desktop could not start (B1).
pub const SESSIONS_LOG: &str = "/tmp/helix/log/sesiones.log";
pub const FAILED: &str = "/tmp/helix/desktop.failed";

/// Which boot of kernel/b1.sh this is, if it is one.
pub fn boot() -> Option<String> {
    let (text, _) = files::get("b1.boot")?;
    Some(String::from_utf8_lossy(text).trim().into())
}

/// A whole file as the kernel reads it, whoever it is of (a test sees the logs of every
/// account); empty if it is not there.
pub fn kernel_text(path: &str) -> String {
    let Ok((frames, attributes, _)) = storage::read_file(path.as_bytes()) else { return String::new() };
    let mut bytes = Vec::with_capacity(attributes.size as usize);
    for (i, &frame) in frames.iter().enumerate() {
        let n = (attributes.size as usize).saturating_sub(i * 4096).min(4096);
        bytes.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
    }
    storage::drop_file(frames);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Waits at most `seconds` until `test` says yes: whether it did.
pub fn until(seconds: u64, mut test: impl FnMut() -> bool) -> bool {
    for _ in 0..seconds * 2 {
        if test() {
            return true;
        }
        wait_ticks(SECOND / 2);
    }
    test()
}

/// The lines of the log at `path` not said yet (`said` of them were), to the serial port behind
/// `prefix`; all of it.
pub fn relay(path: &str, said: &mut usize, prefix: &str) -> String {
    let text = kernel_text(path);
    for line in text.lines().skip(*said) {
        kprintln!("{prefix}{line}");
    }
    *said = text.lines().count().max(*said);
    text
}

/// The Linux processes that are there (not ended) of user `uid`: (process, program).
pub fn processes_of(uid: u32) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    sched::each_linux(|id, ended, t| {
        if !ended && id == t.pid && t.creds.uid == uid {
            out.push((t.pid, String::from_utf8_lossy(&t.exe).into_owned()));
        }
    });
    out
}

/// What `command` writes, as `sh -c` in a process the kernel starts (helix's).
pub fn out(command: &str) -> String {
    let ran = sh(command);
    let mut text = String::from_utf8_lossy(&ran.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&ran.stderr));
    text
}

pub fn run(r: &mut Report, mode: &str) {
    kprintln!("HELIX-KERNEL: B1: the system boot, {mode} (docs/ampliacion.md, kernel/b1.sh)");
    let no_desktop = mode == "no-desktop";
    if no_desktop {
        consoles::block(consoles::DESKTOP);
    }
    let up = startup::bring_up();
    // Every change of the console in front, and what helix-session says, until the person is done.
    let mut fronts = alloc::vec![consoles::front()];
    let mut said = 0;
    let mut greeter_at: Option<usize> = None;
    let mut ready = false;
    let mut done = false;
    for i in 0..3600 {
        let front = consoles::front();
        if fronts.last() != Some(&front) {
            kprintln!("HELIX-B1: front {front}");
            fronts.push(front);
        }
        let log = relay(SESSIONS_LOG, &mut said, "HELIX-B1: sesiones: ");
        if greeter_at.is_none() && log.contains("greeter shown") {
            greeter_at = Some(fronts.len());
            kprintln!("HELIX-B1: greeter shown");
        }
        let failed = !kernel_text(FAILED).is_empty();
        if !ready && ((!no_desktop && greeter_at.is_some()) || (no_desktop && front == consoles::TERMINAL && failed)) {
            kprintln!("HELIX-B1: ready");
            ready = true;
        }
        if ready && i % 5 == 0 && out("test -f /tmp/b1.done && echo yes").contains("yes") {
            done = true;
            break;
        }
        wait_ticks(SECOND);
    }
    let history: Vec<String> = fronts.iter().map(|f| format!("{f}")).collect();
    let history = history.join(" -> ");
    if no_desktop {
        let why = kernel_text(FAILED);
        for line in why.lines() {
            kprintln!("HELIX-B1: desktop.failed: {line}");
        }
        let fell = up && fronts.last() == Some(&consoles::TERMINAL) && !fronts.contains(&consoles::DESKTOP);
        let said_why = why.contains("pantalla") && why.contains("3 times");
        r.check("B1", 3, "if the desktop falls", fell && said_why && done, format_args!(
            "the consoles in front: {history}; the terminal in front without the desktop ({}); /tmp/helix/desktop.failed says the display ended 3 times ({}); the person read it on the screen and was done ({})",
            ok(fell), ok(said_why), ok(done)));
        return;
    }
    // B1.1: the desktop took the screen from the boot screen, and the greeter was shown, before
    // anything else came to the front.
    let first = fronts.get(1).copied();
    let boots_in = up && first == Some(consoles::DESKTOP) && greeter_at == Some(2);
    r.check("B1", 1, "it boots into the greeter", boots_in, format_args!(
        "the system up ({}); the consoles in front: {history}; the greeter shown while the desktop was the first in front ({})",
        ok(up), ok(boots_in)));
    // B1.2: then the terminal (Ctrl+Alt+F2) and the desktop again (Ctrl+Alt+F1); b1.py read them.
    let behind = fronts.windows(2).any(|w| w == [consoles::DESKTOP, consoles::TERMINAL])
        && fronts.windows(2).any(|w| w == [consoles::TERMINAL, consoles::DESKTOP]);
    r.check("B1", 2, "the console behind", behind && done, format_args!(
        "the terminal came to the front and the desktop back ({}); {} switches; the person was done ({}); kernel/b1.sh says what the screen showed",
        ok(behind), consoles::switches(), ok(done)));
}
