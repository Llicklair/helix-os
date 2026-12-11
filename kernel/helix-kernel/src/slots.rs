//! Hito N19 (docs/nucleo.md): the two slots of an installed disk, from the kernel's side.
//!
//! The loader (helix-boot) chose the slot by the state in sector 2 of the boot partition
//! (slots-protocol.rs) and says which in BootInfo. The disk's driver found two partitions of
//! Hélix's system type (gpt.rs: the first is slot A, the second B) and the boot partition, and
//! serves the kernel as its third client, the whole disk (block-protocol.rs, LAYOUT): the kernel
//! keeps to the state, the two slots' kernels and the slot not in use. Here:
//! - what happened is told at boot: which slot and version, and whether the loader went back
//!   from a version that did not come up well (on the serial port, and in /dev/helix/slots for
//!   «Acerca de este equipo»); N20: and whether Secure Boot was on, and whose key signed this
//!   kernel, or the loader refused a slot's kernel no key of the firmware's db signed;
//! - while the slot booted is not the good one, `watch_boot` decides whether it came up well:
//!   the login screen's tasks (helix-display, helix-session and helix-kiosk) running and the immune
//!   system watching, for half a minute, within ten minutes. Then the slot is the good one;
//!   otherwise the machine restarts, and the loader counts the try;
//! - helix-update, once the person approved its proposal `update N` (person.rs, disks.rs), writes
//!   the slot not in use and its kernel through /dev/helix/slot and /dev/helix/slot-kernel, and
//!   then the state, through /dev/helix/slots.
//!
//! The kernel reads no disk format: the state is the kernel's own (slots-protocol.rs), and the
//! slots' images and kernels are bytes it writes where it was told at installing.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, MESSAGE, Message};
use crate::sched::{self, Personality};
use crate::storage::block;
use crate::{immune, memory, power, trap};

#[allow(dead_code)]
pub mod protocol {
    include!("../../slots-protocol.rs");
}
use protocol::{State, letter};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
const SECTOR: u64 = block::SECTOR;
/// What booting well takes: the login screen's tasks running, and the immune system watching,
/// for this long, within DEADLINE of the start.
const STEADY: u64 = 30 * SECOND;
const DEADLINE: u64 = 600 * SECOND;
const SCREEN: [&str; 3] = ["helix-display", "helix-session", "helix-kiosk"];

/// The slot BootInfo said (1 A, 2 B), or 0.
static BOOTED: AtomicU64 = AtomicU64::new(0);
/// Hito N20: whether Secure Boot was on, and whose key signed this kernel (BootInfo's): set once,
/// at boot, before any other thread.
static SECURE: Global<Option<String>> = Global::new(None);

/// The system disk's parts and how the kernel reaches its driver, once storage found two slots.
#[derive(Clone)]
struct Disk {
    to_driver: u16,
    reports: u16,
    /// The boot partition and the two slots: (first sector, sectors).
    esp: (u64, u64),
    slots: [(u64, u64); 2],
    /// The kernel's window, from its READY.
    window: Vec<u64>,
}

static DISK: Global<Option<Disk>> = Global::new(None);
/// The state as the kernel last read or wrote it: what a program's call reads (it cannot wait on
/// the disk), the kernel's threads keeping it fresh.
static CACHED: Global<Option<State>> = Global::new(None);
static TAG: AtomicU64 = AtomicU64::new(1);

pub fn set_booted(slot: u64) {
    BOOTED.store(slot, Ordering::Relaxed);
}

/// Hito N20: what the loader said of Secure Boot (BootInfo): on or off, and with it on, the common
/// name of the certificate whose key signed this kernel, empty for the loader's own.
pub fn set_secure(on: bool, signer: &[u8]) {
    let signer = String::from_utf8_lossy(signer).replace(['\n', '\r'], " ");
    without_interrupts(|| unsafe { *SECURE.get() = on.then_some(signer) });
    match (on, booted()) {
        (false, _) => kprintln!("HELIX-KERNEL: secure boot: off: nothing checked the loader nor this kernel"),
        (true, None) => kprintln!(
            "HELIX-KERNEL: secure boot: on: the firmware checked the loader against its db, and this kernel inside it"
        ),
        (true, Some(slot)) => kprintln!(
            "HELIX-KERNEL: secure boot: on: the firmware checked the loader against its db, and the loader the kernel of slot {}, signed by {}",
            letter(slot),
            secure_signer().unwrap_or_default()
        ),
    }
}

