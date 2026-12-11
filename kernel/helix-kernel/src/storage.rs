//! The disk and its files, outside the kernel (docs/nucleo.md, hito N5). The kernel has no
//! disk or file code: it starts two tasks and passes messages between them and the Linux
//! personality.
//!
//! - `virtio-blk` (or `nvme`, ampliacion.md D1, or `ahci`, D6), the driver, gets the disk's device by a
//!   capability (pci.rs) and serves reads of sectors into its window, pages it shares with the
//!   file server.
//! - `fs`, the file server, reads helixfs (docs/helixfs.md) by asking the driver for
//!   sectors, and answers requests about files (fs-protocol.rs).
//! - A Linux task's file calls on /disk come here (linux.rs): the request goes to `fs`
//!   with a transfer slot, the task waits, and `fs`'s answer wakes it.
//! - A keeper, a kernel thread, starts the driver again when it ends, however it ended.
//! - Hito N6: a request can come with pages lent to `fs` (READ_INTO), which it fills with a
//!   file's bytes: a Linux task's `mmap` of a file, or a program the kernel loads from the
//!   disk (`read_file`). They are lent held (memory::hold), so that they outlive whoever
//!   ends first, and given back when the answer comes.
//!
//! - Mejora 6: the pages `fs` fills are kept (`kept`), by inode and page, as Zircon keeps
//!   the pages of its memory objects: the kernel knows nothing of the disk's format, only
//!   pages the server filled. The disk is read-only, so a kept page never goes stale, and
//!   each page of the disk is kept at most once. Read-only mappings of a file map them,
//!   shared; writable ones copy them. Hito N9: the files of the server's writable layer
//!   change, so their pages are never kept (linux.rs maps the server's own, `server_root`).
//!
//! The kernel itself only asks `fs` from a kernel thread (`call`, `read_file`).
//!
//! Hito N7: every handle the server gives is the kernel's (`HOLDER`): a Linux file a process
//! opened is shared by the processes `fork` makes, and closed when the last of them closes
//! it (`close_handle`), not when the one that opened it ends.
//!
//! Mejora 7: a disk the server writes (helixfs version 2) changes at each commit (SYNC), so
//! the kept pages of the inodes a commit changed or freed are forgotten when its answer comes
//! (the answer says which). The kernel still knows nothing of the format.
//!
//! ampliacion.md, V1: two volumes, as macOS has: the sealed system, and a data volume on a
//! second virtio-blk, /home, with a driver, a file server and a keeper of its own. Each server
//! sees paths from its own root; the kernel sends each request to its volume: by its path, by
//! its handle (those of the data volume's server marked with DATA_HANDLE), and SYNC with
//! neither to the data volume (the sealed system has nothing to keep). The slots the kernel
//! gives out are the system's, then the data volume's; the inodes of the data volume are
//! marked with VOLUME_INODES, so that the kept pages of the two never mix.
//!
//! ampliacion.md, I1: a virtio-blk disk says first what is on it (its driver's PROBED), and a
//! disk with Hélix's partitions has the system and the data volume on it, found by their types:
//! one driver serving both file servers (partitions.rs).
//!
//! ampliacion.md, D8: a third volume, MEDIA, a USB stick: its driver is the xHCI one (D5), its
//! file server `fat` (FAT32 and exFAT; E2 and E3, ext2 to ext4 and NTFS read only), started by media.rs when a stick comes, at /media/<name>.
//! Its handles carry MEDIA_HANDLE and the number of the mount (one of a stick before gives EIO),
//! its inodes MEDIA_INODES, and none of its pages is kept. Pulled out, its server stops: what
//! waited gets EIO, and what asks after it too.

// I1: what a probe found, and the volumes of a disk with partitions.
#[path = "partitions.rs"]
mod partitions;
pub use partitions::{Probe, parts, probes, take_spares};

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, Cap, DEVICE, MESSAGE, Message, RECEIVE, SEND};
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, SHARED, USER, WRITABLE};
use crate::sched::{self, Ending};
use crate::{input, pci, programs, task};

// Both sides include the same files, and each uses its half.
#[allow(dead_code)]
pub mod protocol {
    include!("../../fs-protocol.rs");
}
#[allow(dead_code)]
pub mod block {
    include!("../../block-protocol.rs");
}

use protocol::{
    ATTRIBUTES, Answer, Attributes, DATA_OFFSET, LAYER_INODES, LOAN_SIZE, NO_SLOT, Request, SLOT_DATA, SLOT_PAGES,
    SLOTS, VOLUME_INODES, loan_at, op,
};

/// ampliacion.md, V1: the volumes, the system's and the data volume, and where the data
/// volume is.
pub const SYSTEM: usize = 0;
pub const DATA: usize = 1;
/// D8: a USB stick.
pub const MEDIA: usize = 2;
const VOLUMES: usize = 3;
const HOME: &[u8] = b"/home";
/// V1: a handle of the data volume's server, as the kernel gives it out.
const DATA_HANDLE: u64 = 1 << 40;
/// D8: a handle of the stick's server, and the mount it is of (its low 6 bits).
const MEDIA_HANDLE: u64 = 1 << 41;
const MOUNT_SHIFT: u32 = 42;
const MOUNT_BITS: u64 = 0x3f;
/// D8: the stick's inodes, as the kernel gives them out (another st_dev, linux.rs).
pub const MEDIA_INODES: u64 = 1 << 61;

/// D8: where the stick is mounted (/media/<name>), and the number of the mount.
struct Mount {
    prefix: Vec<u8>,
    number: u64,
}

static MOUNT: Global<Option<Mount>> = Global::new(None);

fn mount() -> Option<&'static Mount> {
    unsafe { (*MOUNT.get()).as_ref() }
}

/// D8: the tag a stick's handles carry now (none mounted: one no handle has).
fn mount_tag() -> u64 {
    mount().map_or(MOUNT_BITS + 1, |m| m.number & MOUNT_BITS)
}

/// Whether `path` is `prefix` or below it.
fn under(path: &[u8], prefix: &[u8]) -> bool {
    path.starts_with(prefix) && matches!(path.get(prefix.len()), None | Some(b'/'))
}

/// The disk of hito N5: QEMU's virtio-blk, the modern (virtio 1.0) one.
const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_BLOCK: u16 = 0x1042;
/// ampliacion.md, D1: an NVMe controller, by its class code (mass storage, non-volatile
/// memory, NVM Express), whoever made it.
const NVME_CLASS: [u8; 3] = [0x01, 0x08, 0x02];
/// ampliacion.md, D6: an AHCI controller, for SATA disks (mass storage, SATA, AHCI 1.0).
const AHCI_CLASS: [u8; 3] = [0x01, 0x06, 0x01];
/// Mejora 14: an xHCI controller (serial bus, USB, xHCI), whose driver serves the USB stick's
/// second partition as the disk, on the boots whose boot files have `stick.boot`.
const XHCI_CLASS: [u8; 3] = [0x0c, 0x03, 0x30];

/// Mejora 14: whether the system's disk is the USB stick's (kernel/m14.sh, kernel/real.sh). Then
/// no disk inside the PC is ever the system's: those are only read, by nvme-read and ahci-read.
pub fn on_stick() -> bool {
    crate::files::get("stick.boot").is_some()
}

