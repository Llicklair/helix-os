//! The boot tests of R2 and S2 (docs/ampliacion.md): the desktop's settings, on Hélix, through the
//! shell server (ui/serve.py) as the page uses it, with kernel/settings-check.py (Python, on the
//! disk at /usr/share/helix) doing its requests. The boot file settings.boot says which:
//!
//! - `r2` (kernel/r2.sh, with QEMU's user network on a virtio-net card, its virtio keyboard and
//!   QMP, which plays the person and pulls the cable, kernel/r2.py): R2.3, the button proposes, the
//!   person approves, and GET /network reaches `connected`; R2.2, GET /network and `linux-check
//!   red` with the cable and without it, their lines to the serial port for r2.py to compare;
//! - `s2` (kernel/s2.sh, with virtio-sound to a WAV): S2.4, «Acerca de» against /proc; S2.2, the
//!   bar's clock (GET /time) against BusyBox's `date` in the person's zone; S2.1, the volume at half
//!   and in silence, with what was played in the WAV for kernel/s2.py;
//! - `s2-poweroff` and `s2-reboot` (S2.3): POST /power, and the machine goes; kernel/s2.sh sees how,
//!   by QEMU's exit and QMP's event. Still on a minute later, the check fails.
//!
//! The kernel starts the disk, the keyboard and the system (helix-launch, the network off), and
//! serve.py as a program of user helix, without the kiosk.

use alloc::format;
use alloc::string::String;

use crate::sched::Personality;
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, net, person, storage, system};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// Python by its whole path: the kernel's sh has no /usr/bin in its PATH.
const CHECK: &str = "/usr/bin/python3.12 /usr/share/helix/settings-check.py";
/// serve.py as the session would start it, on its own port, with a state folder and a home.
const SERVE: &str = "mkdir -p /tmp/s2-state /tmp/s2-home && echo '{\"done\": true}' > /tmp/s2-state/setup.local.json \
  && /usr/bin/python3.12 -u /usr/share/helix/ui/serve.py --port 8090 --state-dir /tmp/s2-state --home /tmp/s2-home \
  > /tmp/s2-serve.log 2>&1 &";

/// Which boot of kernel/r2.sh or kernel/s2.sh this is, if it is one.
pub fn boot() -> Option<String> {
    let (text, _) = files::get("settings.boot")?;
    Some(String::from(core::str::from_utf8(text).ok()?.trim()))
}

fn until(seconds: u64, test: impl Fn() -> bool) -> bool {
    for _ in 0..seconds * 2 {
        if test() {
            return true;
        }
        wait_ticks(SECOND / 2);
    }
    test()
}

/// A script with BusyBox's sh: what it wrote, every line also to the serial port.
fn said(script: &str) -> String {
    let ran = sh(script);
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();
    for line in out.lines().chain(String::from_utf8_lossy(&ran.stderr).lines()) {
        kprintln!("HELIX-SETTINGS: | {line}");
    }
    out
}

/// The system, and the shell server answering; whether it does.
fn start(r: &mut Report, piece: &'static str) -> bool {
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check(piece, 1, "the start", false, format_args!("the disk did not start: {why}"));
        return false;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let keyboards = input::start();
    let started = system::start();
    let manager = until(60, || said("test -S /tmp/helix/launch.sock && echo yes").contains("yes"));
    said(SERVE);
    let serving = said(&format!("{CHECK} wait 300")).contains("serving");
    kprintln!(
        "HELIX-SETTINGS: input {keyboards:?}, the system {started:?}, helix-launch ({}), serve.py ({})",
        ok(manager),
        ok(serving)
    );
    if !serving {
        said("busybox tail -n 40 /tmp/s2-serve.log");
        r.check(piece, 1, "the start", false, format_args!("serve.py did not answer"));
    }
    serving
}

pub fn run(r: &mut Report, which: &str) {
    kprintln!("HELIX-KERNEL: settings: {which} (docs/ampliacion.md, R2 and S2)");
    match which {
        "r2" => r2(r),
        "s2" => s2(r),
        "s2-poweroff" | "s2-reboot" => power(r, &which[3..]),
        _ => r.check("S2", 0, "the boot file", false, format_args!("settings.boot says {which:?}")),
    }
}

