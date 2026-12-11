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
//! - N21, the rescue (rescue.rs): its process reads both slots and their kernels, says which slot
//!   it writes (`into A|B`), and once the person approved, writes it as helix-update would, as a
//!   version no older than the newest on the disk, marked as the rescue's.
//!
//! The kernel reads no disk format: the state is the kernel's own (slots-protocol.rs), and the
//! slots' images and kernels are bytes it writes where it was told at installing.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, MESSAGE, Message};
use crate::sched::{self, Personality};
use crate::storage::block;
use crate::{immune, learning, memory, power, trap};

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

/// Hito N21: whether the loader started this kernel as the rescue, and what it found of each slot's
/// kernel (BootInfo::slot_kernels): set once, at boot.
static RESCUE: Global<Option<[u64; 2]>> = Global::new(None);

pub fn set_rescue(on: bool, slot_kernels: [u64; 2]) {
    without_interrupts(|| unsafe { *RESCUE.get() = on.then_some(slot_kernels) });
    if on {
        kprintln!("HELIX-KERNEL: slots: no slot had a try left or a kernel the loader could start: the rescue");
    }
}

/// Whether this kernel is the rescue.
pub fn rescue() -> bool {
    without_interrupts(|| unsafe { (*RESCUE.get()).is_some() })
}

/// N21: the rescue's process (its pid; 0: none yet), and the slot it writes (NONE until it says).
static RESCUER: AtomicU64 = AtomicU64::new(0);
static RESCUE_INTO: AtomicU8 = AtomicU8::new(protocol::NONE);

pub fn set_rescuer(pid: u64) {
    RESCUER.store(pid, Ordering::Relaxed);
}

/// Whether process `pid` is the rescue's.
pub fn rescuer(pid: u64) -> bool {
    pid != 0 && rescue() && RESCUER.load(Ordering::Relaxed) == pid
}

/// N21: the rescue's process says which slot it writes, before it asks the person.
pub fn rescue_into(pid: u64, slot: u8) -> Result<(), &'static str> {
    if !rescuer(pid) || slot > 1 {
        return Err("only the rescue says which slot it writes");
    }
    RESCUE_INTO.store(slot, Ordering::Relaxed);
    kprintln!("HELIX-KERNEL: slots: the rescue writes slot {}, if the person approves", letter(slot));
    Ok(())
}

/// The slot that is written: the one not in use; in the rescue, the one it said.
fn target() -> Option<u8> {
    if rescue() {
        let slot = RESCUE_INTO.load(Ordering::Relaxed);
        return (slot <= 1).then_some(slot);
    }
    booted().map(State::other)
}

