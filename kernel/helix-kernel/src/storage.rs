//! The disk and its files, outside the kernel (docs/nucleo.md, hito N5). The kernel has no
//! disk or file code: it starts two tasks and passes messages between them and the Linux
//! personality.
//!
//! - `virtio-blk`, the driver, gets the disk's device by a capability (pci.rs) and serves
//!   reads of sectors into its window, pages it shares with the file server.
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
//! The kernel itself only asks `fs` from a kernel thread (`call`, `read_file`).

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, Cap, DEVICE, MESSAGE, Message, RECEIVE, SEND};
use crate::linux::Process;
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
    ATTRIBUTES, Answer, Attributes, DATA_OFFSET, LOAN_SIZE, NO_SLOT, Request, SLOT_DATA, SLOT_PAGES, SLOTS, loan_at, op,
};

/// The disk of hito N5: QEMU's virtio-blk, the modern (virtio 1.0) one.
const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_BLOCK: u16 = 0x1042;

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
    frames: [[u64; SLOT_PAGES as usize]; SLOTS],
    /// The pages lent to `fs` with each slot's request (READ_INTO).
    loans: [Vec<u64>; SLOTS],
    next_tag: u64,
}

/// Bytes `fs` has written into lent pages so far.
static READ_INTO: AtomicU64 = AtomicU64::new(0);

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
    task::spawn(
        "virtio-blk",
        programs::VIRTIO_BLK,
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

/// The disk's device on the PCI bus.
pub fn find_device() -> Result<u16, &'static str> {
    pci::init();
    pci::find(VIRTIO_VENDOR, VIRTIO_BLOCK).ok_or("no virtio-blk device (modern) on the PCI bus")
}

/// The driver started to misbehave (N5.1): with its device and nothing else, it touches the
/// first byte after its device's registers.
pub fn rogue_driver() -> Result<u64, &'static str> {
    let device = find_device()?;
    let none = Cap { channel: 0, rights: 0 };
    task::spawn(
        "virtio-blk",
        programs::VIRTIO_BLK,
        block::start::ROGUE,
        false,
        &[none, none, Cap { channel: device, rights: DEVICE }],
    )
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
        frames,
        loans: [const { Vec::new() }; SLOTS],
        next_tag: 1,
    };
    d.driver = spawn_driver(&d, block::start::SELF_TEST)?;
    // The transfer slots, the kernel's pages, in the server's half: it reads paths there and
    // writes what it answers. Borrowed: they are not the server's to free.
    let mut pages = Vec::new();
    for (s, slot) in d.frames.iter().enumerate() {
        for (p, &frame) in slot.iter().enumerate() {
            pages.push((protocol::slot_at(s) + p as u64 * PAGE, frame, USER | WRITABLE | NO_EXECUTE | BORROWED));
        }
    }
    d.fs = task::spawn_with(
        "fs",
        programs::FS,
        0,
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

/// The keeper: whenever the driver has ended, its device stops reaching memory, and a new
/// one starts with the same capabilities.
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        let d = disk().expect("the disk is started");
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
    block::read_report(&m.data[..m.len])
}

