//! B1 (docs/ampliacion.md): the screen and the input, one owner at a time, as Linux's virtual
//! terminals. Console 1 is the desktop (helix-display) and console 2 the terminal (helix-term);
//! each program claims its own with an ioctl of Hélix on its descriptor of /dev/fb0
//! (HELIX_CONSOLE_CLAIM; on Linux it is ENOTTY, and both go on). The kernel decides which one is
//! in front: 0 at first, its own boot screen (bootscreen.rs); console 1 when it first claims;
//! then whichever Ctrl+Alt+F1 or Ctrl+Alt+F2 brings (input.rs), or HELIX_CONSOLE_SHOW from the
//! system's account (helix-launch, when the desktop cannot start).
//!
//! - What a console behind draws never reaches the screen, whether it helps or not: the kernel
//!   maps one page of its own, which nobody sees, in place of each page of its mmap of /dev/fb0,
//!   and gives the framebuffer's back when it comes to the front (`memory::remap`).
//! - Only the console in front reads /dev/input: for any other there is nothing to read. What
//!   nobody read when the front changes is dropped.
//! - Both are told: poll of /dev/fb0 gives POLLPRI until the program asks HELIX_CONSOLE_STATE (1
//!   in front, 0 behind). The one in front draws everything again.
//! - Only the system's account opens /dev/fb0 and /dev/input/eventN.
//!
//! All of it only in the system boot (startup.rs calls `enable`): elsewhere a claim does nothing,
//! STATE says 1, and everything is as before B1 (K1, N12, N13 and the rest).

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::{input, memory, sched, screen};

pub const DESKTOP: u8 = 1;
pub const TERMINAL: u8 = 2;
/// The ioctls (Hélix's own, on /dev/fb0).
pub const CLAIM: u64 = 0x48c0;
pub const STATE: u64 = 0x48c1;
pub const SHOW: u64 = 0x48c2;

const EPERM: i64 = 1;
const ENOENT: i64 = 2;
const EBUSY: i64 = 16;
const EINVAL: i64 = 22;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SYSTEM_UID: AtomicU32 = AtomicU32::new(u32::MAX);
static FRONT: AtomicU8 = AtomicU8::new(0);
/// The consoles nobody may claim (a bit each): B1.3's test, the desktop that cannot start.
static BLOCKED: AtomicU8 = AtomicU8::new(0);
/// The page a console behind draws on.
static SINK: AtomicU64 = AtomicU64::new(0);
static SWITCHES: AtomicU64 = AtomicU64::new(0);

/// Who claimed each console (its process), and whether it has a change it was not told yet.
#[derive(Clone, Copy)]
struct Claim {
    pid: u64,
    changed: bool,
}

/// A process's mmap of /dev/fb0: where, how many pages, from which page of the framebuffer.
struct Mapping {
    pid: u64,
    start: u64,
    pages: u64,
    offset: u64,
}

static CLAIMS: Global<[Option<Claim>; 3]> = Global::new([None; 3]);
static MAPPINGS: Global<Vec<Mapping>> = Global::new(Vec::new());
/// The tasks waiting in a poll of /dev/fb0.
static WAITING: Global<Vec<u64>> = Global::new(Vec::new());

fn claims() -> &'static mut [Option<Claim>; 3] {
    unsafe { &mut *CLAIMS.get() }
}

fn mappings() -> &'static mut Vec<Mapping> {
    unsafe { &mut *MAPPINGS.get() }
}

fn alive(pid: u64) -> bool {
    sched::running(pid)
}

/// The system boot (startup.rs): consoles from now on, and the screen and the input only for
/// `system_uid`'s processes.
pub fn enable(system_uid: u32) {
    if SINK.load(Ordering::SeqCst) == 0
        && let Some(frame) = memory::alloc_frame()
    {
        unsafe { core::ptr::write_bytes(memory::virt(frame), 0, memory::PAGE as usize) };
        SINK.store(frame, Ordering::SeqCst);
    }
    SYSTEM_UID.store(system_uid, Ordering::SeqCst);
    ENABLED.store(true, Ordering::SeqCst);
    kprintln!("HELIX-KERNEL: consoles: on; the screen and the input are user {system_uid}'s");
}

