//! ampliacion.md, I1: the disks, as programs see them, and the whole of one for the installer the
//! person approved.
//!
//! - /dev/helix/disks, anyone's to read: a line a disk, `<n> <role> <bytes> <found> <model>`. Its
//!   role: `system` or `data` (the running system's), or `free`. What it has, as its driver said
//!   (block-protocol.rs, PROBED): `empty`, `helix` (Hélix's partitions), `gpt`, `helixfs`,
//!   `other`, or `written` (the installer wrote to it since). Its model: for a virtio disk,
//!   "virtio-blk" and its serial number.
//! - /dev/helix/disk/N: disk N whole, with pread and pwrite (multiples of 512 bytes, 128 KiB a
//!   call at most) and fsync (FLUSH). Only the process whose proposal `install N` the person
//!   approved (person.rs) opens it, while it lives; a disk of the running system, never.
//! - /dev/helix/system: the running sealed system's own volume, byte for byte, read only, for that
//!   same process: its file server reads it for the kernel (fs-protocol.rs, RAW).
//! - /dev/helix/loader: the loader the medium booted, the boot file BOOTX64.EFI, for that process.
//!
//! The kernel reads no disk format: each free disk has a driver of its own whose only client is
//! the kernel, and what it has is what its driver said when it started. Its window comes in its
//! READY, which the kernel takes off the channel itself (ipc::pop), as storage.rs takes a driver's
//! report: nothing on the way of the messages changes. A kernel thread (`disks`) does the work;
//! the process waits without using the CPU, and makes the same call again when it is woken.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, Cap, DEVICE, MESSAGE, Message, RECEIVE, SEND};
use crate::linux::{Step, Task};
use crate::storage::{self, block};
use crate::syscall::{copy_from_user, copy_to_user};
use crate::{files, memory, pci, programs, sched, task, trap};

const ENOENT: i64 = 2;
const EIO: i64 = 5;
const EBADF: i64 = 9;
const EAGAIN: i64 = 11;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const EROFS: i64 = 30;

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// QEMU's virtio-blk, the modern one (as storage.rs finds it).
const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_BLOCK: u16 = 0x1042;
const SECTOR: u64 = block::SECTOR;
/// The most a call moves: the driver's window.
const MOST: u64 = block::WINDOW_PAGES * 4096;
/// The boot file that is the loader (run.sh puts the medium's own there).
const LOADER: &str = "BOOTX64.EFI";
/// N19: the kernel the medium boots, by itself (its seal is the medium's image's), for slot A of
/// the disk it installs: /dev/helix/kernel.
const KERNEL: &str = "KERNEL";

/// What a raw descriptor reads or writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Disk(usize),
    System,
    Loader,
    /// N19: the medium's kernel, for the installer.
    Kernel,
    /// Hito N19: the slot not in use of the running system's disk, whole; its kernel's room in the
    /// boot partition; and the slots' state (a write is `written VERSION BYTES`).
    Slot,
    SlotKernel,
    Slots,
    /// Hito N21: slot A or B whole, and its kernel's room: read by the rescue only.
    SlotOf(u8),
    KernelOf(u8),
}

/// An open raw device (linux.rs, What::Raw): what, whether it was opened to write, and where a
/// read or write without a position goes on.
pub struct Raw {
    pub target: Target,
    pub writable: bool,
    pub position: Cell<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    System,
    Data,
    Free,
}

/// A disk, as the listing says it, and the kernel's driver of a free one.
struct Disk {
    role: Role,
    bytes: u64,
    found: &'static str,
    /// Whether it has a partition of Hélix's system (its driver then waits for a LAYOUT).
    helix: bool,
    model: String,
    /// The kernel's driver of a free virtio disk: its device, channels and task.
    device: Option<u16>,
    to_driver: u16,
    from_driver: u16,
    reports: u16,
    driver: u64,
    starts: u64,
    /// Its window (from its READY), the kernel's to read and write; what the device can do.
    window: Vec<u64>,
    can: u8,
}

/// What a probe says a disk has, in a word.
fn found_word(p: &storage::Probe) -> &'static str {
    if p.system.1 != 0 {
        "helix"
    } else if p.found & block::found::EMPTY != 0 {
        "empty"
    } else if p.found & block::found::GPT != 0 {
        "gpt"
    } else if p.found & block::found::HELIXFS != 0 {
        "helixfs"
    } else {
        "other"
    }
}

fn model_of(p: &storage::Probe) -> String {
    let serial: String =
        p.serial.iter().take_while(|&&c| c != 0).filter(|c| c.is_ascii_graphic()).map(|&c| c as char).collect();
    if serial.is_empty() { String::from("virtio-blk") } else { format!("virtio-blk {serial}") }
}

