//! The boot test of D4 (docs/ampliacion.md): sound, QEMU's virtio-sound with what it plays in a
//! WAV file, in the boot kernel/d4.sh makes (the boot file d4.boot). The kernel starts the disk
//! and the sound card's driver, and runs `linux-check sonido`, the same program kernel/d4.sh's
//! Linux runs: its lines go to the serial port, for kernel/d4.sh to compare them with Linux's,
//! and the WAV with the signal it played. Then the sound server, helix-sound, with two helix-play
//! at once: kernel/d4.sh finds both signals, and their sum, in the WAV. Here: the driver, in ring
//! 3; a ROGUE one, stopped; what linux-check said; and that the players and the server ended well.

use alloc::string::String;

use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, sound, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Whether this is the boot of kernel/d4.sh.
pub fn boot() -> bool {
    files::get("d4.boot").is_some()
}

/// The server's part: two signals as WAV files, helix-sound by hand, the first helix-play, and
/// the second a second later, while the first plays; then the server, once it let the device go.
const SERVER: &str = r#"mkdir -p /tmp/helix
/usr/bin/linux-check onda a /tmp/d4-a.wav && /usr/bin/linux-check onda b /tmp/d4-b.wav || echo "HELIX-D4: no signals"
/usr/bin/helix-sound > /tmp/d4-sound.log 2>&1 &
s=$!
i=0; while [ ! -S /tmp/helix/sound.sock ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done
/usr/bin/helix-play /tmp/d4-a.wav > /tmp/d4-a.log 2>&1 &
pa=$!
sleep 1
/usr/bin/helix-play /tmp/d4-b.wav > /tmp/d4-b.log 2>&1
b=$?
wait $pa
a=$?
i=0; while ! grep -q drained /tmp/d4-sound.log && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done
kill $s
cat /tmp/d4-a.log /tmp/d4-b.log /tmp/d4-sound.log
echo "HELIX-D4: the players ended with $a and $b"
"#;

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: D4: sound (docs/ampliacion.md, kernel/d4.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("D4", 1, "the driver, outside", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    // A driver that touches the byte after its card's registers, first.
    let rogue = sound::rogue().map(sched::wait).unwrap_or(None);
    let rogue_stopped = matches!(rogue, Some(Ending::Stopped { vector: 14, .. }));
    let started = sound::start();
    let mut waited = 0;
    while sound::info().is_none() && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let info = sound::info();
    kprintln!("HELIX-D4: the driver {started:?}; its stream: {info:?}");
    let ring3 = started.as_ref().is_ok_and(|&d| sched::in_ring3(d)) && info.is_some();
    r.check("D4", 1, "the driver, outside", ring3 && rogue_stopped, format_args!(
        "virtio-snd, a task of ring 3, ready ({}); one that touched the byte after its card's registers: {rogue:?} ({})",
        ok(ring3), ok(rogue_stopped)));

    // linux-check sonido: its lines to the serial port, as they are, for kernel/d4.sh.
    let ran = sh("/usr/bin/linux-check sonido");
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    for line in said.lines() {
        kprintln!("{line}");
    }
    let played = said.contains("D4 wrote 98304 frames")
        && said.contains("D4 drain: 0")
        && said.contains("D4 a write after the device ran dry: -32")
        && said.contains("D4 end");
    r.check("D4", 2, "ALSA's device", played, format_args!(
        "linux-check sonido (exit {}) played its signal, drained it, and its write after the device ran dry gave EPIPE ({}); kernel/d4.sh compares its lines and the WAV with Linux's",
        ran.code(), ok(played)));

    // The sound server and two players at once.
    let ran = sh(SERVER);
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    for line in said.lines() {
        kprintln!("HELIX-D4: {line}");
    }
    let both = said.contains("the players ended with 0 and 0");
    let drained = said.contains("helix-sound: drained (0)");
    let underruns = said.contains("underruns: 0");
    r.check("D4", 3, "the sound server", both && drained, format_args!(
        "helix-sound and two helix-play at once: both ended well ({}); the server drained and let the device go ({}), with no underrun ({}); kernel/d4.sh finds both signals and their sum in the WAV",
        ok(both), ok(drained), ok(underruns)));
}