/// B1.3's test: nobody may claim console `n`.
pub fn block(n: u8) {
    BLOCKED.fetch_or(1 << n, Ordering::SeqCst);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The console in front (0: the kernel's own, the boot screen), and how many times it changed.
pub fn front() -> u8 {
    FRONT.load(Ordering::SeqCst)
}

pub fn switches() -> u64 {
    SWITCHES.load(Ordering::SeqCst)
}

/// The process that claimed console `n`, if it is there.
pub fn claimant(n: u8) -> Option<u64> {
    without_interrupts(|| claims().get(n as usize).copied().flatten().map(|c| c.pid)).filter(|&pid| alive(pid))
}

/// Whether a process of effective uid `euid` may open /dev/fb0 or /dev/input/eventN.
pub fn may_open(euid: u32) -> bool {
    !enabled() || euid == SYSTEM_UID.load(Ordering::Relaxed)
}

/// Whether process `pid` may read the input now: the one in front only.
#[inline(always)]
pub fn may_read(pid: u64) -> bool {
    !enabled() || {
        let front = front();
        front != 0 && without_interrupts(|| claims()[front as usize].is_some_and(|c| c.pid == pid))
    }
}

/// Where process `pid`'s new mmap of /dev/fb0 goes: the framebuffer (None), or the page nobody
/// sees, if consoles are on and it is not the one in front.
pub fn sink_for(pid: u64) -> Option<u64> {
    if !enabled() {
        return None;
    }
    let front = front();
    let shown = front != 0 && without_interrupts(|| claims()[front as usize].is_some_and(|c| c.pid == pid));
    let sink = SINK.load(Ordering::SeqCst);
    (!shown && sink != 0).then_some(sink)
}

/// linux.rs mapped `pages` pages of the framebuffer, from page `offset`, at `start` for `pid`.
pub fn mapped(pid: u64, start: u64, pages: u64, offset: u64) {
    if !enabled() {
        return;
    }
    without_interrupts(|| {
        mappings().retain(|m| alive(m.pid));
        mappings().push(Mapping { pid, start, pages, offset });
    });
}

/// Process `pid`'s mappings of the framebuffer, to the screen if its console is in front and to
/// the page nobody sees if not. A page that is no longer the framebuffer's or that one is left.
fn place(pid: u64) {
    let (Some(fb), sink) = (screen::framebuffer(), SINK.load(Ordering::SeqCst)) else { return };
    if sink == 0 {
        return;
    }
    let Some(root) = sched::linux_of(pid).map(|t| t.root) else { return };
    let shown = sink_for(pid).is_none();
    let spans: Vec<(u64, u64, u64)> = without_interrupts(|| {
        mappings().iter().filter(|m| m.pid == pid).map(|m| (m.start, m.pages, m.offset)).collect()
    });
    for (start, pages, offset) in spans {
        for i in 0..pages {
            let va = start + i * memory::PAGE;
            let Some((frame, flags)) = memory::page(root, va) else { continue };
            let screen_frame = fb.base + offset + i * memory::PAGE;
            if frame != screen_frame && frame != sink {
                continue;
            }
            let to = if shown { screen_frame } else { sink };
            if frame != to {
                memory::remap(root, va, to, flags & !memory::PRESENT);
            }
        }
    }
}

/// Brings console `n` to the front, if a process has claimed it and is there: both are told, and
/// what nobody read of the input goes. False if nothing changed.
pub fn switch(n: u8) -> bool {
    if !enabled() || !(DESKTOP..=TERMINAL).contains(&n) || front() == n || claimant(n).is_none() {
        return false;
    }
    let old = FRONT.swap(n, Ordering::SeqCst);
    SWITCHES.fetch_add(1, Ordering::SeqCst);
    let pids: Vec<u64> = without_interrupts(|| {
        let mut out = Vec::new();
        for (i, c) in claims().iter_mut().enumerate() {
            if let Some(c) = c.as_mut()
                && (i as u8 == n || i as u8 == old)
            {
                c.changed = true;
                out.push(c.pid);
            }
        }
        out
    });
    // The one going behind first, so that nothing of it is ever over the one coming.
    for &pid in pids.iter().filter(|&&pid| Some(pid) != claimant(n)) {
        place(pid);
    }
    if let Some(pid) = claimant(n) {
        place(pid);
    }
    input::drop_unread();
    let waiting: Vec<u64> = without_interrupts(|| core::mem::take(unsafe { &mut *WAITING.get() }));
    for id in waiting {
        sched::wake_task(id);
    }
    kprintln!("HELIX-KERNEL: consoles: console {n} in front (it was {old})");
    true
}

/// Whether process `pid` has a change of its console it was not told yet (poll's POLLPRI).
pub fn changed(pid: u64) -> bool {
    enabled() && without_interrupts(|| claims().iter().flatten().any(|c| c.pid == pid && c.changed))
}

/// Task `id` waits in a poll of /dev/fb0.
pub fn wait(id: u64) {
    if enabled() {
        without_interrupts(|| {
            let w = unsafe { &mut *WAITING.get() };
            if !w.contains(&id) {
                w.push(id);
            }
        });
    }
}

/// HELIX_CONSOLE_CLAIM, STATE and SHOW, from process `pid` (effective uid `euid`), on its
/// descriptor of /dev/fb0.
pub fn ioctl(pid: u64, euid: u32, request: u64, arg: u64) -> i64 {
    match request {
        CLAIM if !(DESKTOP as u64..=TERMINAL as u64).contains(&arg) => -EINVAL,
        CLAIM if !enabled() => 0,
        CLAIM if BLOCKED.load(Ordering::SeqCst) & (1 << arg) != 0 => {
            kprintln!("HELIX-KERNEL: consoles: console {arg} may not be claimed (the test says so)");
            -EPERM
        }
        CLAIM => {
            let n = arg as u8;
            let taken = without_interrupts(|| claims()[n as usize]).filter(|c| c.pid != pid && alive(c.pid));
            if taken.is_some() {
                return -EBUSY;
            }
            without_interrupts(|| claims()[n as usize] = Some(Claim { pid, changed: false }));
            kprintln!("HELIX-KERNEL: consoles: console {n} is process {pid}'s");
            // The desktop takes the screen from the kernel's boot screen the first time.
            if n == DESKTOP && front() == 0 {
                crate::bootscreen::step(crate::bootscreen::STEPS, "the screen, helix-display's");
            }
            if !(n == DESKTOP && front() == 0 && switch(DESKTOP)) {
                place(pid);
            }
            0
        }
        STATE if !enabled() => 1,
        STATE => without_interrupts(|| {
            let front = front();
            for (i, c) in claims().iter_mut().enumerate() {
                if let Some(c) = c.as_mut()
                    && c.pid == pid
                {
                    c.changed = false;
                    return (i as u8 == front) as i64;
                }
            }
            0
        }),
        SHOW if !enabled() || euid != SYSTEM_UID.load(Ordering::Relaxed) => -EPERM,
        SHOW if !(DESKTOP as u64..=TERMINAL as u64).contains(&arg) => -EINVAL,
        SHOW => {
            if front() == arg as u8 || switch(arg as u8) {
                0
            } else {
                -ENOENT
            }
        }
        _ => -EINVAL,
    }
}