/// The lines of /dev/helix/slots that say it is the rescue, and how the loader found each kernel.
fn describe_rescue() -> String {
    let Some(kernels) = without_interrupts(|| unsafe { *RESCUE.get() }) else { return String::new() };
    let said = |v: u64| match v {
        1 => "signed",
        2 => "refused",
        _ => "unchecked",
    };
    format!("rescue yes\nkernel-a {}\nkernel-b {}\n", said(kernels[0]), said(kernels[1]))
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

/// The slot not in use (N21: in the rescue, the one it writes): its part of the disk.
pub fn free_part() -> Option<(u64, u64)> {
    part_of(target()?)
}

/// N21: slot `slot`'s part of the disk: (first sector, sectors).
pub fn part_of(slot: u8) -> Option<(u64, u64)> {
    without_interrupts(|| unsafe { (*DISK.get()).as_ref().map(|d| d.slots[slot as usize & 1]) })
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
    let Some(s) = cached() else { return String::from("slots none\n") + &describe_secure() + &describe_rescue() };
    let booted_slot = booted();
    let mut out = format!(
        "slots 2\nbooted {}\ngood {}\nboot {}\ntries {}\ntries-a {}\ntries-b {}\nversion-a {}\nversion-b {}\nwell-a {}\nwell-b {}\n",
        booted_slot.map_or('-', letter),
        letter(s.good),
        letter(s.boot),
        booted_slot.map_or(0, |b| s.tries[b as usize]),
        s.tries[0],
        s.tries[1],
        s.versions[0],
        s.versions[1],
        s.well[0],
        s.well[1]
    );
    if s.from <= 1 {
        let (from, version) = (letter(s.from), s.versions[s.from as usize]);
        // N21: a version that came up well before and no longer does says so (`well`).
        let before = if s.well[s.from as usize] == version && version != 0 { " well" } else { "" };
        match s.last {
            protocol::last::ROLLED_BACK => out += &format!("rolled-back {from} {version}{before}\n"),
            protocol::last::REFUSED => out += &format!("refused {from} {version}\n"),
            _ => {}
        }
    }
    // N21: the version that runs, written by the rescue.
    if booted_slot.is_some_and(|b| s.rescued == b) {
        out += "rescued yes\n";
    }
    out += &describe_secure();
    out += &describe_rescue();
    // N21: each slot's room and its kernel's length, for the rescue to read them.
    for (i, l) in ['a', 'b'].iter().enumerate() {
        let part = part_of(i as u8).map_or(0, |p| p.1 * SECTOR);
        out += &format!("slot-bytes-{l} {part}\nkernel-bytes-{l} {}\n", s.kernels[i].bytes);
    }
    // For helix-update: the slot not in use (N21: in the rescue, the one it writes), and the room
    // it and its kernel have.
    if let (Some(into), Some((_, sectors))) = (target(), free_part()) {
        out += &format!(
            "into {}\nslot-bytes {}\nkernel-room {}\n",
            letter(into),
            sectors * SECTOR,
            s.kernels[into as usize].sectors * SECTOR
        );
    }
    out
}

/// At boot, on a disk with slots: which slot and version, its tries, and what the loader did.
pub fn tell() {
    let Some(slot) = booted() else { return };
    let Some(s) = read_state() else {
        kprintln!("HELIX-KERNEL: slots: booted from slot {}, but its state could not be read", letter(slot));
        return;
    };
    kprintln!(
        "HELIX-KERNEL: slots: booted from slot {} (version {}); the good one is {}, {} tries left after this one",
        letter(slot),
        s.versions[slot as usize],
        letter(s.good),
        s.tries[slot as usize]
    );
    if let Some((from, said)) = s.last_said().filter(|&(from, _)| from != slot) {
        kprintln!(
            "HELIX-KERNEL: slots: version {} (slot {}) {said}: on version {} (slot {}) by itself",
            s.versions[from as usize],
            letter(from),
            s.versions[slot as usize],
            letter(slot)
        );
    }
    if s.rescued == slot {
        kprintln!(
            "HELIX-KERNEL: slots: version {} was written into slot {} by the rescue",
            s.versions[slot as usize],
            letter(slot)
        );
    }
}

/// Whether the login screen is up and the immune system watches. On the machine's first boot it
/// learns by design, and only once a person has entered (learning.rs): there it comes up well while
/// learning, or a disk just installed would restart until the rescue if no one entered within the
/// deadline (found at integrating N21, docs/nucleo.md).
fn up_well() -> bool {
    let tasks = sched::tasks();
    let running = |name: &str| tasks.iter().any(|t| t.name == name && !t.ended && !t.frozen);
    let immune = immune::mode_name(Personality::Linux) == "watching" || learning::first_boot();
    SCREEN.iter().all(|n| running(n)) && immune
}

/// The system boot, on a slot: a kernel thread that marks it good once it came up well (N21: its
/// tries back, every boot), or restarts the machine (the loader has counted the try).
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
/// next boot is of it, with its tries. N21: in the rescue, into the slot it said, as a version no
/// older than the newest on the disk, and the state says the rescue wrote it.
pub fn written(version: u64, bytes: u64) -> Result<(), &'static str> {
    let into = target().ok_or("no slot to write")?;
    let mut s = read_state().ok_or("the state could not be read")?;
    if bytes == 0 || bytes > s.kernels[into as usize].sectors * SECTOR {
        return Err("the kernel does not fit its room");
    }
    match booted() {
        _ if rescue() => {
            if version < s.versions[0].max(s.versions[1]) {
                return Err("older than the newest version on the disk");
            }
        }
        Some(slot) if version <= s.versions[slot as usize] => return Err("not newer than the version that runs"),
        Some(_) => {}
        None => return Err("not booted from a slot"),
    }
    s.written(into, version, bytes);
    if rescue() {
        s.rescued = into;
    }
    write_state(&s)?;
    kprintln!(
        "HELIX-KERNEL: slots: version {version} written into slot {}, with {} tries{}",
        letter(into),
        protocol::TRIES,
        if rescue() {
            String::from(", by the rescue")
        } else {
            format!("; slot {} untouched", letter(State::other(into)))
        }
    );
    Ok(())
}

/// The room of the slot not in use's kernel (N21: in the rescue, the one it writes): (first disk
/// sector, sectors).
pub fn free_kernel() -> Option<(u64, u64)> {
    kernel_of(target()?)
}

/// N21: the room of slot `slot`'s kernel: (first disk sector, sectors).
pub fn kernel_of(slot: u8) -> Option<(u64, u64)> {
    let s = cached()?;
    let (esp_first, _) = esp()?;
    let k = s.kernels[slot as usize & 1];
    Some((esp_first + k.first, k.sectors))
}