/// The driver of disk device `device`: its task's name and its program.
fn driver_program(device: u16) -> (&'static str, &'static [u8]) {
    match pci::get(device) {
        Some(d) if d.vendor == VIRTIO_VENDOR && d.device == VIRTIO_BLOCK => ("virtio-blk", programs::VIRTIO_BLK),
        Some(d) if d.class == AHCI_CLASS => ("ahci", programs::AHCI),
        Some(d) if d.class == XHCI_CLASS => ("xhci", programs::XHCI),
        _ => ("nvme", programs::NVME),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    Waiting {
        owner: u64,
        tag: u64,
    },
    Answered {
        owner: u64,
        tag: u64,
        result: i64,
    },
    /// Its task ended before the answer: freed when the answer comes.
    Abandoned {
        tag: u64,
    },
}

struct Disk {
    device: u16,
    /// Requests to the driver, its answers (and READY) to `fs`, and its report to the kernel.
    to_driver: u16,
    from_driver: u16,
    reports: u16,
    /// Requests to `fs`, and the channel the kernel listens on for its answers.
    to_fs: u16,
    answers: u16,
    driver: u64,
    fs: u64,
    keeper: u64,
    restarts: u64,
    /// How the last driver to end ended.
    stopped: Option<Ending>,
    slots: [Slot; SLOTS],
    /// What each slot's request asked (mejora 7: a SYNC's answer says what to forget).
    ops: [u8; SLOTS],
    frames: [[u64; SLOT_PAGES as usize]; SLOTS],
    /// The pages lent to `fs` with each slot's request (READ_INTO).
    loans: [Vec<u64>; SLOTS],
    /// Which kept pages each slot's request fills: (inode, first page).
    fills: [Option<(u64, u64)>; SLOTS],
    /// The disk's size, as the driver's self-test found it.
    disk_bytes: u64,
    next_tag: u64,
    /// U1: the credentials its server has been told (CREDENTIALS), by number.
    told: Vec<u16>,
}

/// Bytes `fs` has written into lent pages so far.
static READ_INTO: AtomicU64 = AtomicU64::new(0);

/// A page of a file the kernel keeps: being filled by the server, or filled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    Filling(u64),
    Ready(u64),
}

/// The kept pages, by (inode, page). Each frame here has the cache as one holder; every
/// mapping of it and every reader holds it once more.
static KEPT: Global<BTreeMap<(u64, u64), Kept>> = Global::new(BTreeMap::new());

fn kept_pages() -> &'static mut BTreeMap<(u64, u64), Kept> {
    unsafe { &mut *KEPT.get() }
}

/// Who the server sees asking, for every request: the kernel. It holds every handle, and
/// decides who may use each.
const HOLDER: u64 = 0;

/// Handles to close that did not fit in the server's queue: sent with the next request or
/// answer. No more than the server has (64): a fixed table, never the heap.
static TO_CLOSE: Global<([u64; 64], usize)> = Global::new(([0; 64], 0));

static DISKS: Global<[Option<Disk>; VOLUMES]> = Global::new([None, None, None]);
/// The channels the kernel takes the servers' answers from (u16::MAX before each starts):
/// apart from DISKS, because every send looks at them.
#[unsafe(link_section = ".data.hot")]
static LISTENING: [AtomicU16; VOLUMES] = [AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX)];

/// The system's volume.
fn disk() -> Option<&'static mut Disk> {
    volume(SYSTEM)
}

/// Volume `v` (V1), if it has started.
fn volume(v: usize) -> Option<&'static mut Disk> {
    unsafe { (*DISKS.get()).get_mut(v)?.as_mut() }
}

/// A slot as the kernel gives it out: (its volume, its slot in that volume's server).
fn split(slot: u8) -> (usize, usize) {
    (slot as usize / SLOTS, slot as usize % SLOTS)
}

/// V1: whether there is a data volume.
pub fn data_volume() -> bool {
    volume(DATA).is_some()
}

/// V1: the volume `path` (absolute) is on: /home and what is below it are the data volume's,
/// if there is one. D8: /media/<name> and below, the stick's, while it is mounted.
pub fn volume_of(path: &[u8]) -> usize {
    if mount().is_some_and(|m| under(path, &m.prefix)) {
        return MEDIA;
    }
    if under(path, HOME) && data_volume() { DATA } else { SYSTEM }
}

/// V1: a path of the data volume as its server sees it, from its own root (D8: or the stick's).
fn from_home(path: &[u8], root: &[u8]) -> Vec<u8> {
    match &path[root.len()..] {
        b"" => b"/".to_vec(),
        rest => rest.to_vec(),
    }
}

/// V1: the path (or the two of RENAME and SYMLINK) of a request for volume `v` (the data volume's,
/// or D8 the stick's), as its server sees it. A link's target stays as it is.
fn inside_data(v: usize, op: u8, path: &[u8]) -> Vec<u8> {
    let root: Vec<u8> = if v == MEDIA { mount().map_or(Vec::new(), |m| m.prefix.clone()) } else { HOME.to_vec() };
    let strip = |p: &[u8]| if volume_of(p) == v { from_home(p, &root) } else { p.to_vec() };
    if op != op::RENAME && op != op::SYMLINK {
        return strip(path);
    }
    let mut parts = path.splitn(2, |&c| c == 0);
    let first = parts.next().unwrap_or(&[]);
    let mut out = if op == op::SYMLINK { first.to_vec() } else { strip(first) };
    if let Some(second) = parts.next() {
        out.push(0);
        out.extend(strip(second));
    }
    out
}

/// V1: which volume a request goes to: by its path (a link's own, for SYMLINK), by its handle,
/// and SYNC with neither to the data volume; anything else to the system's.
fn route(request: &Request, path: Option<&[u8]>) -> usize {
    if let Some(path) = path {
        let mut parts = path.splitn(2, |&c| c == 0);
        let first = parts.next().unwrap_or(path);
        let key = if request.op == op::SYMLINK { parts.next().unwrap_or(first) } else { first };
        return volume_of(key);
    }
    // D8: a handle of the stick's server.
    if request.handle & MEDIA_HANDLE != 0 {
        return MEDIA;
    }
    if !data_volume() {
        return SYSTEM;
    }
    if request.handle & DATA_HANDLE != 0 || (request.op == op::SYNC && request.handle == 0) { DATA } else { SYSTEM }
}

/// V1: a confinement's lines (mejora 10) for the data volume's server: its places below /home,
/// from its root; "/" stays "/"; the others are not its.
fn confinement_inside_data(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in text.split(|&c| c == b'\n').filter(|l| l.len() > 2) {
        let (kind, place) = (line[0], &line[2..]);
        let inside = if place == b"/" {
            b"/".to_vec()
        } else if place.starts_with(HOME) && matches!(place.get(HOME.len()), None | Some(b'/')) {
            from_home(place, HOME)
        } else {
            continue;
        };
        out.extend_from_slice(&[kind, b' ']);
        out.extend(inside);
        out.push(b'\n');
    }
    out
}

fn channel() -> Result<u16, &'static str> {
    ipc::create().ok_or("no room for another channel")
}

fn spawn_driver(d: &Disk, arg: u64) -> Result<u64, &'static str> {
    let (name, program) = driver_program(d.device);
    if name == "xhci" {
        // Mejora 14: the controller's driver is also its keyboard's (input.rs): its first
        // slot, the channel of what its input devices say, then the controller, then the
        // disk's three (xhci/stick.rs). And it is lent the kernel's log, read only, to save it
        // on the stick's third partition (log.rs, P2).
        let events = input::usb_channel(d.device)?;
        let pages: Vec<(u64, u64, u64)> = crate::log::frames()
            .into_iter()
            .enumerate()
            .map(|(i, frame)| (block::LOG_AT + i as u64 * PAGE, frame, USER | NO_EXECUTE | BORROWED))
            .collect();
        if pages.len() != crate::log::PAGES {
            return Err("the kernel's log is not where its pages say");
        }
        let driver = task::spawn_with(
            name,
            program,
            arg | block::start::STICK,
            false,
            &[
                Cap { channel: events, rights: SEND },
                Cap { channel: d.device, rights: DEVICE },
                Cap { channel: d.to_driver, rights: RECEIVE },
                Cap { channel: d.from_driver, rights: SEND },
                Cap { channel: d.reports, rights: SEND },
            ],
            &pages,
        )?;
        input::usb_driver(events, driver);
        return Ok(driver);
    }
    task::spawn(
        name,
        program,
        arg,
        false,
        &[
            Cap { channel: d.to_driver, rights: RECEIVE },
            Cap { channel: d.from_driver, rights: SEND },
            Cap { channel: d.device, rights: DEVICE },
            Cap { channel: d.reports, rights: SEND },
        ],
    )
}