static DISKS: Global<Vec<Disk>> = Global::new(Vec::new());
/// 0: nobody has looked; 1: the thread is looking; 2: the list is ready.
static STATE: AtomicU8 = AtomicU8::new(0);
static THREAD: AtomicU64 = AtomicU64::new(0);
/// The tasks waiting for the list.
static LISTENERS: Global<Vec<u64>> = Global::new(Vec::new());
/// The install the person approved: (the process, the disk).
static ALLOWED: Global<Option<(u64, usize)>> = Global::new(None);
/// N19: the update the person approved: (the process, the disk it comes on).
static UPDATING: Global<Option<(u64, usize)>> = Global::new(None);
/// Who holds the one way to the disks now (a task, 0 for nobody): its job's bytes are in a window
/// until it takes its answer.
static LANE: AtomicU64 = AtomicU64::new(0);
/// The pages lent to the system's file server for /dev/helix/system (made the first time).
static SYSTEM_FRAMES: Global<Vec<u64>> = Global::new(Vec::new());

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Read,
    Write,
    Flush,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Asked {
    target: Target,
    kind: Kind,
    position: u64,
    length: u64,
}

struct Job {
    task: u64,
    asked: Asked,
    answer: Option<i64>,
}

static JOBS: Global<Vec<Job>> = Global::new(Vec::new());

fn disks() -> &'static mut Vec<Disk> {
    unsafe { &mut *DISKS.get() }
}

fn jobs() -> &'static mut Vec<Job> {
    unsafe { &mut *JOBS.get() }
}

fn now() -> u64 {
    trap::TICKS.load(Ordering::Relaxed)
}

// --- What person.rs and linux.rs ask ------------------------------------------------------------

/// Disk `n`, as a proposal says it: its model, its size in bytes, what it has, and whether it is
/// free (not the running system's). None before the list is made, or for no such disk.
pub fn describe(n: usize) -> Option<(String, u64, &'static str, bool)> {
    if STATE.load(Ordering::Acquire) != 2 {
        return None;
    }
    without_interrupts(|| disks().get(n).map(|d| (d.model.clone(), d.bytes, d.found, d.role == Role::Free)))
}

/// The person approved `install n` of process `pid` (person.rs): from now on it may open disk
/// `n`, the system's image and the loader. False if the disk is not a free one.
pub fn allow(n: usize, pid: u64) -> bool {
    let free = describe(n).is_some_and(|(_, _, _, free)| free);
    if free {
        without_interrupts(|| unsafe { *ALLOWED.get() = Some((pid, n)) });
        kprintln!("HELIX-KERNEL: I1: process {pid} may write disk {n}, as the person approved");
    }
    free
}

/// N19: the person approved process `pid`'s update from disk `n`: it may read that disk (only), and
/// write the slot not in use, its kernel and the slots' state. Whether it could be allowed.
pub fn allow_update(n: usize, pid: u64) -> bool {
    let free = describe(n).is_some_and(|(_, _, _, free)| free);
    let slots = crate::slots::free_part().is_some();
    if free && slots {
        without_interrupts(|| unsafe { *UPDATING.get() = Some((pid, n)) });
        kprintln!(
            "HELIX-KERNEL: N19: process {pid} may read disk {n} and write the slot not in use, as the person approved"
        );
    }
    free && slots
}

fn updating(pid: u64) -> Option<usize> {
    without_interrupts(|| unsafe { *UPDATING.get() }).filter(|&(p, _)| p == pid).map(|(_, n)| n)
}

fn allowed(pid: u64) -> Option<usize> {
    without_interrupts(|| unsafe { *ALLOWED.get() }).filter(|&(p, _)| p == pid).map(|(_, n)| n)
}

/// Whether `path` is one of these devices.
pub fn ours(path: &[u8]) -> bool {
    path == b"/dev/helix/disks"
        || path.starts_with(b"/dev/helix/disk/")
        || path == b"/dev/helix/system"
        || path == b"/dev/helix/loader"
        || path == b"/dev/helix/kernel"
        || path == b"/dev/helix/slot"
        || path == b"/dev/helix/slot-kernel"
        || path == b"/dev/helix/slots"
        || RESCUE_PATHS.iter().any(|(p, _)| *p == path)
}

/// N21: what the rescue reads, each slot and its kernel.
const RESCUE_PATHS: [(&[u8], Target); 4] = [
    (b"/dev/helix/slot-a", Target::SlotOf(0)),
    (b"/dev/helix/slot-b", Target::SlotOf(1)),
    (b"/dev/helix/kernel-a", Target::KernelOf(0)),
    (b"/dev/helix/kernel-b", Target::KernelOf(1)),
];