/// With Secure Boot on, whose key signed this kernel (empty for the loader's own); None with it off.
pub fn secure_signer() -> Option<String> {
    without_interrupts(|| unsafe { (*SECURE.get()).clone() })
}

/// The lines of /dev/helix/slots that say how this kernel was checked.
fn describe_secure() -> String {
    match secure_signer() {
        None => String::from("secure off\n"),
        Some(signer) if signer.is_empty() => String::from("secure on\nsigner loader\n"),
        Some(signer) => format!("secure on\nsigner {signer}\n"),
    }
}

/// The slot this kernel was loaded from: 0 for A, 1 for B; None from a medium.
pub fn booted() -> Option<u8> {
    match BOOTED.load(Ordering::Relaxed) {
        1 => Some(0),
        2 => Some(1),
        _ => None,
    }
}

/// storage.rs found two slots on the system's disk: the boot partition and the slots, and the
/// driver's channels (its requests, and the report channel it answers the kernel on).
pub fn found(to_driver: u16, reports: u16, esp: (u64, u64), slots: [(u64, u64); 2]) {
    let disk = Disk { to_driver, reports, esp, slots, window: Vec::new() };
    without_interrupts(|| unsafe { *DISK.get() = Some(disk) });
}

/// Whether the running system's disk has two slots.
pub fn present() -> bool {
    without_interrupts(|| unsafe { (*DISK.get()).is_some() })
}

/// The slot not in use: its part of the disk.
pub fn free_part() -> Option<(u64, u64)> {
    let slot = booted()?;
    without_interrupts(|| unsafe { (*DISK.get()).as_ref().map(|d| d.slots[State::other(slot) as usize]) })
}

/// The kernel's window (its pages), once the driver gave it; empty before.
pub fn window() -> Vec<u64> {
    take_window();
    without_interrupts(|| unsafe { (*DISK.get()).as_ref().map(|d| d.window.clone()).unwrap_or_default() })
}

/// The kernel's window comes in a READY on the report channel: taken, and anything else there put
/// back in its order (the self-test's report, answers to others).
fn take_window() {
    let Some(reports) = without_interrupts(|| unsafe { (*DISK.get()).as_ref().map(|d| d.reports) }) else { return };
    let mut others = Vec::new();
    while let Some(m) = ipc::pop(reports) {
        let grant = m.grant.map(ipc::take_grant);
        match (block::read_ready(&m.data[..m.len]), grant) {
            (Some(_), Some(g)) if g.count == block::WINDOW_PAGES as usize => {
                without_interrupts(|| unsafe {
                    if let Some(d) = (*DISK.get()).as_mut() {
                        for &f in &d.window {
                            memory::let_go(f);
                        }
                        d.window = g.frames[..g.count].to_vec();
                    }
                });
            }
            (_, Some(g)) => g.frames[..g.count].iter().for_each(|&f| memory::let_go(f)),
            _ => others.push(m),
        }
    }
    for m in others {
        ipc::push(reports, m);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Io {
    Read,
    Write,
    Flush,
}

/// A request of the kernel's to the system disk's driver, `sectors` sectors at disk sector
/// `sector`, through its window (what is written is there already; what is read is there after):
/// its status (0 done), within 60 s. From a kernel thread.
pub fn io(kind: Io, sector: u64, sectors: u64) -> Result<(), &'static str> {
    if window().is_empty() {
        return Err("the driver has given the kernel no window");
    }
    let Some((to_driver, reports)) =
        without_interrupts(|| unsafe { (*DISK.get()).as_ref().map(|d| (d.to_driver, d.reports)) })
    else {
        return Err("no slots on this disk");
    };
    if sectors > block::WINDOW_SECTORS {
        return Err("more than the window");
    }
    let tag = block::KERNEL_TAG | TAG.fetch_add(1, Ordering::Relaxed);
    let data = match kind {
        Io::Read => block::read_request(tag, sector, sectors),
        Io::Write => block::write_request(tag, sector, sectors),
        Io::Flush => block::flush_request(tag),
    };
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    if !ipc::push(to_driver, message) {
        return Err("the driver's queue is full");
    }
    sched::wake(to_driver);
    let until = trap::TICKS.load(Ordering::Relaxed) + 60 * SECOND;
    while trap::TICKS.load(Ordering::Relaxed) < until {
        let mut others = Vec::new();
        let mut answer = None;
        while let Some(m) = ipc::pop(reports) {
            match block::read_done(&m.data[..m.len]) {
                Some((t, status)) if t == tag => answer = Some(status),
                _ => others.push(m),
            }
        }
        for m in others {
            ipc::push(reports, m);
        }
        match answer {
            Some(0) => return Ok(()),
            Some(_) => return Err("the driver could not"),
            None => sched::sleep(1),
        }
    }
    Err("the driver did not answer in 60 s")
}

/// The window's first `n` bytes, or `bytes` into it.
fn window_bytes(n: usize) -> Vec<u8> {
    let frames = window();
    let mut out = Vec::with_capacity(n);
    for (i, &f) in frames.iter().enumerate() {
        let take = n.saturating_sub(i * 4096).min(4096);
        if take == 0 {
            break;
        }
        out.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(f), take) });
    }
    out
}