/// The disk's device on the PCI bus: a virtio-blk, or else an NVMe controller (D1), or else an
/// AHCI controller (D6). On a boot from the USB stick (mejora 14), the xHCI controller, and
/// never a disk inside the PC.
pub fn find_device() -> Result<u16, &'static str> {
    pci::init();
    if on_stick() {
        return pci::find_class(XHCI_CLASS).ok_or("a boot from the USB stick, and no xHCI controller");
    }
    pci::find(VIRTIO_VENDOR, VIRTIO_BLOCK)
        .or_else(|| pci::find_class(NVME_CLASS))
        .or_else(|| pci::find_class(AHCI_CLASS))
        .ok_or("no disk on the PCI bus (neither a modern virtio-blk, nor an NVMe or AHCI controller)")
}

/// The driver started to misbehave (N5.1): with its device and nothing else, it touches the
/// first byte after its device's registers. (`xhci` has its controller in its second slot.)
pub fn rogue_driver() -> Result<u64, &'static str> {
    let device = find_device()?;
    let none = Cap { channel: 0, rights: 0 };
    let (name, program) = driver_program(device);
    let its = Cap { channel: device, rights: DEVICE };
    if name == "xhci" {
        return task::spawn(name, program, block::start::ROGUE, false, &[none, its]);
    }
    task::spawn(name, program, block::start::ROGUE, false, &[none, none, its])
}

/// Where the driver maps BAR `bar` of its device (virtio-blk.rs, DEVICE_AT).
pub fn driver_bar_at(bar: usize) -> u64 {
    0x50_0000_0000 + bar as u64 * (16 << 20)
}

/// Starts the driver (with its self-test) and the file server for the disk, and the keeper.
pub fn start() -> Result<(), &'static str> {
    if disk().is_some() {
        return Err("started already");
    }
    let device = find_device()?;
    // I1: a virtio-blk disk says first what is on it.
    if driver_program(device).0 == "virtio-blk" {
        return partitions::start(device);
    }
    start_volume(SYSTEM, device)?;
    // V1: a second virtio-blk is the data volume, /home.
    if let Some(data) = data_device(device) {
        match start_volume(DATA, data) {
            Ok(()) => kprintln!("HELIX-KERNEL: disk: the data volume, /home, on the second virtio-blk"),
            Err(why) => kprintln!("HELIX-KERNEL: disk: the data volume did not start: {why}"),
        }
    }
    Ok(())
}

/// V1: the data volume's device: a second virtio-blk, after the system's.
fn data_device(system: u16) -> Option<u16> {
    let all = pci::find_all(VIRTIO_VENDOR, VIRTIO_BLOCK);
    if all.first() == Some(&system) { all.get(1).copied() } else { None }
}

/// Starts volume `v` on `device`: its driver (the system's with its self-test), its file
/// server (the system's with the seal) and its keeper.
fn start_volume(v: usize, device: u16) -> Result<(), &'static str> {
    let mut d = new_disk(device)?;
    d.driver = spawn_driver(&d, if v == SYSTEM { block::start::SELF_TEST } else { 0 })?;
    serve_volume(v, d, true)
}

/// A disk on `device`, its driver's channels made (I1: the driver starts before its file server,
/// to say first what is on the disk), nothing started yet.
fn new_disk(device: u16) -> Result<Disk, &'static str> {
    new_disk_on(device, channel()?, channel()?, channel()?)
}

/// `new_disk`, with its driver's channels given (I1: the data volume of a disk with partitions
/// shares the system's driver).
fn new_disk_on(device: u16, to_driver: u16, from_driver: u16, reports: u16) -> Result<Disk, &'static str> {
    Ok(Disk {
        device,
        to_driver,
        from_driver,
        reports,
        to_fs: u16::MAX,
        answers: u16::MAX,
        driver: 0,
        fs: 0,
        keeper: 0,
        restarts: 0,
        stopped: None,
        slots: [Slot::Free; SLOTS],
        ops: [0; SLOTS],
        frames: [[0; SLOT_PAGES as usize]; SLOTS],
        loans: [const { Vec::new() }; SLOTS],
        fills: [None; SLOTS],
        disk_bytes: 0,
        next_tag: 1,
        told: Vec::new(),
    })
}

/// Volume `v` on disk `d`, whose driver runs: its transfer slots, its file server (the system's
/// with the seal), and its keeper if `keeper` (I1: the data volume of a disk with partitions has
/// none of its own: its driver is the system's).
fn serve_volume(v: usize, mut d: Disk, keeper: bool) -> Result<(), &'static str> {
    for slot in d.frames.iter_mut() {
        for frame in slot.iter_mut() {
            *frame = memory::alloc_frame().ok_or("out of memory")?;
            unsafe { core::ptr::write_bytes(memory::virt(*frame), 0, PAGE as usize) };
        }
    }
    d.to_fs = channel()?;
    d.answers = channel()?;
    let device = d.device;
    if let Some(p) = pci::get(device).filter(|_| v == SYSTEM) {
        kprintln!("HELIX-KERNEL: disk: {} for {:04x}:{:04x}", driver_program(device).0, p.vendor, p.device);
    }
    // The transfer slots, the kernel's pages, in the server's half: it reads paths there and
    // writes what it answers. Borrowed: they are not the server's to free.
    let mut pages = Vec::new();
    for (s, slot) in d.frames.iter().enumerate() {
        for (p, &frame) in slot.iter().enumerate() {
            pages.push((protocol::slot_at(s) + p as u64 * PAGE, frame, USER | WRITABLE | NO_EXECUTE | BORROWED));
        }
    }
    // Hito N11: the seal this kernel carries, on a page the server may only read. It stays
    // while the machine runs.
    let mut start = 0;
    if let Some(seal) = crate::seal::SEAL.filter(|_| v == SYSTEM) {
        let frame = memory::alloc_frame().ok_or("out of memory")?;
        unsafe {
            core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize);
            core::ptr::copy_nonoverlapping(seal.as_ptr(), memory::virt(frame), seal.len());
        }
        pages.push((protocol::SEAL_AT, frame, USER | NO_EXECUTE | BORROWED));
        start = protocol::start::SEALED;
    }
    d.fs = task::spawn_with(
        "fs",
        programs::FS,
        start,
        false,
        &[
            Cap { channel: d.to_fs, rights: RECEIVE },
            Cap { channel: d.answers, rights: SEND },
            Cap { channel: d.to_driver, rights: SEND },
            Cap { channel: d.from_driver, rights: RECEIVE },
        ],
        &pages,
    )?;
    let driver = d.driver;
    LISTENING[v].store(d.answers, Ordering::Relaxed);
    without_interrupts(|| unsafe { (*DISKS.get())[v] = Some(d) });
    if !keeper {
        return Ok(());
    }
    let keeper = sched::spawn_kernel("disk keeper", self::keeper, v as u64, false).ok_or("no thread for the keeper")?;
    without_interrupts(|| volume(v).unwrap().keeper = keeper);
    sched::keep(driver, keeper);
    Ok(())
}