/// What opening `path` (one of `ours`) is for task `id` of process `p`: the listing (made the
/// first time, while the process waits), or a raw device, if the person approved this process.
pub fn open(p: &Task, id: u64, path: &[u8], flags: u64) -> Result<crate::linux::What, Step> {
    let writes = flags & 3 != 0;
    if path == b"/dev/helix/disks" {
        if writes {
            return Err(Step::Done(-EROFS));
        }
        if !listed(id) {
            return Err(Step::Block);
        }
        return Ok(crate::linux::What::Made(core::cell::RefCell::new((listing(), 0)), path.to_vec()));
    }
    // N19: the slots' state is anyone's to read, as the kernel last read it.
    if path == b"/dev/helix/slots" && !writes {
        let text = crate::slots::describe().into_bytes();
        return Ok(crate::linux::What::Made(core::cell::RefCell::new((text, 0)), path.to_vec()));
    }
    let target = match path {
        b"/dev/helix/system" => Target::System,
        b"/dev/helix/loader" => Target::Loader,
        b"/dev/helix/kernel" => Target::Kernel,
        b"/dev/helix/slot" => Target::Slot,
        b"/dev/helix/slot-kernel" => Target::SlotKernel,
        b"/dev/helix/slots" => Target::Slots,
        _ if let Some(&(_, target)) = RESCUE_PATHS.iter().find(|(p, _)| *p == path) => target,
        _ => {
            let n = core::str::from_utf8(&path[b"/dev/helix/disk/".len()..]).ok().and_then(|n| n.parse().ok());
            match n {
                Some(n) => Target::Disk(n),
                None => return Err(Step::Done(-ENOENT)),
            }
        }
    };
    // N21: the rescue reads both slots, their kernels and the free disks, and says which slot it
    // writes (`into A|B`); it writes only once the person approved, as an update (below).
    if crate::slots::rescuer(p.pid) && updating(p.pid).is_none() {
        let raw = |writable| Ok(crate::linux::What::Raw(Raw { target, writable, position: Cell::new(0) }));
        return match target {
            Target::SlotOf(_) | Target::KernelOf(_) if !writes => raw(false),
            Target::Disk(n) if !writes && describe(n).is_some_and(|d| d.3) => raw(false),
            Target::Slots => raw(writes),
            _ => Err(Step::Done(-EACCES)),
        };
    }
    if matches!(target, Target::SlotOf(_) | Target::KernelOf(_)) {
        return Err(Step::Done(-EACCES));
    }
    // N19: the updating process reads its update's disk, and writes the slot not in use.
    if let Some(update) = updating(p.pid) {
        return match target {
            Target::Disk(n) if n == update && !writes => {
                Ok(crate::linux::What::Raw(Raw { target, writable: false, position: Cell::new(0) }))
            }
            Target::Slot | Target::SlotKernel | Target::Slots => {
                Ok(crate::linux::What::Raw(Raw { target, writable: writes, position: Cell::new(0) }))
            }
            _ => Err(Step::Done(-EACCES)),
        };
    }
    if matches!(target, Target::Slot | Target::SlotKernel | Target::Slots) {
        return Err(Step::Done(-EACCES));
    }
    let Some(disk) = allowed(p.pid) else { return Err(Step::Done(-EACCES)) };
    match target {
        Target::Disk(n) if n != disk => return Err(Step::Done(-EACCES)),
        Target::Disk(_) => {}
        Target::System | Target::Loader | Target::Kernel if writes => return Err(Step::Done(-EROFS)),
        Target::Loader if files::get(LOADER).is_none() => return Err(Step::Done(-ENOENT)),
        Target::Kernel if files::get(KERNEL).is_none() => return Err(Step::Done(-ENOENT)),
        _ => {}
    }
    Ok(crate::linux::What::Raw(Raw { target, writable: writes, position: Cell::new(0) }))
}

/// Whether the list is ready; if not, task `id` waits for it (the thread starts the first time).
fn listed(id: u64) -> bool {
    if STATE.load(Ordering::Acquire) == 2 {
        return true;
    }
    without_interrupts(|| unsafe {
        let waiting = &mut *LISTENERS.get();
        if !waiting.contains(&id) {
            waiting.push(id);
        }
    });
    if STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        match sched::spawn_kernel("disks", worker, 0, false) {
            Some(t) => THREAD.store(t, Ordering::Relaxed),
            None => {
                STATE.store(2, Ordering::Release); // no thread: an empty list rather than a wait forever
                return true;
            }
        }
    }
    STATE.load(Ordering::Acquire) == 2
}

/// /dev/helix/disks's text.
fn listing() -> Vec<u8> {
    without_interrupts(|| {
        let mut out = String::new();
        for (n, d) in disks().iter().enumerate() {
            let role = match d.role {
                Role::System => "system",
                Role::Data => "data",
                Role::Free => "free",
            };
            out += &format!("{n} {role} {} {} {}\n", d.bytes, d.found, d.model);
        }
        out.into_bytes()
    })
}

