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

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, Cap, DEVICE, MESSAGE, Message, RECEIVE, SEND};
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, SHARED, USER, WRITABLE};
use crate::sched::{self, Ending};
use crate::{pci, programs, task};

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
    SLOTS, loan_at, op,
};

/// The disk of hito N5: QEMU's virtio-blk, the modern (virtio 1.0) one.
const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_BLOCK: u16 = 0x1042;
/// ampliacion.md, D1: an NVMe controller, by its class code (mass storage, non-volatile
/// memory, NVM Express), whoever made it.
const NVME_CLASS: [u8; 3] = [0x01, 0x08, 0x02];
/// ampliacion.md, D6: an AHCI controller, for SATA disks (mass storage, SATA, AHCI 1.0).
const AHCI_CLASS: [u8; 3] = [0x01, 0x06, 0x01];

/// The driver of disk device `device`: its task's name and its program.
fn driver_program(device: u16) -> (&'static str, &'static [u8]) {
    match pci::get(device) {
        Some(d) if d.vendor == VIRTIO_VENDOR && d.device == VIRTIO_BLOCK => ("virtio-blk", programs::VIRTIO_BLK),
        Some(d) if d.class == AHCI_CLASS => ("ahci", programs::AHCI),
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

static DISK: Global<Option<Disk>> = Global::new(None);
/// The channel the kernel takes the server's answers from (u16::MAX before it starts):
/// apart from DISK, because every send looks at it.
#[unsafe(link_section = ".data.hot")]
static LISTENING: AtomicU16 = AtomicU16::new(u16::MAX);

fn disk() -> Option<&'static mut Disk> {
    unsafe { (*DISK.get()).as_mut() }
}

fn channel() -> Result<u16, &'static str> {
    ipc::create().ok_or("no room for another channel")
}

fn spawn_driver(d: &Disk, arg: u64) -> Result<u64, &'static str> {
    let (name, program) = driver_program(d.device);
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
/// AHCI controller (D6).
pub fn find_device() -> Result<u16, &'static str> {
    pci::init();
    pci::find(VIRTIO_VENDOR, VIRTIO_BLOCK)
        .or_else(|| pci::find_class(NVME_CLASS))
        .or_else(|| pci::find_class(AHCI_CLASS))
        .ok_or("no disk on the PCI bus (neither a modern virtio-blk, nor an NVMe or AHCI controller)")
}

/// The driver started to misbehave (N5.1): with its device and nothing else, it touches the
/// first byte after its device's registers.
pub fn rogue_driver() -> Result<u64, &'static str> {
    let device = find_device()?;
    let none = Cap { channel: 0, rights: 0 };
    let (name, program) = driver_program(device);
    task::spawn(name, program, block::start::ROGUE, false, &[none, none, Cap { channel: device, rights: DEVICE }])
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
    let mut frames = [[0u64; SLOT_PAGES as usize]; SLOTS];
    for slot in frames.iter_mut() {
        for frame in slot.iter_mut() {
            *frame = memory::alloc_frame().ok_or("out of memory")?;
            unsafe { core::ptr::write_bytes(memory::virt(*frame), 0, PAGE as usize) };
        }
    }
    let mut d = Disk {
        device,
        to_driver: channel()?,
        from_driver: channel()?,
        reports: channel()?,
        to_fs: channel()?,
        answers: channel()?,
        driver: 0,
        fs: 0,
        keeper: 0,
        restarts: 0,
        stopped: None,
        slots: [Slot::Free; SLOTS],
        ops: [0; SLOTS],
        frames,
        loans: [const { Vec::new() }; SLOTS],
        fills: [None; SLOTS],
        disk_bytes: 0,
        next_tag: 1,
    };
    d.driver = spawn_driver(&d, block::start::SELF_TEST)?;
    if let Some(p) = pci::get(device) {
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
    if let Some(seal) = crate::seal::SEAL {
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
    LISTENING.store(d.answers, Ordering::Relaxed);
    without_interrupts(|| unsafe { *DISK.get() = Some(d) });
    let keeper = sched::spawn_kernel("disk keeper", keeper, 0, false).ok_or("no thread for the keeper")?;
    without_interrupts(|| disk().unwrap().keeper = keeper);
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
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        let d = disk().expect("the disk is started");
        let cut = CUT.load(Ordering::SeqCst);
        if cut != 0 && !sched::running(d.driver) {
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
            match spawn_driver(d, number) {
                Ok(id) => {
                    without_interrupts(|| d.driver = id);
                    sched::keep(id, d.keeper);
                    kprintln!("HELIX-KERNEL: disk: the driver ended ({ending:?}); started again (start {number})");
                }
                Err(why) => kprintln!("HELIX-KERNEL: disk: the driver ended and cannot start again: {why}"),
            }
        }
        sched::sleep(2000);
    }
}