/// Mejora 7: when the driver ends next, the machine goes off, with this exit code (plus one;
/// 0 is never), instead of the driver starting again: a power cut where the driver stopped.
static CUT: AtomicU64 = AtomicU64::new(0);

/// The power goes off in the middle of the driver's `count`th request from now, once the
/// device has been told to do it (mejora 7, C3 b). QEMU then ends with `code`.
pub fn cut_power(count: u64, code: u32) -> bool {
    CUT.store(code as u64 + 1, Ordering::SeqCst);
    fail_after(count)
}

/// The keeper: whenever the driver has ended, its device stops reaching memory, and a new
/// one starts with the same capabilities.
extern "sysv64" fn keeper(v: u64) -> ! {
    let v = v as usize;
    loop {
        let d = volume(v).expect("the disk is started");
        let cut = CUT.load(Ordering::SeqCst);
        if v == SYSTEM && cut != 0 && !sched::running(d.driver) {
            kprintln!("HELIX-KERNEL: M7: the driver stopped in the middle of a request, and the power goes off now");
            crate::arch::exit((cut - 1) as u32);
        }
        if !sched::running(d.driver) {
            pci::stop(d.device);
            let ending = sched::reap(d.driver);
            let number = without_interrupts(|| {
                d.stopped = ending;
                d.restarts += 1;
                d.restarts
            });
            // I1: on a disk with partitions, it waits for whom to serve, and is told again.
            match spawn_driver(d, number | partitions::restart_bits(v)) {
                Ok(id) => {
                    without_interrupts(|| d.driver = id);
                    sched::keep(id, d.keeper);
                    partitions::restarted(v, id);
                    let which = if v == DATA { " of the data volume" } else { "" };
                    kprintln!(
                        "HELIX-KERNEL: disk: the driver{which} ended ({ending:?}); started again (start {number})"
                    );
                }
                Err(why) => kprintln!("HELIX-KERNEL: disk: the driver ended and cannot start again: {why}"),
            }
        }
        sched::sleep(2000);
    }
}

/// Mejora 14, P2: on a boot from the stick, the end of what the kernel says. `xhci` saves all
/// of it on the stick's third partition, and the kernel waits up to 20 s for it to say so: the
/// bytes it saved, if it did.
pub fn save_log() -> Option<u64> {
    let d = disk().filter(|_| on_stick())?;
    crate::log::end();
    for _ in 0..40 {
        while let Some(m) = ipc::pop(d.reports) {
            if let Some(bytes) = block::read_log_saved(&m.data[..m.len]) {
                return Some(bytes);
            }
        }
        sched::sleep(1000);
    }
    None
}

/// Mejora 14, P2's test: the kernel asks the stick's driver to write block `at` of the whole
/// stick, tagged so that it answers the kernel (on its report channel) and not `fs`: its
/// answer, within 10 s. Outside the results on the third partition, it must be a no.
pub fn ask_stick_to_write(at: u64) -> Option<u8> {
    let d = disk().filter(|_| on_stick())?;
    let tag = block::KERNEL_TAG | at;
    let data = block::write_request(tag, at, 1);
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    if !ipc::push(d.to_driver, message) {
        return None;
    }
    for _ in 0..20 {
        // Anything else on the report channel stays there, in its order.
        let mut others = Vec::new();
        let mut answer = None;
        while let Some(m) = ipc::pop(d.reports) {
            match block::read_done(&m.data[..m.len]) {
                Some((t, status)) if t == tag => answer = Some(status),
                _ => others.push(m),
            }
        }
        for m in others {
            ipc::push(d.reports, m);
        }
        if answer.is_some() {
            return answer;
        }
        sched::sleep(1000);
    }
    None
}

/// The driver's self-test report, once it has come.
pub fn report() -> Option<block::Report> {
    let d = disk()?;
    // Anything else on the report channel (N19: the kernel's window, its answers) stays, in order.
    let mut others = Vec::new();
    let mut found = None;
    while let Some(m) = ipc::pop(d.reports) {
        match block::read_report(&m.data[..m.len]) {
            Some(r) if found.is_none() => found = Some(r),
            _ => others.push(m),
        }
    }
    for m in others {
        ipc::push(d.reports, m);
    }
    let report = found?;
    d.disk_bytes = report.bytes;
    Some(report)
}

/// The disk's driver's name, once the disk is started (ampliacion.md, A1).
pub fn driver_name() -> Option<&'static str> {
    disk().map(|d| driver_program(d.device).0)
}

/// The disk's size in bytes, once the driver's self-test has reported.
pub fn disk_bytes() -> u64 {
    disk().map_or(0, |d| d.disk_bytes)
}

/// Asks the driver to stop in the middle of its `count`th request from now (N5.5; mejora 7,
/// in the middle of a commit); 0 takes it back.
pub fn fail_after(count: u64) -> bool {
    let Some(d) = disk() else { return false };
    let data = block::fail_after(count);
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    let pushed = ipc::push(d.to_driver, message);
    sched::wake(d.to_driver);
    pushed
}

/// (times the driver was started again, how the last one ended).
pub fn restarts() -> (u64, Option<Ending>) {
    without_interrupts(|| disk().map_or((0, None), |d| (d.restarts, d.stopped)))
}

/// The tasks: (driver, file server).
pub fn tasks() -> (u64, u64) {
    disk().map_or((0, 0), |d| (d.driver, d.fs))
}

/// Whether the kernel takes the messages sent to `channel` (the server's answers).
#[inline(always)]
pub fn listens(channel: u16) -> bool {
    LISTENING[SYSTEM].load(Ordering::Relaxed) == channel
        || LISTENING[DATA].load(Ordering::Relaxed) == channel
        || LISTENING[MEDIA].load(Ordering::Relaxed) == channel
}

/// An answer of a file server, on `channel`: its slot gets it, and whoever waits runs.
pub fn answer(channel: u16, m: &Message) {
    let Some(v) = (0..VOLUMES).find(|&v| LISTENING[v].load(Ordering::Relaxed) == channel) else { return };
    let Some(a) = Answer::decode(&m.data[..m.len]) else { return };
    flush_closes();
    let Some(d) = volume(v) else { return };
    let s = a.slot as usize;
    let Some(slot) = d.slots.get_mut(s) else { return };
    let ours = matches!(*slot, Slot::Waiting { tag, .. } | Slot::Abandoned { tag } if tag == a.tag);
    if ours && !d.loans[s].is_empty() {
        // The pages lent with it come back: out of the server, and let go.
        let fs = sched::root_of(d.fs).unwrap_or(0);
        let lent = core::mem::take(&mut d.loans[s]);
        for i in 0..lent.len() {
            memory::release(fs, loan_at(s) + i as u64 * PAGE);
        }
        if a.result > 0 && d.ops[s] == op::READ_INTO {
            READ_INTO.fetch_add(a.result as u64, Ordering::Relaxed);
        }
        // Kept pages it filled are ready now; if it failed, they are not kept at all.
        if let Some((inode, first)) = d.fills[s].take() {
            for (i, &frame) in lent.iter().enumerate() {
                let key = (inode, first + i as u64);
                if a.result >= 0 {
                    kept_pages().insert(key, Kept::Ready(frame));
                } else {
                    kept_pages().remove(&key);
                    memory::let_go(frame);
                }
            }
        }
    }
    // Mejora 7: a commit changed the disk; what the kernel keeps of the inodes it changed or
    // freed is stale from now on. Mejora 8: SNAPSHOT commits first (even if it then fails), and
    // ROLLBACK changes every inode.
    let forgets = match d.ops[s] {
        op::SYNC | op::ROLLBACK => a.result >= 0,
        op::SNAPSHOT => true,
        _ => false,
    };
    if ours && forgets && v != MEDIA {
        forget_changed(v, &d.frames[s]);
    }
    let left = match *slot {
        Slot::Waiting { owner, tag } if tag == a.tag => {
            *slot = Slot::Answered { owner, tag, result: a.result };
            sched::wake_task(owner);
            None
        }
        Slot::Abandoned { tag } if tag == a.tag => {
            *slot = Slot::Free;
            opened(v, d.ops[s], a.result)
        }
        _ => None,
    };
    // Its task ended before the answer: a handle the server opened for it is nobody's, and goes
    // back (once a session of N10 left one open, when a process was killed in its open).
    if let Some(handle) = left {
        queue_close(handle);
        flush_closes();
    }
}