/// read, readv and pread64 of a raw device: what it has from its position, as much as the buffers
/// hold and 128 KiB at most; the process waits while the thread reads it.
pub fn read(p: &mut Task, id: u64, r: &Raw, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    let _ = p;
    let position = at.unwrap_or(r.position.get());
    let room: u64 = buffers.iter().map(|b| b.1).sum();
    if let Target::Loader | Target::Kernel = r.target {
        let name = if r.target == Target::Loader { LOADER } else { KERNEL };
        let Some((bytes, _)) = files::get(name) else { return Step::Done(-ENOENT) };
        let from = (position as usize).min(bytes.len());
        let n = (room as usize).min(bytes.len() - from);
        if !copy_bytes(buffers, &bytes[from..from + n]) {
            return Step::Done(-EFAULT);
        }
        if at.is_none() {
            r.position.set(position + n as u64);
        }
        return Step::Done(n as i64);
    }
    let asked = match bounds(r.target, Kind::Read, position, room) {
        Ok(Some(asked)) => asked,
        Ok(None) => return Step::Done(0),
        Err(e) => return Step::Done(e),
    };
    match answer(id, asked) {
        Some(n) if n > 0 => {
            let ok = window_of(r.target, |frames| copy_frames(buffers, frames, n as usize, true));
            LANE.store(0, Ordering::Release);
            wake_waiting();
            if !ok {
                return Step::Done(-EFAULT);
            }
            if at.is_none() {
                r.position.set(position + n as u64);
            }
            Step::Done(n)
        }
        Some(n) => {
            LANE.store(0, Ordering::Release);
            wake_waiting();
            Step::Done(n)
        }
        None if waiting(id) => Step::Block,
        None => ask(id, asked, None),
    }
}

/// write, writev and pwrite64 of disk N: the buffers' bytes, 128 KiB at most, written from its
/// position; the process waits while the thread writes them.
pub fn write(p: &mut Task, id: u64, r: &Raw, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    if !r.writable || !matches!(r.target, Target::Disk(_) | Target::Slot | Target::SlotKernel | Target::Slots) {
        return Step::Done(-EBADF);
    }
    let position = at.unwrap_or(r.position.get());
    let length: u64 = buffers.iter().map(|b| b.1).sum();
    // N19: `written VERSION BYTES`, once the slot and its kernel are written: the version, in the
    // job's position, and the kernel's length, in its length (the thread writes the state).
    let asked = if r.target == Target::Slots {
        let mut text = [0u8; 64];
        let n = (length as usize).min(text.len());
        if !copy_from_buffers(buffers, &mut text[..n]) {
            return Step::Done(-EFAULT);
        }
        let text = core::str::from_utf8(&text[..n]).unwrap_or("").trim();
        // N21: `into A|B`, the slot the rescue writes: said to the kernel at once.
        if let Some(slot) = text.strip_prefix("into ").and_then(|l| match l.trim() {
            "A" => Some(0),
            "B" => Some(1),
            _ => None,
        }) {
            return Step::Done(match crate::slots::rescue_into(p.pid, slot) {
                Ok(()) => length as i64,
                Err(_) => -EACCES,
            });
        }
        let mut w = text.split_whitespace();
        match (w.next(), w.next().and_then(|v| v.parse::<u64>().ok()), w.next().and_then(|v| v.parse::<u64>().ok())) {
            (Some("written"), Some(version), Some(bytes)) => {
                Ok(Some(Asked { target: Target::Slots, kind: Kind::Write, position: version, length: bytes }))
            }
            _ => Err(-EINVAL),
        }
    } else {
        bounds(r.target, Kind::Write, position, length)
    };
    let asked = match asked {
        Ok(Some(asked)) => asked,
        Ok(None) => return Step::Done(-28), // ENOSPC: past the end
        Err(e) => return Step::Done(e),
    };
    match answer(id, asked) {
        Some(n) => {
            LANE.store(0, Ordering::Release);
            wake_waiting();
            if r.target == Target::Slots {
                return Step::Done(if n < 0 { n } else { length as i64 });
            }
            if n > 0 && at.is_none() {
                r.position.set(position + n as u64);
            }
            Step::Done(n)
        }
        None if waiting(id) => Step::Block,
        None if r.target == Target::Slots => ask(id, asked, None),
        None => ask(id, asked, Some(buffers)),
    }
}