fn to_window(bytes: &[u8]) {
    for (i, &f) in window().iter().enumerate() {
        let from = i * 4096;
        if from >= bytes.len() {
            break;
        }
        let n = (bytes.len() - from).min(4096);
        unsafe { core::ptr::copy_nonoverlapping(bytes[from..].as_ptr(), memory::virt(f), n) };
    }
}

fn esp() -> Option<(u64, u64)> {
    without_interrupts(|| unsafe { (*DISK.get()).as_ref().map(|d| d.esp) })
}

/// The state, read from the disk (from a kernel thread).
pub fn read_state() -> Option<State> {
    let (first, _) = esp()?;
    io(Io::Read, first + protocol::STATE_SECTOR, 1).ok()?;
    let s = State::decode(&window_bytes(protocol::STATE_BYTES))?;
    without_interrupts(|| unsafe { *CACHED.get() = Some(s) });
    Some(s)
}

/// The state written, and on the disk itself (FLUSH) (from a kernel thread).
pub fn write_state(s: &State) -> Result<(), &'static str> {
    let (first, _) = esp().ok_or("no slots on this disk")?;
    to_window(&s.encode());
    io(Io::Write, first + protocol::STATE_SECTOR, 1)?;
    io(Io::Flush, 0, 0)?;
    without_interrupts(|| unsafe { *CACHED.get() = Some(*s) });
    Ok(())
}

fn cached() -> Option<State> {
    without_interrupts(|| unsafe { *CACHED.get() })
}

/// What the state says, a line each, for /dev/helix/slots (and «Acerca de este equipo»): as the
/// kernel last read it.
pub fn describe() -> String {
    let Some(s) = cached() else { return String::from("slots none\n") + &describe_secure() };
    let mut out = format!(
        "slots 2\nbooted {}\ngood {}\nboot {}\ntries {}\nversion-a {}\nversion-b {}\n",
        booted().map_or('-', letter),
        letter(s.good),
        letter(s.boot),
        s.tries,
        s.versions[0],
        s.versions[1]
    );
    if s.last == protocol::last::ROLLED_BACK && s.from <= 1 {
        out += &format!("rolled-back {} {}\n", letter(s.from), s.versions[s.from as usize]);
    }
    if s.last == protocol::last::REFUSED && s.from <= 1 {
        out += &format!("refused {} {}\n", letter(s.from), s.versions[s.from as usize]);
    }
    out += &describe_secure();
    // For helix-update: the slot not in use, and the room it and its kernel have.
    if let (Some(slot), Some((_, sectors))) = (booted(), free_part()) {
        let other = State::other(slot);
        out += &format!(
            "into {}\nslot-bytes {}\nkernel-room {}\n",
            letter(other),
            sectors * SECTOR,
            s.kernels[other as usize].sectors * SECTOR
        );
    }
    out
}