/// The handle that the answer `result` to a request `op` of volume `v` opened, if it opened
/// one: marked as `collect` gives it (DATA_HANDLE for the data volume's), for the closes.
fn opened(v: usize, op: u8, result: i64) -> Option<u64> {
    let mark = if v == DATA { DATA_HANDLE } else { 0 };
    (matches!(op, op::OPEN | op::CREATE) && result >= 0).then_some(result as u64 | mark)
}

/// Forgets the kept pages of the inodes a SYNC's answer in the slot of `frames` lists (all of
/// the disk's, for u64::MAX), of volume `v`. Pages mapped by a process stay with it; none is
/// kept for the next.
fn forget_changed(v: usize, frames: &[u64; SLOT_PAGES as usize]) {
    let mark = if v == DATA { VOLUME_INODES } else { 0 };
    let word = |i: usize| -> u64 {
        let at = DATA_OFFSET + i * 8;
        let page = memory::virt(frames[at / PAGE as usize]);
        unsafe { (page.add(at % PAGE as usize) as *const u64).read_unaligned() }
    };
    let count = word(0);
    if count == u64::MAX {
        let mut inodes: Vec<u64> = kept_pages()
            .keys()
            .map(|&(inode, _)| inode)
            .filter(|&i| i & VOLUME_INODES == mark && i & !VOLUME_INODES < LAYER_INODES)
            .collect();
        inodes.dedup();
        for inode in inodes {
            forget(inode);
        }
        return;
    }
    for i in 0..count.min((SLOT_DATA / 8 - 1) as u64) as usize {
        forget(word(1 + i) | mark);
    }
}

/// Bytes the server has written into lent pages so far (hito N6.6).
pub fn bytes_read_into() -> u64 {
    READ_INTO.load(Ordering::Relaxed)
}

/// What the kernel keeps of file `inode`, pages [first, first + count): all ready, some
/// being filled (by whoever asked first), or the first run of pages nobody has asked for,
/// at most a loan's worth (mejora 6).
pub enum Pages {
    Ready,
    Filling,
    Missing { first: u64, count: u64 },
}

pub fn pages(inode: u64, first: u64, count: u64) -> Pages {
    without_interrupts(|| {
        let kept = kept_pages();
        let mut filling = false;
        for page in first..first + count {
            match kept.get(&(inode, page)) {
                Some(Kept::Ready(_)) => {}
                Some(Kept::Filling(_)) => filling = true,
                None => {
                    let most = LOAN_SIZE / PAGE;
                    let run =
                        (page..first + count).take_while(|p| !kept.contains_key(&(inode, *p))).take(most as usize);
                    return Pages::Missing { first: page, count: run.count() as u64 };
                }
            }
        }
        if filling { Pages::Filling } else { Pages::Ready }
    })
}

/// The kept frame of page `page` of file `inode`, held once more for the caller, if it is
/// ready.
pub fn take_page(inode: u64, page: u64) -> Option<u64> {
    without_interrupts(|| match kept_pages().get(&(inode, page)) {
        Some(&Kept::Ready(frame)) => {
            memory::hold(frame);
            Some(frame)
        }
        _ => None,
    })
}

/// Kept pages, and the bytes they take.
pub fn kept() -> (usize, u64) {
    without_interrupts(|| {
        let n = kept_pages().len();
        (n, n as u64 * PAGE)
    })
}

/// Asks the server to fill pages [first, first + count) of file `inode` (open as `handle`)
/// for task `owner`: fresh frames, kept from now on as being filled, lent to the server; the
/// answer makes them ready.
pub fn fill(owner: u64, handle: u64, inode: u64, first: u64, count: u64) -> Result<u8, NotSent> {
    let count = count.min(LOAN_SIZE / PAGE);
    let mut frames = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let Some(frame) = memory::alloc_frame() else {
            frames.into_iter().for_each(memory::free_frame);
            return Err(NotSent::Busy);
        };
        unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
        frames.push(frame);
    }
    let asked = request(op::READ_INTO, handle, first * PAGE, count * PAGE);
    without_interrupts(|| {
        let slot = match send(owner, asked, None, &frames, &[]) {
            Ok(slot) => slot,
            Err(e) => {
                frames.iter().copied().for_each(memory::free_frame);
                return Err(e);
            }
        };
        let kept = kept_pages();
        for (i, &frame) in frames.iter().enumerate() {
            kept.insert((inode, first + i as u64), Kept::Filling(frame));
        }
        let (v, s) = split(slot);
        volume(v).expect("sent").fills[s] = Some((inode, first));
        Ok(slot)
    })
}

/// Whether the disk has been started: before it, there are no files at all.
pub fn started() -> bool {
    disk().is_some()
}

/// Whether the file server is running (hito N11: an EIO from it is then about the file).
pub fn serving() -> bool {
    disk().is_some_and(|d| sched::running(d.fs))
}

/// Why a request could not go.
pub enum NotSent {
    /// Every slot is in use: try again later.
    Busy,
    /// There is no file server.
    Down,
}

/// Sends `request` (its slot and tag filled in here) for task `owner`, with `path` in the
/// slot, and `data` (at most SLOT_DATA bytes; hito N9, what a write writes) in the slot's
/// data; the slot it got.
pub fn ask_with(owner: u64, request: Request, path: Option<&[u8]>, data: &[u8]) -> Result<u8, NotSent> {
    send(owner, request, path, &[], data)
}

/// The address space of the file server that answered in `slot` (hito N9: where the pages of
/// its writable layer are; V1: either volume's).
pub fn server_root_of(slot: u8) -> Option<u64> {
    sched::root_of(volume(split(slot).0)?.fs)
}

/// V1: the data volume's tasks: (driver, file server).
pub fn data_tasks() -> (u64, u64) {
    volume(DATA).map_or((0, 0), |d| (d.driver, d.fs))
}

fn send(owner: u64, request: Request, path: Option<&[u8]>, lend: &[u64], data: &[u8]) -> Result<u8, NotSent> {
    send_to(route(&request, path), owner, request, path, lend, data)
}