/// The first bytes of the user's buffers, into `out`.
fn copy_from_buffers(buffers: &[(u64, u64)], out: &mut [u8]) -> bool {
    let mut done = 0;
    for &(at, len) in buffers {
        if done == out.len() {
            break;
        }
        let n = (len as usize).min(out.len() - done);
        if !copy_from_user(at, &mut out[done..done + n]) {
            return false;
        }
        done += n;
    }
    true
}

/// fsync of a raw device: of disk N, the driver's FLUSH; of the others, nothing to keep.
pub fn flush(id: u64, r: &Raw) -> Step {
    if !matches!(r.target, Target::Disk(_) | Target::Slot | Target::SlotKernel) {
        return Step::Done(0);
    }
    let asked = Asked { target: r.target, kind: Kind::Flush, position: 0, length: 0 };
    match answer(id, asked) {
        Some(n) => {
            LANE.store(0, Ordering::Release);
            wake_waiting();
            Step::Done(n.min(0))
        }
        None if waiting(id) => Step::Block,
        None => ask(id, asked, None),
    }
}

/// What a read or a write of `target` at `position`, of `length` bytes, asks: cut to what there
/// is and to 128 KiB; None past the end; an error for what is not whole sectors (blocks, for the
/// system's image).
fn bounds(target: Target, kind: Kind, position: u64, length: u64) -> Result<Option<Asked>, i64> {
    let (unit, size) = match target {
        Target::Disk(n) => (SECTOR, describe(n).map(|d| d.1).ok_or(-EIO)?),
        Target::System => (4096, u64::MAX),
        Target::Loader | Target::Kernel | Target::Slots => return Err(-EINVAL),
        Target::Slot => (SECTOR, crate::slots::free_part().map(|p| p.1 * SECTOR).ok_or(-EIO)?),
        Target::SlotKernel => (SECTOR, crate::slots::free_kernel().map(|k| k.1 * SECTOR).ok_or(-EIO)?),
        Target::SlotOf(i) => (SECTOR, crate::slots::part_of(i).map(|p| p.1 * SECTOR).ok_or(-EIO)?),
        Target::KernelOf(i) => (SECTOR, crate::slots::kernel_of(i).map(|k| k.1 * SECTOR).ok_or(-EIO)?),
    };
    if position % unit != 0 || length % unit != 0 {
        return Err(-EINVAL);
    }
    if position >= size || length == 0 {
        return Ok(None);
    }
    let length = length.min(MOST).min(size - position);
    Ok(Some(Asked { target, kind, position, length }))
}

/// Copies `bytes` to the user's buffers, in order.
fn copy_bytes(buffers: &[(u64, u64)], bytes: &[u8]) -> bool {
    let mut done = 0;
    for &(ptr, len) in buffers {
        let n = (len as usize).min(bytes.len() - done);
        if n > 0 && !copy_to_user(ptr, &bytes[done..done + n]) {
            return false;
        }
        done += n;
    }
    true
}

/// Copies between the user's buffers and the first `length` bytes of `frames`: to the user if
/// `to_user`, from the user otherwise.
fn copy_frames(buffers: &[(u64, u64)], frames: &[u64], length: usize, to_user: bool) -> bool {
    let mut done = 0;
    for &(ptr, len) in buffers {
        let mut at = 0usize;
        while at < len as usize && done < length {
            let (page, within) = (done / 4096, done % 4096);
            let Some(&frame) = frames.get(page) else { return false };
            let n = (4096 - within).min(len as usize - at).min(length - done);
            let here = unsafe { core::slice::from_raw_parts_mut(memory::virt(frame).add(within), n) };
            let ok = if to_user { copy_to_user(ptr + at as u64, here) } else { copy_from_user(ptr + at as u64, here) };
            if !ok {
                return false;
            }
            at += n;
            done += n;
        }
    }
    true
}

/// `each` of the pages of `target`'s window (a free disk's driver's, or those lent for the
/// system's image).
fn window_of(target: Target, each: impl FnOnce(&[u64]) -> bool) -> bool {
    let frames: Vec<u64> = match target {
        Target::Slot | Target::SlotKernel | Target::Slots | Target::SlotOf(_) | Target::KernelOf(_) => {
            crate::slots::window()
        }
        _ => without_interrupts(|| match target {
            Target::Disk(n) => disks().get(n).map(|d| d.window.clone()).unwrap_or_default(),
            _ => unsafe { (*SYSTEM_FRAMES.get()).clone() },
        }),
    };
    !frames.is_empty() && each(&frames)
}

/// Task `id`'s answer, if it has come for what it asks now. An answer to something else (a call
/// a signal cut short) is let go, and the lane with it.
fn answer(id: u64, asked: Asked) -> Option<i64> {
    without_interrupts(|| {
        let i = jobs().iter().position(|j| j.task == id && j.answer.is_some())?;
        let job = jobs().remove(i);
        if job.asked == asked {
            job.answer
        } else {
            if LANE.load(Ordering::Relaxed) == id {
                LANE.store(0, Ordering::Release);
            }
            None
        }
    })
}

