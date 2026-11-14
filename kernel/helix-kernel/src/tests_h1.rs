//! The boot test of H1 (docs/ampliacion.md): sound on a PC's Intel HD Audio, QEMU's intel-hda with
//! its hda-output codec and what it plays in a WAV file, in the boot kernel/h1.sh makes (the boot
//! file h1.boot). The kernel starts the disk and the sound card's driver, hda, and runs
//! `linux-check sonido`, ALSA's device by its calls; then the sound server, helix-sound, with one
//! helix-play of `linux-check onda h1` (D4's signal a, then half a second of silence). kernel/h1.sh
//! finds the samples in the WAV, and compares them with what Linux's snd-hda-intel plays with
//! aplay. Here: the driver, hda, in ring 3; a ROGUE one, stopped; what linux-check said; and that
//! the player and the server ended well.

use alloc::string::String;

use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, sound, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Whether this is the boot of kernel/h1.sh.
pub fn boot() -> bool {
    files::get("h1.boot").is_some()
}

/// The server's part: the WAV, helix-sound by hand, and helix-play; then the server, once it
/// let the device go.
const SERVER: &str = r#"mkdir -p /tmp/helix
/usr/bin/linux-check onda h1 /tmp/h1.wav || echo "HELIX-H1: no signal"
/usr/bin/helix-sound > /tmp/h1-sound.log 2>&1 &
s=$!
i=0; while [ ! -S /tmp/helix/sound.sock ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done
/usr/bin/helix-play /tmp/h1.wav > /tmp/h1-play.log 2>&1
a=$?
i=0; while ! grep -q drained /tmp/h1-sound.log && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done
kill $s
cat /tmp/h1-play.log /tmp/h1-sound.log
echo "HELIX-H1: the player ended with $a"
"#;

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: H1: sound on HD Audio (docs/ampliacion.md, kernel/h1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("H1", 1, "the driver, outside", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    // A driver that touches the byte after its controller's registers, first.
    let rogue = sound::rogue().map(sched::wait).unwrap_or(None);
    let rogue_stopped = matches!(rogue, Some(Ending::Stopped { vector: 14, .. }));
    let started = sound::start();
    let mut waited = 0;
    while sound::info().is_none() && waited < 30 * SECOND && started.as_ref().is_ok_and(|&d| sched::running(d)) {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let info = sound::info();
    let driver = sound::driver();
    kprintln!("HELIX-H1: the driver {driver:?} {started:?}; its stream: {info:?}");
    let ring3 = started.as_ref().is_ok_and(|&d| sched::in_ring3(d)) && info.is_some() && driver == Some("hda");
    r.check("H1", 1, "the driver, outside", ring3 && rogue_stopped, format_args!(
        "hda, a task of ring 3, ready ({}); one that touched the byte after its controller's registers: {rogue:?} ({})",
        ok(ring3), ok(rogue_stopped)));
    if !ring3 {
        return;
    }

    // linux-check sonido on HD Audio: its lines to the serial port.
    let ran = sh("/usr/bin/linux-check sonido");
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    for line in said.lines() {
        kprintln!("HELIX-H1: {line}");
    }
    let played = said.contains("D4 wrote 98304 frames")
        && said.contains("D4 drain: 0")
        && said.contains("D4 a write after the device ran dry: -32")
        && said.contains("D4 end");
    r.check("H1", 1, "ALSA's device", played, format_args!(
        "linux-check sonido (exit {}) played its signal, drained it, and its write after the device ran dry gave EPIPE ({}); kernel/h1.sh says how much of its signal is in the WAV",
        ran.code(), ok(played)));

    // The sound server and a player.
    let ran = sh(SERVER);
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    for line in said.lines() {
        kprintln!("HELIX-H1: {line}");
    }
    let ended = said.contains("the player ended with 0");
    let drained = said.contains("helix-sound: drained (0)");
    let underruns = said.contains("underruns: 0");
    r.check("H1", 1, "the sound server", ended && drained, format_args!(
        "helix-sound and helix-play of /tmp/h1.wav: it ended well ({}); the server drained and let the device go ({}), with no underrun ({}); kernel/h1.sh finds the file's samples in the WAV",
        ok(ended), ok(drained), ok(underruns)));
}