/// `send`, to volume `v`'s server: the slot it got, as the kernel gives it out.
fn send_to(
    v: usize,
    owner: u64,
    mut request: Request,
    path: Option<&[u8]>,
    lend: &[u64],
    data: &[u8],
) -> Result<u8, NotSent> {
    let inside = if v != SYSTEM { path.map(|p| inside_data(v, request.op, p)) } else { None };
    let path = inside.as_deref().or(path);
    // D8: a handle of a stick before this one, or of one pulled out: EIO.
    if v == MEDIA && request.handle & MEDIA_HANDLE != 0 && request.handle >> MOUNT_SHIFT & MOUNT_BITS != mount_tag() {
        return Err(NotSent::Down);
    }
    if v == MEDIA {
        crate::media::tick_clock();
    }
    request.handle &= !(DATA_HANDLE | MEDIA_HANDLE | MOUNT_BITS << MOUNT_SHIFT);
    without_interrupts(|| {
        flush_closes();
        let d = volume(v).ok_or(NotSent::Down)?;
        if !sched::running(d.fs) {
            return Err(NotSent::Down);
        }
        let s = d.slots.iter().position(|s| *s == Slot::Free).ok_or(NotSent::Busy)?;
        if ipc::queued(d.to_fs) == ipc::QUEUE {
            return Err(NotSent::Busy);
        }
        // U1: the credentials the request carries, told to this server before it, once.
        if request.cred != 0 && !d.told.contains(&request.cred) {
            let Some((uid, gid, g, n)) = crate::users::set(request.cred) else { return Err(NotSent::Down) };
            if ipc::queued(d.to_fs) + 1 >= ipc::QUEUE {
                return Err(NotSent::Busy);
            }
            let pair = |a: u32, b: u32| a as u64 | (b as u64) << 32;
            let tell = Request {
                op: op::CREDENTIALS,
                slot: NO_SLOT,
                tag: 0,
                handle: request.cred as u64,
                position: pair(uid, gid),
                length: pair(g[0], g[1]),
                path: pair(g[2], g[3]),
                confined: n as u16,
                cred: 0,
            };
            ipc::push(d.to_fs, message_of(&tell));
            d.told.push(request.cred);
        }
        let tag = d.next_tag;
        d.next_tag += 1;
        request.slot = s as u8;
        request.tag = tag;
        if let Some(path) = path {
            let n = path.len().min(protocol::PATH_MAX);
            let page = memory::virt(d.frames[s][0]);
            unsafe {
                core::ptr::copy_nonoverlapping(path.as_ptr(), page, n);
                *page.add(n) = 0;
            }
            request.path = n as u64;
        }
        let data = &data[..data.len().min(SLOT_DATA)];
        let mut done = 0;
        while done < data.len() {
            let at = DATA_OFFSET + done;
            let (page, within) = (at / PAGE as usize, at % PAGE as usize);
            let n = (PAGE as usize - within).min(data.len() - done);
            unsafe {
                core::ptr::copy_nonoverlapping(data[done..].as_ptr(), memory::virt(d.frames[s][page]).add(within), n)
            };
            done += n;
        }
        if !lend.is_empty() {
            // Lent: in the server's loan area for this slot, to write; held, so that the
            // pages outlive the task they are for if it ends first, and the server too.
            let fs = sched::root_of(d.fs).ok_or(NotSent::Down)?;
            let lend = &lend[..lend.len().min((LOAN_SIZE / PAGE) as usize)];
            for (i, &frame) in lend.iter().enumerate() {
                memory::hold(frame);
                memory::map(fs, loan_at(s) + i as u64 * PAGE, frame, USER | WRITABLE | NO_EXECUTE | SHARED);
            }
            d.loans[s] = lend.to_vec();
            request.length = request.length.min(lend.len() as u64 * PAGE);
        }
        ipc::push(d.to_fs, message_of(&request));
        d.slots[s] = Slot::Waiting { owner, tag };
        d.ops[s] = request.op;
        sched::wake(d.to_fs);
        Ok((v * SLOTS + s) as u8)
    })
}

fn message_of(request: &Request) -> Message {
    let data = request.encode();
    // T3: and the time, for the server's dates.
    let now = crate::linux::realtime_ns() as i64;
    let at = crate::storage::protocol::NOW_AT;
    let mut message = Message { len: at + 8, data: [0; MESSAGE], from: HOLDER, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    message.data[at..at + 8].copy_from_slice(&now.to_le_bytes());
    message
}

/// Closes server handle `handle` without waiting for the answer (nobody waits for it): the
/// last of the processes that shared a file let it go (hito N7).
pub fn close_handle(handle: u64) {
    without_interrupts(|| {
        queue_close(handle);
        flush_closes();
    })
}

fn queue_close(handle: u64) {
    let (handles, count) = unsafe { &mut *TO_CLOSE.get() };
    if *count < handles.len() {
        handles[*count] = handle;
        *count += 1;
    }
}

/// Sends the closes that wait, each to its handle's volume, while that server's queue has room.
fn flush_closes() {
    let (handles, count) = unsafe { &mut *TO_CLOSE.get() };
    let mut i = *count;
    while i > 0 {
        i -= 1;
        let handle = handles[i];
        let v = if handle & MEDIA_HANDLE != 0 {
            MEDIA
        } else if handle & DATA_HANDLE != 0 {
            DATA
        } else {
            SYSTEM
        };
        // D8: one of a stick before this one, or of one pulled out, has nothing to close.
        let stale = v == MEDIA
            && (handle >> MOUNT_SHIFT & MOUNT_BITS != mount_tag()
                || !volume(MEDIA).is_some_and(|d| sched::running(d.fs)));
        if let Some(d) = volume(v).filter(|_| !stale) {
            if ipc::queued(d.to_fs) == ipc::QUEUE {
                continue;
            }
            let handle = handle & !(DATA_HANDLE | MEDIA_HANDLE | MOUNT_BITS << MOUNT_SHIFT);
            let close = Request {
                op: op::CLOSE,
                slot: NO_SLOT,
                tag: 0,
                handle,
                position: 0,
                length: 0,
                path: 0,
                confined: 0,
                cred: 0,
            };
            ipc::push(d.to_fs, message_of(&close));
            sched::wake(d.to_fs);
        }
        // Sent, or its volume is not there: out of the list.
        *count -= 1;
        handles[i] = handles[*count];
    }
}

/// The result in `slot`, once its answer has come (the slot stays the caller's until
/// `free`).
pub fn collect(slot: u8) -> Option<i64> {
    let (v, s) = split(slot);
    without_interrupts(|| {
        let d = volume(v)?;
        match d.slots[s] {
            // V1: a handle of the data volume's server, marked.
            Slot::Answered { result, .. } if v == DATA && result >= 0 && matches!(d.ops[s], op::OPEN | op::CREATE) => {
                Some(result | DATA_HANDLE as i64)
            }
            // D8: a handle of the stick's server, with the mount it is of.
            Slot::Answered { result, .. } if v == MEDIA && result >= 0 && matches!(d.ops[s], op::OPEN | op::CREATE) => {
                Some(result | (MEDIA_HANDLE | mount_tag() << MOUNT_SHIFT) as i64)
            }
            Slot::Answered { result, .. } => Some(result),
            _ => None,
        }
    })
}

pub fn free(slot: u8) {
    let (v, s) = split(slot);
    without_interrupts(|| {
        if let Some(d) = volume(v) {
            d.slots[s] = Slot::Free;
        }
    })
}

/// `out.len()` bytes of the data `slot` holds, from `offset`.
pub fn data(slot: u8, offset: usize, out: &mut [u8]) {
    let (v, slot) = split(slot);
    let Some(d) = volume(v) else { return };
    let mut done = 0;
    while done < out.len() && offset + done < SLOT_DATA {
        let at = DATA_OFFSET + offset + done;
        let (page, within) = (at / PAGE as usize, at % PAGE as usize);
        let n = (PAGE as usize - within).min(out.len() - done).min(SLOT_DATA - offset - done);
        let src = unsafe { memory::virt(d.frames[slot][page]).add(within) };
        unsafe { core::ptr::copy_nonoverlapping(src, out[done..].as_mut_ptr(), n) };
        done += n;
    }
}

/// The attributes the server wrote in `slot`.
pub fn attributes(slot: u8) -> Attributes {
    let (v, slot) = split(slot);
    let Some(d) = volume(v) else { return Attributes::default() };
    let page = unsafe { core::slice::from_raw_parts(memory::virt(d.frames[slot][0]), ATTRIBUTES) };
    let mut a = Attributes::decode(page);
    if v == DATA {
        a.inode |= VOLUME_INODES;
    }
    if v == MEDIA {
        a.inode |= MEDIA_INODES;
    }
    a
}

/// The path the server says a file it opened is, its links followed (OPEN and CREATE, hito
/// N10): after the attributes in `slot`.
/// I2: whether a CREATE answered in `slot` made its file (the byte after the path's ending 0),
/// for inotify's IN_CREATE. Only `fs` says it: on a stick, never.
pub fn made(slot: u8) -> bool {
    let (v, slot) = split(slot);
    let Some(d) = volume(v).filter(|_| v != MEDIA) else { return false };
    let page = unsafe { core::slice::from_raw_parts(memory::virt(d.frames[slot][0]), PAGE as usize) };
    let rest = &page[ATTRIBUTES..];
    rest.iter().position(|&c| c == 0).and_then(|end| rest.get(end + 1)).is_some_and(|&b| b == 1)
}

pub fn resolved_path(slot: u8) -> Vec<u8> {
    let (v, slot) = split(slot);
    let Some(d) = volume(v) else { return Vec::new() };
    let page = unsafe { core::slice::from_raw_parts(memory::virt(d.frames[slot][0]), PAGE as usize) };
    let rest = &page[ATTRIBUTES..];
    let path = rest[..rest.iter().position(|&c| c == 0).unwrap_or(0)].to_vec();
    // V1: a path of the data volume, from the system's root (D8: or of the stick).
    let root: Vec<u8> = if v == MEDIA { mount().map_or(Vec::new(), |m| m.prefix.clone()) } else { HOME.to_vec() };
    match path.as_slice() {
        b"" => path,
        _ if v == SYSTEM => path,
        b"/" => root,
        _ => [root.as_slice(), path.as_slice()].concat(),
    }
}

/// From a kernel thread: asks and waits for the answer. Gives (result, slot); the caller
/// frees the slot.
pub fn call(request: Request, path: Option<&[u8]>) -> Result<(i64, u8), &'static str> {
    call_with(request, path, &[])
}