/// At boot, on a disk with slots: which slot and version, and what the loader did.
pub fn tell() {
    let Some(slot) = booted() else { return };
    let Some(s) = read_state() else {
        kprintln!("HELIX-KERNEL: slots: booted from slot {}, but its state could not be read", letter(slot));
        return;
    };
    kprintln!(
        "HELIX-KERNEL: slots: booted from slot {} (version {}); the good one is {}{}",
        letter(slot),
        s.versions[slot as usize],
        letter(s.good),
        if s.good != slot { format!(", {} tries left after this one", s.tries) } else { String::new() }
    );
    if s.last == protocol::last::ROLLED_BACK && s.from <= 1 {
        kprintln!(
            "HELIX-KERNEL: slots: version {} (slot {}) did not come up well in {} tries: back on version {} (slot {}) by itself",
            s.versions[s.from as usize],
            letter(s.from),
            protocol::TRIES,
            s.versions[slot as usize],
            letter(slot)
        );
    }
    if s.last == protocol::last::REFUSED && s.from <= 1 {
        kprintln!(
            "HELIX-KERNEL: slots: the kernel of version {} (slot {}) was not signed by a key of the firmware's db: the loader did not start it, and came back to version {} (slot {})",
            s.versions[s.from as usize],
            letter(s.from),
            s.versions[slot as usize],
            letter(slot)
        );
    }
}

/// Whether the login screen is up and the immune system watches.
fn up_well() -> bool {
    let tasks = sched::tasks();
    let running = |name: &str| tasks.iter().any(|t| t.name == name && !t.ended && !t.frozen);
    SCREEN.iter().all(|n| running(n)) && immune::mode_name(Personality::Linux) == "watching"
}

/// The system boot, on a slot that is not the good one yet: a kernel thread that marks it good
/// once it came up well, or restarts the machine (the loader counts the try).
pub fn watch_boot() {
    if booted().is_none() || !present() {
        return;
    }
    if sched::spawn_kernel("slots", watcher, 0, false).is_none() {
        kprintln!("HELIX-KERNEL: slots: no thread to watch the boot");
    }
}

extern "sysv64" fn watcher(_: u64) -> ! {
    let slot = booted().unwrap_or(0);
    tell();
    let state = read_state();
    if state.is_some_and(|s| s.good == slot) {
        rest();
    }
    let start = trap::TICKS.load(Ordering::Relaxed);
    let mut since: Option<u64> = None;
    loop {
        let now = trap::TICKS.load(Ordering::Relaxed);
        if up_well() {
            let since = *since.get_or_insert(now);
            if now - since >= STEADY {
                break;
            }
        } else {
            since = None;
        }
        if now - start >= DEADLINE {
            kprintln!(
                "HELIX-KERNEL: slots: slot {} did not come up well in {} s (the login screen and the immune system watching): restarting",
                letter(slot),
                DEADLINE / SECOND
            );
            power::reboot();
        }
        sched::sleep(SECOND);
    }
    match read_state() {
        Some(mut s) => {
            let version = s.versions[slot as usize];
            s.came_up_well(slot);
            match write_state(&s) {
                Ok(()) => kprintln!(
                    "HELIX-KERNEL: slots: version {version} (slot {}) came up well: it is the good one",
                    letter(slot)
                ),
                Err(why) => kprintln!("HELIX-KERNEL: slots: version {version} came up well, but: {why}"),
            }
        }
        None => kprintln!("HELIX-KERNEL: slots: the state could not be read to mark the slot good"),
    }
    rest();
}

/// A kernel thread whose work is done stays, asleep (they are never ended).
fn rest() -> ! {
    loop {
        sched::sleep(3600 * SECOND);
    }
}

/// helix-update wrote version `version` into the slot not in use, its kernel `bytes` long: the
/// next boot is of it, with its tries.
pub fn written(version: u64, bytes: u64) -> Result<(), &'static str> {
    let slot = booted().ok_or("not booted from a slot")?;
    let mut s = read_state().ok_or("the state could not be read")?;
    let other = State::other(slot);
    if bytes == 0 || bytes > s.kernels[other as usize].sectors * SECTOR {
        return Err("the kernel does not fit its room");
    }
    if version <= s.versions[slot as usize] {
        return Err("not newer than the version that runs");
    }
    s.written(other, version, bytes);
    write_state(&s)?;
    kprintln!(
        "HELIX-KERNEL: slots: version {version} written into slot {}, with {} tries; slot {} untouched",
        letter(other),
        protocol::TRIES,
        letter(slot)
    );
    Ok(())
}

/// The room of the slot not in use's kernel: (first disk sector, sectors).
pub fn free_kernel() -> Option<(u64, u64)> {
    let slot = booted()?;
    let s = cached()?;
    let (esp_first, _) = esp()?;
    let k = s.kernels[State::other(slot) as usize];
    Some((esp_first + k.first, k.sectors))
}