/// Whether task `id` has asked, and its answer has not come yet.
fn waiting(id: u64) -> bool {
    without_interrupts(|| jobs().iter().any(|j| j.task == id && j.answer.is_none()))
}

/// Task `id` asks: it takes the lane (or waits for it), puts what it writes in the window, and
/// waits for the thread.
fn ask(id: u64, asked: Asked, writes: Option<&[(u64, u64)]>) -> Step {
    let holder = LANE.load(Ordering::Acquire);
    if holder != 0 && holder != id && sched::running(holder) {
        without_interrupts(|| unsafe {
            let waiting = &mut *LISTENERS.get();
            if !waiting.contains(&id) {
                waiting.push(id);
            }
        });
        return Step::Block;
    }
    LANE.store(id, Ordering::Release);
    if asked.target == Target::System {
        let ready = without_interrupts(|| unsafe {
            let frames = &mut *SYSTEM_FRAMES.get();
            while frames.len() < (MOST / 4096) as usize {
                match memory::alloc_frame() {
                    // Zeroed: the file server sees these pages, and must not see what they held.
                    Some(f) => {
                        core::ptr::write_bytes(memory::virt(f), 0, 4096);
                        frames.push(f);
                    }
                    None => break,
                }
            }
            frames.len() == (MOST / 4096) as usize
        });
        if !ready {
            LANE.store(0, Ordering::Release);
            return Step::Done(-12); // ENOMEM
        }
    }
    if let Some(buffers) = writes
        && !window_of(asked.target, |frames| copy_frames(buffers, frames, asked.length as usize, false))
    {
        LANE.store(0, Ordering::Release);
        return Step::Done(-EFAULT);
    }
    let thread = THREAD.load(Ordering::Relaxed);
    if thread == 0 {
        LANE.store(0, Ordering::Release);
        return Step::Done(-EAGAIN);
    }
    without_interrupts(|| {
        jobs().retain(|j| j.task != id);
        jobs().push(Job { task: id, asked, answer: None });
    });
    sched::wake_thread(thread);
    Step::Block
}

/// The tasks that wait for the list or for the lane run again (and ask again).
fn wake_waiting() {
    let waiting = without_interrupts(|| core::mem::take(unsafe { &mut *LISTENERS.get() }));
    for id in waiting {
        sched::wake_task(id);
    }
}

// --- The thread -------------------------------------------------------------------------------

extern "sysv64" fn worker(_: u64) -> ! {
    survey();
    STATE.store(2, Ordering::Release);
    wake_waiting();
    loop {
        let next = without_interrupts(|| jobs().iter().find(|j| j.answer.is_none()).map(|j| (j.task, j.asked)));
        let Some((task, asked)) = next else {
            sched::nap(10 * SECOND, || without_interrupts(|| jobs().iter().any(|j| j.answer.is_none())));
            continue;
        };
        let result = if sched::running(task) { run(asked) } else { -EIO };
        without_interrupts(|| {
            if let Some(j) = jobs().iter_mut().find(|j| j.task == task && j.answer.is_none()) {
                j.answer = Some(result);
            }
        });
        if !sched::running(task) {
            // It ended waiting: nobody takes this answer, and the lane is free.
            without_interrupts(|| jobs().retain(|j| j.task != task));
            if LANE.load(Ordering::Relaxed) == task {
                LANE.store(0, Ordering::Release);
                wake_waiting();
            }
        }
        sched::wake_task(task);
    }
}