/// `call`, with `data` in the slot's data (mejora 10: CONFINE).
pub fn call_with(request: Request, path: Option<&[u8]>, data: &[u8]) -> Result<(i64, u8), &'static str> {
    // V1: a confinement goes to both servers; to the data volume's, with its places from its
    // root. The slot given back is the system's.
    if request.op == op::CONFINE && data_volume() {
        let (n, slot) = call_on(DATA, request, None, &confinement_inside_data(data))?;
        free(slot);
        let (m, slot) = call_on(SYSTEM, request, path, data)?;
        return Ok((if n != 0 { n } else { m }, slot));
    }
    call_on(route(&request, path), request, path, data)
}

/// `call_with`, to volume `v`'s server (V1).
pub fn call_on(v: usize, request: Request, path: Option<&[u8]>, data: &[u8]) -> Result<(i64, u8), &'static str> {
    let me = sched::current_task().0;
    let slot = loop {
        match send_to(v, me, request, path, &[], data) {
            Ok(slot) => break slot,
            Err(NotSent::Busy) => sched::sleep(1),
            Err(NotSent::Down) => return Err("the file server is not running"),
        }
    };
    loop {
        if let Some(result) = collect(slot) {
            return Ok((result, slot));
        }
        sched::sleep(1);
    }
}

/// VERIFY, from a kernel thread: the server checks every file of the disk, and gives its
/// result and its lines ("<sha256> <path> ok|BAD"). The lines go into pages lent for them, as
/// READ_INTO's do: since the trees of hitos N13 and N15 the disk has some 6,000 files, and their
/// lines (some 690 KB) no longer fit in one slot's data (64 KiB). 2 MiB holds three times that.
pub fn verify() -> Result<(i64, Vec<u8>), &'static str> {
    const PAGES: usize = 512;
    let mut frames = Vec::with_capacity(PAGES);
    for _ in 0..PAGES {
        let Some(frame) = memory::alloc_frame() else {
            frames.into_iter().for_each(memory::free_frame);
            return Err("no memory for VERIFY's lines");
        };
        // Zeroed: the server sees these pages, and must not see what they held before.
        unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
        frames.push(frame);
    }
    let me = sched::current_task().0;
    let asked = request(op::VERIFY, 0, 0, (PAGES as u64) * PAGE);
    let slot = loop {
        match send(me, asked, None, &frames, &[]) {
            Ok(slot) => break slot,
            Err(NotSent::Busy) => sched::sleep(1),
            Err(NotSent::Down) => {
                frames.into_iter().for_each(memory::free_frame);
                return Err("the file server is not running");
            }
        }
    };
    let result = loop {
        if let Some(result) = collect(slot) {
            break result;
        }
        sched::sleep(1);
    };
    free(slot);
    // The answer took the pages out of the server; what it wrote is the first `result` bytes.
    let n = (result.max(0) as usize).min(PAGES * PAGE as usize);
    let mut lines = Vec::with_capacity(n);
    for (i, &frame) in frames.iter().enumerate() {
        let from = i * PAGE as usize;
        if from >= n {
            break;
        }
        let take = (n - from).min(PAGE as usize);
        lines.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), take) });
    }
    frames.into_iter().for_each(memory::let_go);
    Ok((result, lines))
}

/// I1: the system volume's own bytes from `position` (a multiple of 4096), into `frames` lent
/// to its server as READ_INTO's are, from a kernel thread: how many it read (0 past the end), or
/// the server's error. What the installer copies, byte for byte.
pub fn read_system(position: u64, frames: &[u64]) -> Result<i64, &'static str> {
    let me = sched::current_task().0;
    let asked = request(op::RAW, 0, position, frames.len() as u64 * PAGE);
    let slot = loop {
        match send_to(SYSTEM, me, asked, None, frames, &[]) {
            Ok(slot) => break slot,
            Err(NotSent::Busy) => sched::sleep(1),
            Err(NotSent::Down) => return Err("the file server is not running"),
        }
    };
    let result = loop {
        if let Some(result) = collect(slot) {
            break result;
        }
        sched::sleep(1);
    };
    free(slot);
    Ok(result)
}

/// I1: the device volume `v` is on, if it has started.
pub fn volume_device(v: usize) -> Option<u16> {
    volume(v).map(|d| d.device)
}

/// The system's disk: its volume's, or, in the rescue (N21), the one whose driver serves only the
/// kernel.
pub fn system_device() -> Option<u16> {
    volume_device(SYSTEM).or_else(partitions::rescue_device)
}

fn request(op: u8, handle: u64, position: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 }
}