/// Asks the driver to stop in the middle of its `count`th read from now (N5.5).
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
    let s = a.slot as usize;
    let Some(slot) = d.slots.get_mut(s) else { return };
    let ours = matches!(*slot, Slot::Waiting { tag, .. } | Slot::Abandoned { tag } if tag == a.tag);
    if ours && !d.loans[s].is_empty() {
        // The pages lent with it come back: out of the server, and let go.
        let fs = sched::root_of(d.fs).unwrap_or(0);
        for i in 0..core::mem::take(&mut d.loans[s]).len() {
            memory::release(fs, loan_at(s) + i as u64 * PAGE);
        }
        if a.result > 0 {
            READ_INTO.fetch_add(a.result as u64, Ordering::Relaxed);
        }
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

/// Bytes the server has written into lent pages so far (hito N6.6).
pub fn bytes_read_into() -> u64 {
    READ_INTO.load(Ordering::Relaxed)
}

/// Whether the disk has been started: before it, there are no files at all.
pub fn started() -> bool {
    disk().is_some()
}

/// Why a request could not go.
pub enum NotSent {
    /// Every slot is in use: try again later.
    Busy,
    /// There is no file server.
    Down,
}

/// Sends `request` (its slot and tag filled in here) for task `owner`, with `path` in the
/// slot; the slot it got.
pub fn ask(owner: u64, request: Request, path: Option<&[u8]>) -> Result<u8, NotSent> {
    send(owner, request, path, &[])
}

/// Sends a READ_INTO `request` for task `owner`, lending `frames` to the server to fill (at
/// most LOAN_SIZE): they are held until the answer comes.
pub fn ask_into(owner: u64, request: Request, frames: &[u64]) -> Result<u8, NotSent> {
    send(owner, request, None, frames)
}

fn send(owner: u64, mut request: Request, path: Option<&[u8]>, lend: &[u64]) -> Result<u8, NotSent> {
    without_interrupts(|| {
        let d = disk().ok_or(NotSent::Down)?;
        if !sched::running(d.fs) {
            return Err(NotSent::Down);
        }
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
        let data = request.encode();
        let mut message = Message { len: data.len(), data: [0; MESSAGE], from: owner, cap: None, grant: None };
        message.data[..data.len()].copy_from_slice(&data);
        ipc::push(d.to_fs, message);
        d.slots[s] = Slot::Waiting { owner, tag };
        sched::wake(d.to_fs);
        Ok(s as u8)
    })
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

/// From a kernel thread: asks and waits for the answer. Gives (result, slot); the caller
/// frees the slot.
pub fn call(request: Request, path: Option<&[u8]>) -> Result<(i64, u8), &'static str> {
    call_lending(request, path, &[])
}

fn call_lending(request: Request, path: Option<&[u8]>, lend: &[u64]) -> Result<(i64, u8), &'static str> {
    let me = sched::current_task().0;
    let slot = loop {
        match send(me, request, path, lend) {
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

fn request(op: u8, handle: u64, position: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position, length, path: 0 }
}

/// A whole file of the disk, from a kernel thread (hito N6: a program to load): fresh
/// frames the server filled, and its attributes. Give the frames back with `drop_file`.
pub fn read_file(path: &[u8]) -> Result<(Vec<u64>, Attributes), &'static str> {
    let (handle, slot) = call(request(op::OPEN, 0, 0, 0), Some(path))?;
    let attributes = attributes(slot);
    free(slot);
    if handle < 0 {
        return Err(if handle == protocol::error::NOT_FOUND {
            "no such file on the disk"
        } else {
            "it cannot be opened"
        });
    }
    let close = || {
        if let Ok((_, slot)) = call(request(op::CLOSE, handle as u64, 0, 0), None) {
            free(slot);
        }
    };
    if attributes.is_directory() {
        close();
        return Err("it is a folder");
    }
    let pages = attributes.size.div_ceil(PAGE) as usize;
    let mut frames = Vec::with_capacity(pages);
    for _ in 0..pages {
        let Some(frame) = memory::alloc_frame() else {
            close();
            frames.into_iter().for_each(memory::free_frame);
            return Err("out of memory");
        };
        unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
        frames.push(frame);
    }
    let per_loan = (LOAN_SIZE / PAGE) as usize;
    let mut whole = true;
    for (i, chunk) in frames.chunks(per_loan).enumerate() {
        let at = i as u64 * LOAN_SIZE;
        match call_lending(request(op::READ_INTO, handle as u64, at, chunk.len() as u64 * PAGE), None, chunk) {
            Ok((n, slot)) => {
                free(slot);
                whole &= n == (attributes.size - at).min(chunk.len() as u64 * PAGE) as i64;
            }
            Err(_) => whole = false,
        }
    }
    close();
    // Lent and given back, the frames are counted as held: let_go frees them from here on.
    if !whole {
        drop_file(frames);
        return Err("it could not be read whole");
    }
    Ok((frames, attributes))
}

/// The frames of a file `read_file` gave, let go.
pub fn drop_file(frames: Vec<u64>) {
    for frame in frames {
        memory::let_go(frame);
    }
}

/// A Linux task was freed: its slots are let go, and its handles closed.
pub fn ended(id: u64, p: &Process) {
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
    if p.used_disk() {
        let request =
            Request { op: protocol::op::CLOSE_ALL, slot: NO_SLOT, tag: 0, handle: id, position: 0, length: 0, path: 0 };
        let data = request.encode();
        let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
        message.data[..data.len()].copy_from_slice(&data);
        if ipc::push(d.to_fs, message) {
            sched::wake(d.to_fs);
        } else {
            kprintln!("HELIX-KERNEL: disk: could not tell the file server that task {id} ended");
        }
    }
}