/// Every disk: those of the running system, as storage.rs found them; and each free virtio disk,
/// with a driver whose client is the kernel (the one storage.rs left, or a new one).
fn survey() {
    let probes = storage::probes();
    let mut spares = storage::take_spares();
    let (system, data) = (storage::system_device(), storage::volume_device(storage::DATA));
    let mut list = Vec::new();
    for device in pci::find_all(VIRTIO_VENDOR, VIRTIO_BLOCK) {
        let probe = probes.iter().rev().find(|(d, _)| *d == device).map(|(_, p)| *p);
        let role = if Some(device) == system {
            Role::System
        } else if Some(device) == data {
            Role::Data
        } else {
            Role::Free
        };
        let mut disk = Disk {
            role,
            bytes: probe.map_or(0, |p| p.sectors * SECTOR),
            found: probe.as_ref().map_or("other", found_word),
            helix: probe.is_some_and(|p| p.system.1 != 0),
            model: probe.as_ref().map_or_else(|| String::from("virtio-blk"), model_of),
            device: None,
            to_driver: 0,
            from_driver: 0,
            reports: 0,
            driver: 0,
            starts: 0,
            window: Vec::new(),
            can: 0,
        };
        if role == Role::Free {
            let ready = match spares.iter().position(|s| s.device == device) {
                Some(i) => {
                    let s = spares.remove(i);
                    let p = s.probe;
                    (disk.bytes, disk.found, disk.helix, disk.model) =
                        (p.sectors * SECTOR, found_word(&p), p.system.1 != 0, model_of(&p));
                    disk.device = Some(device);
                    (disk.to_driver, disk.from_driver, disk.reports, disk.driver) =
                        (s.to_driver, s.from_driver, s.reports, s.driver);
                    take_up(&mut disk)
                }
                None => start_driver(&mut disk, device),
            };
            if !ready {
                kprintln!("HELIX-KERNEL: I1: disk {}: its driver did not get ready", list.len());
            }
        }
        list.push(disk);
    }
    // The system's disk on NVMe or AHCI (no probe there): listed, never free.
    if system.is_some_and(|s| pci::get(s).is_some_and(|d| d.vendor != VIRTIO_VENDOR)) {
        list.push(Disk {
            role: Role::System,
            bytes: storage::disk_bytes(),
            found: "helixfs",
            helix: false,
            model: String::from(storage::driver_name().unwrap_or("?")),
            device: None,
            to_driver: 0,
            from_driver: 0,
            reports: 0,
            driver: 0,
            starts: 0,
            window: Vec::new(),
            can: 0,
        });
    }
    for (n, d) in list.iter().enumerate() {
        kprintln!("HELIX-KERNEL: I1: disk {n}: {} bytes, {}, {}", d.bytes, d.found, d.model);
    }
    without_interrupts(|| *disks() = list);
}

/// Starts a driver of its own for free disk `device`, with PROBE: what it has, then its window.
fn start_driver(disk: &mut Disk, device: u16) -> bool {
    let (Some(to_driver), Some(from_driver), Some(reports)) = (ipc::create(), ipc::create(), ipc::create()) else {
        return false;
    };
    (disk.device, disk.to_driver, disk.from_driver, disk.reports) = (Some(device), to_driver, from_driver, reports);
    if !spawn(disk, block::start::PROBE) {
        return false;
    }
    let until = now() + 10 * SECOND;
    while now() < until {
        if let Some(m) = ipc::pop(reports)
            && let Some(p) = block::read_probed(&m.data[..m.len])
        {
            (disk.bytes, disk.found, disk.helix, disk.model) =
                (p.sectors * SECTOR, found_word(&p), p.system.1 != 0, model_of(&p));
            return take_up(disk);
        }
        sched::sleep(1);
    }
    false
}

fn spawn(disk: &mut Disk, arg: u64) -> bool {
    let Some(device) = disk.device else { return false };
    let caps = [
        Cap { channel: disk.to_driver, rights: RECEIVE },
        Cap { channel: disk.from_driver, rights: SEND },
        Cap { channel: device, rights: DEVICE },
        Cap { channel: disk.reports, rights: SEND },
    ];
    match task::spawn("virtio-blk", programs::VIRTIO_BLK, arg | disk.starts, false, &caps) {
        Ok(id) => {
            disk.driver = id;
            disk.starts += 1;
            true
        }
        Err(_) => false,
    }
}

/// The kernel becomes free disk `disk`'s driver's client: with Hélix's partitions on it, a
/// LAYOUT of the whole disk for the kernel; then its READY, with its window.
fn take_up(disk: &mut Disk) -> bool {
    if disk.helix {
        let whole = block::Client { task: 0, first: 0, sectors: disk.bytes / SECTOR, read_only: false };
        push(disk.to_driver, &block::layout(&[whole]));
    }
    let until = now() + 10 * SECOND;
    while now() < until {
        while let Some(m) = ipc::pop(disk.from_driver) {
            let grant = m.grant.map(ipc::take_grant);
            match (block::read_ready(&m.data[..m.len]), grant) {
                (Some((_, _, can)), Some(g)) if g.count == block::WINDOW_PAGES as usize => {
                    for &f in &disk.window {
                        memory::let_go(f);
                    }
                    disk.window = g.frames[..g.count].to_vec();
                    disk.can = can;
                    return true;
                }
                (_, Some(g)) => g.frames[..g.count].iter().for_each(|&f| memory::let_go(f)),
                _ => {}
            }
        }
        sched::sleep(1);
    }
    false
}

/// Puts a message of the kernel's (its sender 0) on `channel`, for the driver.
fn push(channel: u16, data: &[u8]) -> bool {
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(data);
    let pushed = ipc::push(channel, message);
    sched::wake(channel);
    pushed
}