/// The driver's self-test report, once it has come.
pub fn report() -> Option<block::Report> {
    let d = disk()?;
    let m = ipc::pop(d.reports)?;
    let report = block::read_report(&m.data[..m.len])?;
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
    LISTENING.load(Ordering::Relaxed) == channel
}

/// An answer of the file server: its slot gets it, and whoever waits runs.
pub fn answer(m: &Message) {
    let Some(a) = Answer::decode(&m.data[..m.len]) else { return };
    let Some(d) = disk() else { return };
    flush_closes(d);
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
    if ours && forgets {
        forget_changed(&d.frames[s]);
    }
    match *slot {
        Slot::Waiting { owner, tag } if tag == a.tag => {
            *slot = Slot::Answered { owner, tag, result: a.result };
            sched::wake_task(owner);
        }
        Slot::Abandoned { tag } if tag == a.tag => *slot = Slot::Free,
        _ => {}
    }
}

/// Forgets the kept pages of the inodes a SYNC's answer in the slot of `frames` lists (all of
/// the disk's, for u64::MAX). Pages mapped by a process stay with it; none is kept for the
/// next.
fn forget_changed(frames: &[u64; SLOT_PAGES as usize]) {
    let word = |i: usize| -> u64 {
        let at = DATA_OFFSET + i * 8;
        let page = memory::virt(frames[at / PAGE as usize]);
        unsafe { (page.add(at % PAGE as usize) as *const u64).read_unaligned() }
    };
    let count = word(0);
    if count == u64::MAX {
        let mut inodes: Vec<u64> = kept_pages().keys().map(|&(inode, _)| inode).filter(|&i| i < LAYER_INODES).collect();
        inodes.dedup();
        for inode in inodes {
            forget(inode);
        }
        return;
    }
    for i in 0..count.min((SLOT_DATA / 8 - 1) as u64) as usize {
        forget(word(1 + i));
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
        disk().expect("sent").fills[slot as usize] = Some((inode, first));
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

/// The file server's address space (hito N9: where the pages of its writable layer are).
pub fn server_root() -> Option<u64> {
    sched::root_of(disk()?.fs)
}

fn send(owner: u64, mut request: Request, path: Option<&[u8]>, lend: &[u64], data: &[u8]) -> Result<u8, NotSent> {
    without_interrupts(|| {
        let d = disk().ok_or(NotSent::Down)?;
        if !sched::running(d.fs) {
            return Err(NotSent::Down);
        }
        flush_closes(d);
        let s = d.slots.iter().position(|s| *s == Slot::Free).ok_or(NotSent::Busy)?;
        if ipc::queued(d.to_fs) == ipc::QUEUE {
            return Err(NotSent::Busy);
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
        Ok(s as u8)
    })
}

fn message_of(request: &Request) -> Message {
    let data = request.encode();
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: HOLDER, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    message
}

/// Closes server handle `handle` without waiting for the answer (nobody waits for it): the
/// last of the processes that shared a file let it go (hito N7).
pub fn close_handle(handle: u64) {
    without_interrupts(|| {
        let (handles, count) = unsafe { &mut *TO_CLOSE.get() };
        if *count < handles.len() {
            handles[*count] = handle;
            *count += 1;
        }
        if let Some(d) = disk() {
            flush_closes(d);
        }
    })
}

/// Sends the closes that wait, while the server's queue has room.
fn flush_closes(d: &mut Disk) {
    let (handles, count) = unsafe { &mut *TO_CLOSE.get() };
    while *count > 0 {
        if ipc::queued(d.to_fs) == ipc::QUEUE {
            return;
        }
        let handle = handles[*count - 1];
        let close =
            Request { op: op::CLOSE, slot: NO_SLOT, tag: 0, handle, position: 0, length: 0, path: 0, confined: 0 };
        ipc::push(d.to_fs, message_of(&close));
        sched::wake(d.to_fs);
        *count -= 1;
    }
}

/// The result in `slot`, once its answer has come (the slot stays the caller's until
/// `free`).
pub fn collect(slot: u8) -> Option<i64> {
    without_interrupts(|| match disk()?.slots[slot as usize] {
        Slot::Answered { result, .. } => Some(result),
        _ => None,
    })
}

pub fn free(slot: u8) {
    without_interrupts(|| {
        if let Some(d) = disk() {
            d.slots[slot as usize] = Slot::Free;
        }
    })
}

/// `out.len()` bytes of the data `slot` holds, from `offset`.
pub fn data(slot: u8, offset: usize, out: &mut [u8]) {
    let Some(d) = disk() else { return };
    let mut done = 0;
    while done < out.len() && offset + done < SLOT_DATA {
        let at = DATA_OFFSET + offset + done;
        let (page, within) = (at / PAGE as usize, at % PAGE as usize);
        let n = (PAGE as usize - within).min(out.len() - done).min(SLOT_DATA - offset - done);
        let src = unsafe { memory::virt(d.frames[slot as usize][page]).add(within) };
        unsafe { core::ptr::copy_nonoverlapping(src, out[done..].as_mut_ptr(), n) };
        done += n;
    }
}

/// The attributes the server wrote in `slot`.
pub fn attributes(slot: u8) -> Attributes {
    let Some(d) = disk() else { return Attributes::default() };
    let page = unsafe { core::slice::from_raw_parts(memory::virt(d.frames[slot as usize][0]), ATTRIBUTES) };
    Attributes::decode(page)
}

/// The path the server says a file it opened is, its links followed (OPEN and CREATE, hito
/// N10): after the attributes in `slot`.
pub fn resolved_path(slot: u8) -> Vec<u8> {
    let Some(d) = disk() else { return Vec::new() };
    let page = unsafe { core::slice::from_raw_parts(memory::virt(d.frames[slot as usize][0]), PAGE as usize) };
    let rest = &page[ATTRIBUTES..];
    rest[..rest.iter().position(|&c| c == 0).unwrap_or(0)].to_vec()
}

/// From a kernel thread: asks and waits for the answer. Gives (result, slot); the caller
/// frees the slot.
pub fn call(request: Request, path: Option<&[u8]>) -> Result<(i64, u8), &'static str> {
    call_with(request, path, &[])
}

/// `call`, with `data` in the slot's data (mejora 10: CONFINE).
pub fn call_with(request: Request, path: Option<&[u8]>, data: &[u8]) -> Result<(i64, u8), &'static str> {
    let me = sched::current_task().0;
    let slot = loop {
        match send(me, request, path, &[], data) {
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

fn request(op: u8, handle: u64, position: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0 }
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
    let down = |_| (EIO, "the file server is not running");
    let (handle, slot) = call(request(op::OPEN, 0, 0, 0), Some(path)).map_err(down)?;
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

/// A Linux task was freed: its slots are let go (its files were closed when it ended).
pub fn ended(id: u64) {
    let Some(d) = disk() else { return };
    without_interrupts(|| {
        for slot in d.slots.iter_mut() {
            match *slot {
                Slot::Waiting { owner, tag } if owner == id => *slot = Slot::Abandoned { tag },
                Slot::Answered { owner, .. } if owner == id => *slot = Slot::Free,
                _ => {}
            }
        }
    });
}
