//! Not a test: a boot for development (kernel/wakes.sh, the boot file wakes.boot) that looks for
//! wakeups the kernel loses. It starts Hélix's desktop as hito N13 does
//! (/usr/share/helix/desktop.sh) and, every half second, looks at each Linux thread that waits in
//! a call: what it waits for, and whether that is there already (a descriptor ready for what it
//! asked, a futex word no longer the value it waited on). One that is so in two looks in a row,
//! still in the same call, lost its wakeup: it is said on the serial port. So are the desktop's
//! logs as they grow, and the keys as they reach the kernel and as programs take them, each line
//! with the kernel's time in milliseconds; and, for Z1.3 (docs/ampliacion.md), what the quick note
//! keeps when it changes. Nothing here passes or fails: kernel/z1.sh judges those lines.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::arch::without_interrupts;
use crate::sched::{self, Personality};
use crate::tests::wait_ticks;
use crate::tests_b1::kernel_text;
use crate::tests_m7::sh;
use crate::trap::TICKS;
use crate::{files, immune, input, linux, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

pub fn boot() -> bool {
    files::get("wakes.boot").is_some()
}

/// The kernel's time, in milliseconds.
pub fn ms() -> u64 {
    TICKS.load(Ordering::Relaxed) * 524_288 / 1_000_000
}

pub fn run() -> ! {
    kprintln!("HELIX-KERNEL: wakes: the desktop, and the threads that wait for what is there (kernel/wakes.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        kprintln!("WAKES the disk did not start: {why}");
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
    input::LOG_KEYS.store(true, Ordering::Relaxed);
    sched::spawn_kernel("wakes", watch, 0, false);
    kprintln!("WAKES ready: input {keyboards:?}");
    // The first boot's assistant done, as N13's steps do: the keys are for the quick note.
    sh("busybox mkdir -p /tmp/ui && echo '{\"done\": true}' > /tmp/ui/setup.local.json");
    sh("sh /usr/share/helix/desktop.sh > /tmp/desktop.out 2>&1 &");
    let logs = [
        ("/tmp/desktop.out", "desktop"),
        ("/tmp/desktop-serve.log", "serve"),
        ("/tmp/desktop-kiosk.log", "kiosk"),
        ("/tmp/desktop-display.log", "display"),
    ];
    let mut said = [0usize; 4];
    let mut note = String::new();
    let mut n: u64 = 0;
    loop {
        wait_ticks(SECOND / 4);
        n += 1;
        // Z1.3 (docs/ampliacion.md): what the quick note keeps, each quarter of a second, when it
        // changes; kernel/wakes.py times it from the burst of keys.
        let kept = quick_note(&kernel_text(VFS));
        if kept != note {
            kprintln!("WAKES {} note: \"{kept}\"", ms());
            note = kept;
        }
        if n % 4 != 0 {
            continue;
        }
        for (i, (path, tag)) in logs.iter().enumerate() {
            let text = kernel_text(path);
            let at = ms();
            for line in text.lines().skip(said[i]) {
                kprintln!("WAKES {at} {tag}: {line}");
            }
            said[i] = text.lines().count().max(said[i]);
        }
    }
}

/// The desktop's files, as its shell server keeps them (kernel/desktop.sh: --state-dir /tmp/ui).
const VFS: &str = "/tmp/ui/vfs.local.json";

/// The text of the desktop's quick note (ui/shell.js, QUICK_NOTE) in the files `json` of the shell
/// server, as the JSON has it (escaped); "" if it has none yet.
fn quick_note(json: &str) -> String {
    const KEY: &str = "\"Nota rápida.txt\": \"";
    let Some(at) = json.find(KEY) else { return String::new() };
    let rest = &json[at + KEY.len()..];
    let mut escaped = false;
    for (i, c) in rest.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return String::from(&rest[..i]);
        }
    }
    String::new()
}

/// Who had the CPU at the timer's ticks since the last time (`seen`): the threads that had it
/// most, and for the busiest Linux ones, the pages of code they were in.
fn profile(seen: &mut u64, at: u64) {
    let now = sched::SAMPLED.load(Ordering::Relaxed);
    let samples: Vec<(u64, u64)> = (*seen..now).filter_map(sched::sample).collect();
    *seen = now;
    if samples.is_empty() {
        return;
    }
    let mut by_thread: alloc::collections::BTreeMap<u64, u64> = alloc::collections::BTreeMap::new();
    for &(id, _) in &samples {
        *by_thread.entry(id).or_default() += 1;
    }
    let mut top: Vec<(u64, u64)> = by_thread.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1));
    let total = samples.len() as u64;
    let mut lines = Vec::new();
    for &(id, count) in top.iter().take(8) {
        let (name, calls, linux) = without_interrupts(|| sched::describe(id));
        let who = match &linux {
            Some((pid, thread)) => format!("{name}/{} (pid {pid})", String::from_utf8_lossy(thread)),
            None => String::from(name),
        };
        lines.push(format!("WAKES {at} cpu: {count} of {total} ticks: thread {id} {who}, {calls} calls so far"));
        if linux.is_some() && count * 10 >= total {
            let mut pages: alloc::collections::BTreeMap<u64, u64> = alloc::collections::BTreeMap::new();
            for &(t, rip) in &samples {
                if t == id {
                    *pages.entry(rip & !0xfff).or_default() += 1;
                }
            }
            let mut pages: Vec<(u64, u64)> = pages.into_iter().collect();
            pages.sort_by(|a, b| b.1.cmp(&a.1));
            let said: Vec<String> = pages.iter().take(10).map(|(p, c)| format!("{p:x}:{c}")).collect();
            lines.push(format!("WAKES {at} cpu at: thread {id}: {}", said.join(" ")));
        }
    }
    for line in lines {
        kprintln!("{line}");
    }
}

/// Every half second: each Linux thread that waits in a call, and whether what it waits for is
/// there; every 20 s, all of them.
extern "sysv64" fn watch(_: u64) -> ! {
    // The threads found waiting for something that was there, at the last look: (id, calls).
    let mut before: Vec<(u64, u64)> = Vec::new();
    let mut told: Vec<(u64, u64)> = Vec::new();
    let mut n: u64 = 0;
    sched::SAMPLING.store(true, Ordering::Relaxed);
    let mut seen = sched::SAMPLED.load(Ordering::Relaxed);
    loop {
        wait_ticks(SECOND / 2);
        n += 1;
        let at = ms();
        if n % 10 == 0 {
            profile(&mut seen, at);
        }
        let all = n % 40 == 0;
        let mut lines: Vec<String> = Vec::new();
        let mut now: Vec<(u64, u64)> = Vec::new();
        without_interrupts(|| {
            sched::each_waiting_linux(|id, name, calls, frame, p| {
                let (what, ready) = linux::waiting_for(p, frame);
                let thread = p.thread_name.as_deref().map(String::from_utf8_lossy).unwrap_or_default();
                if ready {
                    now.push((id, calls));
                    if before.contains(&(id, calls)) && !told.contains(&(id, calls)) {
                        told.push((id, calls));
                        lines.push(format!("WAKES {at} LOST: thread {id} {name}/{thread} (pid {}): {what}", p.pid));
                    }
                }
                if all {
                    lines.push(format!("WAKES {at} waits: thread {id} {name}/{thread} (pid {}): {what}", p.pid));
                }
            })
        });
        before = now;
        if told.len() > 4096 {
            told.clear();
        }
        for line in lines {
            kprintln!("{line}");
        }
    }
}