/// Does what was asked: its result, the bytes moved (or 0 for a FLUSH done), or an error.
fn run(asked: Asked) -> i64 {
    match asked.target {
        Target::System => {
            let frames = without_interrupts(|| unsafe { (*SYSTEM_FRAMES.get()).clone() });
            let pages = (asked.length / 4096) as usize;
            match storage::read_system(asked.position, &frames[..pages.min(frames.len())]) {
                Ok(n) if n >= 0 => n.min(asked.length as i64),
                _ => -EIO,
            }
        }
        Target::Disk(n) => {
            let result = drive(n, asked);
            if asked.kind == Kind::Write && result > 0 {
                // What it has is not what its driver said any more; the kernel reads no format.
                without_interrupts(|| {
                    if let Some(d) = disks().get_mut(n) {
                        d.found = "written";
                    }
                });
            }
            result
        }
        Target::Loader | Target::Kernel => -EINVAL,
        // N19: through the kernel's own window to the system disk's driver (slots.rs).
        Target::Slot | Target::SlotKernel | Target::SlotOf(_) | Target::KernelOf(_) => {
            let part = match asked.target {
                Target::Slot => crate::slots::free_part(),
                Target::SlotKernel => crate::slots::free_kernel(),
                Target::SlotOf(i) => crate::slots::part_of(i),
                Target::KernelOf(i) => crate::slots::kernel_of(i),
                _ => None,
            };
            let Some((first, _)) = part else { return -EIO };
            let kind = match asked.kind {
                Kind::Read => crate::slots::Io::Read,
                Kind::Write => crate::slots::Io::Write,
                Kind::Flush => crate::slots::Io::Flush,
            };
            let (sector, sectors) = if asked.kind == Kind::Flush {
                (0, 0)
            } else {
                (first + asked.position / SECTOR, asked.length / SECTOR)
            };
            match crate::slots::io(kind, sector, sectors) {
                Ok(()) if asked.kind == Kind::Flush => 0,
                Ok(()) => asked.length as i64,
                Err(why) => {
                    kprintln!("HELIX-KERNEL: N19: the slot not in use: {why}");
                    -EIO
                }
            }
        }
        Target::Slots => match crate::slots::written(asked.position, asked.length) {
            Ok(()) => 0,
            Err(why) => {
                kprintln!("HELIX-KERNEL: N19: the update was not marked written: {why}");
                -EINVAL
            }
        },
    }
}

/// A request to disk `n`'s driver, and its answer (60 s at most). A driver that ended is started
/// again first; one that ends in the middle gives EIO (the next call starts another).
fn drive(n: usize, asked: Asked) -> i64 {
    static TAG: AtomicU64 = AtomicU64::new(1);
    let running = without_interrupts(|| disks().get(n).map(|d| sched::running(d.driver)));
    match running {
        None => return -EIO,
        Some(false) if !restart(n) => return -EIO,
        _ => {}
    }
    let Some((to_driver, from_driver, driver)) =
        without_interrupts(|| disks().get(n).map(|d| (d.to_driver, d.from_driver, d.driver)))
    else {
        return -EIO;
    };
    let tag = TAG.fetch_add(1, Ordering::Relaxed);
    let (sector, count) = (asked.position / SECTOR, asked.length / SECTOR);
    let request = match asked.kind {
        Kind::Read => block::read_request(tag, sector, count),
        Kind::Write => block::write_request(tag, sector, count),
        Kind::Flush => block::flush_request(tag),
    };
    if !push(to_driver, &request) {
        return -EAGAIN;
    }
    let until = now() + 60 * SECOND;
    while now() < until {
        while let Some(m) = ipc::pop(from_driver) {
            match block::read_done(&m.data[..m.len]) {
                Some((t, status)) if t == tag => {
                    return if status != 0 {
                        -EIO
                    } else if asked.kind == Kind::Flush {
                        0
                    } else {
                        asked.length as i64
                    };
                }
                // Anything else (an old answer, pages nobody asked for) goes.
                _ => {
                    if let Some(g) = m.grant.map(ipc::take_grant) {
                        g.frames[..g.count].iter().for_each(|&f| memory::let_go(f));
                    }
                }
            }
        }
        if !sched::running(driver) {
            return -EIO;
        }
        sched::sleep(1);
    }
    -EIO
}

/// Disk `n`'s driver ended: another, and the kernel its client again.
fn restart(n: usize) -> bool {
    let Some(disk) = disks().get_mut(n) else { return false };
    if let Some(device) = disk.device {
        pci::stop(device);
    }
    let _ = sched::reap(disk.driver);
    kprintln!("HELIX-KERNEL: I1: disk {n}: its driver ended; started again");
    spawn(disk, if disk.helix { block::start::LAYOUT } else { 0 }) && take_up(disk)
}