/// Why a file could not be read whole: Linux's error number (as execve gives it), and why.
pub type FileError = (i64, &'static str);

const EIO: i64 = 5;
const EACCES: i64 = 13;

/// A whole file of the disk, from a kernel thread (hito N6: a program to load): its kept
/// frames (filled by the server first if they were not kept yet), held for the caller, its
/// attributes, and the path it is, its links followed (mejora 10). Give the frames back with
/// `drop_file`.
pub fn read_file(path: &[u8]) -> Result<(Vec<u64>, Attributes, Vec<u8>), FileError> {
    read_file_as(path, 0)
}

/// `read_file`, opened with credentials `cred` (users.rs; A1: what a process may read, and no
/// more); 0 is the kernel's own.
pub fn read_file_as(path: &[u8], cred: u16) -> Result<(Vec<u64>, Attributes, Vec<u8>), FileError> {
    let down = |_| (EIO, "the file server is not running");
    let (handle, slot) = call(Request { cred, ..request(op::OPEN, 0, 0, 0) }, Some(path)).map_err(down)?;
    let attributes = attributes(slot);
    let resolved = resolved_path(slot);
    free(slot);
    if handle < 0 {
        return Err(if handle == protocol::error::NOT_FOUND {
            (-handle, "no such file on the disk")
        } else {
            (-handle, "it cannot be opened")
        });
    }
    let close = || {
        if let Ok((_, slot)) = call(request(op::CLOSE, handle as u64, 0, 0), None) {
            free(slot);
        }
    };
    if attributes.is_directory() {
        close();
        return Err((EACCES, "it is a folder"));
    }
    let pages = attributes.size.div_ceil(PAGE);
    let me = sched::current_task().0;
    loop {
        match self::pages(attributes.inode, 0, pages) {
            Pages::Ready => break,
            Pages::Filling => sched::sleep(1),
            Pages::Missing { first, count } => {
                let slot = loop {
                    match fill(me, handle as u64, attributes.inode, first, count) {
                        Ok(slot) => break slot,
                        Err(NotSent::Busy) => sched::sleep(1),
                        Err(NotSent::Down) => {
                            close();
                            return Err((EIO, "the file server is not running"));
                        }
                    }
                };
                let result = loop {
                    if let Some(result) = collect(slot) {
                        break result;
                    }
                    sched::sleep(1);
                };
                free(slot);
                if result < 0 {
                    close();
                    return Err((EIO, "it could not be read"));
                }
            }
        }
    }
    close();
    let frames: Vec<u64> = (0..pages).filter_map(|page| take_page(attributes.inode, page)).collect();
    if attributes.writable() {
        forget(attributes.inode); // a file of the writable layer may change: none of it is kept
    }
    if frames.len() as u64 != pages {
        drop_file(frames);
        return Err((EIO, "it could not be read whole"));
    }
    Ok((frames, attributes, resolved))
}

/// The kept pages of `inode` go (those that are filled): the cache lets them go.
fn forget(inode: u64) {
    without_interrupts(|| {
        let kept = kept_pages();
        let pages: Vec<(u64, u64)> = kept.range((inode, 0)..=(inode, u64::MAX)).map(|(&k, _)| k).collect();
        for key in pages {
            if let Some(Kept::Ready(frame)) = kept.get(&key).copied() {
                kept.remove(&key);
                memory::let_go(frame);
            }
        }
    })
}

/// The frames of a file `read_file` gave, let go (they stay kept).
pub fn drop_file(frames: Vec<u64>) {
    for frame in frames {
        memory::let_go(frame);
    }
}

/// A Linux task was freed: its slots are let go (its files were closed when it ended), and a
/// handle an answer it never took had opened goes back.
pub fn ended(id: u64) {
    without_interrupts(|| {
        for v in 0..VOLUMES {
            let Some(d) = volume(v) else { continue };
            for s in 0..SLOTS {
                match d.slots[s] {
                    Slot::Waiting { owner, tag } if owner == id => d.slots[s] = Slot::Abandoned { tag },
                    Slot::Answered { owner, result, .. } if owner == id => {
                        d.slots[s] = Slot::Free;
                        if let Some(handle) = opened(v, d.ops[s], result) {
                            queue_close(handle);
                        }
                    }
                    _ => {}
                }
            }
        }
        flush_closes();
    });
}

/// D8: a USB stick's volume: its file server `fat` started on the driver's channels, with the
/// parameters page (media-protocol.rs) that media.rs fills, for mount `mount`. The volume's own
/// channels and slots are made once, with the first stick, and kept for the next ones.
pub fn start_media(to_driver: u16, from_driver: u16, params: u64, mount: u64) -> Result<(), &'static str> {
    if volume(MEDIA).is_none() {
        let mut d = new_disk_on(u16::MAX, to_driver, from_driver, u16::MAX)?;
        for slot in d.frames.iter_mut() {
            for frame in slot.iter_mut() {
                *frame = memory::alloc_frame().ok_or("out of memory")?;
                unsafe { core::ptr::write_bytes(memory::virt(*frame), 0, PAGE as usize) };
            }
        }
        d.to_fs = channel()?;
        d.answers = channel()?;
        LISTENING[MEDIA].store(d.answers, Ordering::Relaxed);
        without_interrupts(|| unsafe { (*DISKS.get())[MEDIA] = Some(d) });
    }
    let d = volume(MEDIA).unwrap();
    // What the last server never took.
    while ipc::pop(d.to_fs).is_some() {}
    let mut pages = Vec::new();
    for (s, slot) in d.frames.iter().enumerate() {
        for (p, &frame) in slot.iter().enumerate() {
            pages.push((protocol::slot_at(s) + p as u64 * PAGE, frame, USER | WRITABLE | NO_EXECUTE | BORROWED));
        }
    }
    pages.push((crate::media::protocol_media::PARAMS_AT, params, USER | NO_EXECUTE | BORROWED));
    let fs = task::spawn_with(
        "fat",
        programs::FAT,
        mount,
        false,
        &[
            Cap { channel: d.to_fs, rights: RECEIVE },
            Cap { channel: d.answers, rights: SEND },
            Cap { channel: d.to_driver, rights: SEND },
            Cap { channel: d.from_driver, rights: RECEIVE },
        ],
        &pages,
    )?;
    without_interrupts(|| {
        d.fs = fs;
        d.told.clear();
    });
    Ok(())
}

/// D8: the stick's file server's task (0: none).
pub fn media_tasks() -> (u64, u64) {
    volume(MEDIA).map_or((0, 0), |d| (d.driver, d.fs))
}

/// D8: the stick's volume is at `prefix` (/media/<name>) from now on, as mount `number`.
pub fn media_mounted(prefix: Vec<u8>, number: u64) {
    without_interrupts(|| unsafe { *MOUNT.get() = Some(Mount { prefix, number }) });
}

/// D8: the stick's server stops (pulled out, or ejected): what waited for its answer gets EIO.
/// With `unmount`, /media/<name> is the system's again; without, it stays the stick's, and gives
/// EIO, until the stick comes back or is ejected.
pub fn stop_media(unmount: bool) {
    let Some(d) = volume(MEDIA) else { return };
    let fs = d.fs;
    without_interrupts(|| {
        let root = sched::root_of(fs);
        for s in 0..SLOTS {
            if !d.loans[s].is_empty() {
                let lent = core::mem::take(&mut d.loans[s]);
                if let Some(root) = root {
                    for i in 0..lent.len() {
                        memory::release(root, loan_at(s) + i as u64 * PAGE);
                    }
                }
                if let Some((inode, first)) = d.fills[s].take() {
                    for (i, &frame) in lent.iter().enumerate() {
                        kept_pages().remove(&(inode, first + i as u64));
                        memory::let_go(frame);
                    }
                }
            }
            match d.slots[s] {
                Slot::Waiting { owner, tag } => {
                    d.slots[s] = Slot::Answered { owner, tag, result: -EIO };
                    sched::wake_task(owner);
                }
                Slot::Abandoned { .. } => d.slots[s] = Slot::Free,
                _ => {}
            }
        }
        d.told.clear();
        if unmount {
            unsafe { *MOUNT.get() = None };
        }
    });
    if fs != 0 && sched::running(fs) {
        sched::end(fs);
    }
    if fs != 0 {
        let _ = sched::reap(fs);
    }
}