fn r2(r: &mut Report) {
    if !start(r, "R2") {
        return;
    }
    let told = until(60, || net::state().is_some());
    // R2.3: off, the button proposes, the person approves, and it says connected.
    let before = said(&format!("{CHECK} network"));
    let posted = said(&format!("{CHECK} propose on"));
    kprintln!("HELIX-R2: approve 1");
    let approved = until(120, || String::from_utf8_lossy(&person::listing()).contains("network on approved"));
    let connected = said(&format!("{CHECK} until connected 90"));
    let fine = told
        && before.contains("\"state\": \"off\"")
        && posted.contains("\"proposal\": 1")
        && approved
        && connected.contains("\"state\": \"connected\"");
    r.check(
        "R2",
        3,
        "the button",
        fine,
        format_args!(
            "off before ({}), proposed from the desktop ({}), approved at the console ({}), and GET /network said connected ({})",
            ok(before.contains("\"state\": \"off\"")),
            ok(posted.contains("\"proposal\": 1")),
            ok(approved),
            ok(connected.contains("\"state\": \"connected\""))
        ),
    );
    // R2.2: the same as linux-check red, with the cable and without it (r2.py compares).
    said(&format!("{CHECK} network with; /usr/bin/linux-check red with"));
    kprintln!("HELIX-R2: unplug");
    let out = until(60, || net::state().is_some_and(|s| !s.link));
    said(&format!("{CHECK} until unplugged 30"));
    said(&format!("{CHECK} network without; /usr/bin/linux-check red without"));
    kprintln!("HELIX-R2: plug");
    let back = until(60, || net::state().is_some_and(|s| s.link));
    let again = said(&format!("{CHECK} until connected 60"));
    r.check(
        "R2",
        2,
        "the same as ip",
        out && back && again.contains("connected"),
        format_args!(
            "the cable out (seen: {}) and in (seen: {}), connected again ({}); kernel/r2.py compares GET /network with linux-check red",
            ok(out),
            ok(back),
            ok(again.contains("connected"))
        ),
    );
    kprintln!("HELIX-R2: done");
}

/// S2.1: through the desktop (POST /sound) at half, through helix-volume in silence, and back.
const SOUND: &str = "/usr/bin/linux-check onda a /tmp/s2-a.wav || echo 'S2 no signal'
CHECK volume 50
/usr/bin/helix-play /tmp/s2-a.wav
/usr/bin/helix-volume mute
/usr/bin/helix-play /tmp/s2-a.wav
CHECK volume 100
/usr/bin/helix-play /tmp/s2-a.wav
/usr/bin/helix-volume";

fn s2(r: &mut Report) {
    if !start(r, "S2") {
        return;
    }
    // S2.4: «Acerca de» against /proc (settings-check.py compares, once the volumes are known).
    let about = said(&format!("{CHECK} about 60"));
    r.check("S2", 4, "About", about.contains("S2.4 PASS"), format_args!("{}", about.lines().last().unwrap_or("")));

    // S2.2: the person's zone, kept in the home; the bar's clock and date in it, the same minute.
    said(&format!("{CHECK} zone Europe/Madrid"));
    let clock = said(&format!(
        "Z=$(cat /tmp/s2-home/.config/helix/timezone); TZ=$Z busybox date +'date %H:%M'; {CHECK} clock; TZ=$Z busybox date +'date %H:%M'"
    ));
    let lines: alloc::vec::Vec<&str> = clock.lines().collect();
    let shown = lines.iter().find_map(|l| l.strip_prefix("bar "));
    let dates: alloc::vec::Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("date ")).collect();
    let same = shown.is_some_and(|s| dates.contains(&s));
    r.check(
        "S2",
        2,
        "the time",
        same,
        format_args!("the bar's clock {shown:?}, date in the person's zone {dates:?} ({})", ok(same)),
    );

    // S2.1: kernel/s2.py finds the signal at half, then silence, then whole, in the WAV.
    let played = said(&SOUND.replace("CHECK", CHECK));
    let three = played.matches("144000 frames played").count() == 3;
    let told = played.contains("\"volume\": 50, \"muted\": false")
        && played.contains("volume 50 muted yes")
        && played.contains("volume 100 muted no");
    r.check(
        "S2",
        1,
        "the volume",
        three && told,
        format_args!(
            "three helix-play ended well ({}); at half by POST /sound, muted by helix-volume, at 100 again ({}); kernel/s2.py looks at the WAV",
            ok(three),
            ok(told)
        ),
    );
    kprintln!("HELIX-S2: done");
}

fn power(r: &mut Report, action: &str) {
    if !start(r, "S2") {
        return;
    }
    kprintln!("HELIX-S2: POST /power {action}");
    said(&format!("{CHECK} power {action}"));
    wait_ticks(60 * SECOND);
    r.check(
        "S2",
        3,
        "power from the desktop",
        false,
        format_args!("a minute after POST /power {action}, it is still on"),
    );
}
