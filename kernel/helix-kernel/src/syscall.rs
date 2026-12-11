//! The system calls (helix-user's `call` numbers): what a task can ask the kernel for.
//! Everything a task hands over is checked against its own page tables before the kernel
//! touches it, so a bad pointer is an error for the task and never a fault in the kernel.
//! Every call also goes to the immune system (immune.rs), before it is carried out. A
//! Linux task's calls are Linux's, and go to linux.rs (from trap.rs).

use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use crate::ipc::{self, Cap, DEVICE, GRANT, GRANT_PAGES, Grant, MESSAGE, Message, RECEIVE, SEND};
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, RECEIVED, SHARED, USER, USER_END, WRITABLE};
use crate::sched::{self, Personality};
use crate::trap::{TICKS, TrapFrame};
use crate::{immune, input, linux, net, pci, sound, storage};

const WRITE: u64 = 0;
const YIELD: u64 = 1;
const TIME: u64 = 2;
const EXIT: u64 = 3;
const NOTHING: u64 = 4;
const CHANNEL: u64 = 5;
const SEND_CALL: u64 = 6;
const RECEIVE_CALL: u64 = 7;
// Hito N5: drivers, and pages shared by message.
const DEVICE_CONFIG: u64 = 8;
const MAP_DEVICE: u64 = 9;
const DMA: u64 = 10;
const SHARE: u64 = 11;
const UNMAP: u64 = 12;
/// Hito N9: fresh pages for the task itself (the file server's memory).
const MEMORY: u64 = 13;
/// Hito N12: sleeping until a tick (a driver that polls, between looks). Woken, the call runs
/// again, so it is given the tick and not a length.
const SLEEP: u64 = 14;
/// ampliacion.md, D7: a port of a legacy device's (the i8042's 0x60 and 0x64), read and written.
const PORT_IN: u64 = 15;
const PORT_OUT: u64 = 16;
/// Hito N16: pages of the task's own memory become its code (`code_call`).
const CODE: u64 = 17;
/// Hito N16: the thread's GS base, as Linux's arch_prctl ARCH_SET_GS gives its own tasks (N9). A
/// driver of Linux reads its stack canary at %gs:0x28 (linuxkpi).
const GS: u64 = 18;
/// D3 (irq.rs): the device's interrupts on (irq_enable(slot)), and waiting for one, no later than
/// a tick (irq_wait(slot, until)): woken, the call runs again.
const IRQ_ENABLE: u64 = 19;
const IRQ_WAIT: u64 = 20;

const NO_RIGHT: i64 = -1;
const BAD_CAP: i64 = -9;
const AGAIN: i64 = -11;
/// The law forbids it.
const FORBIDDEN: i64 = -13;
const FAULT: i64 = -14;
const INVALID: i64 = -22;
const NO_ROOM: i64 = -24;
const NO_CALL: i64 = -38;

/// The most a task may write to the console in one call.
const MAX_WRITE: u64 = 4096;
/// No capability given with a message (helix-user's NONE).
const NONE: u64 = u64::MAX;

#[inline(never)]
#[unsafe(link_section = ".text.hot.2")]
pub fn dispatch(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    // A receive that waited and runs again is not a new call: not counted twice.
    // A run of waits (yield, or sleep, the same one again and again) is told to the immune engine
    // as one: a driver that polls waits so by the hundred thousand, as many as the time it waits,
    // which says nothing of what it does (docs/nucleo.md, N14: they filled what the first boot
    // keeps, and virtio-blk was limited for a yield more). A cycle of different calls, as N3.4's
    // rogue service spinning on time, nothing and yield, is told whole. All are counted as the
    // task's calls.
    if sched::count_syscall() && sched::told(f.rax, matches!(f.rax, YIELD | SLEEP)) {
        let (id, name) = sched::current_task();
        immune::syscall(id, name, f.rax, Personality::Helix);
    }
    let result = match f.rax {
        WRITE => write(f.rdi, f.rsi),
        YIELD => {
            f.rax = 0;
            return sched::yield_now(frame);
        }
        TIME => TICKS.load(Ordering::Relaxed) as i64,
        EXIT => return sched::exit_current(f.rdi),
        NOTHING => 0,
        CHANNEL => channel(),
        SEND_CALL => send(f),
        RECEIVE_CALL => match receive(f) {
            Ok(result) => result,
            Err(()) => return sched::block_on(sched::cap(f.rdi).map_or(0, |c| c.channel), frame),
        },
        DEVICE_CONFIG => device_config(f.rdi, f.rsi),
        MAP_DEVICE => map_device(f.rdi, f.rsi, f.rdx),
        DMA => dma(f.rdi, f.rsi, f.rdx, f.r10),
        SHARE => share(f),
        UNMAP => unmap(f.rdi, f.rsi),
        MEMORY => memory_call(f.rdi, f.rsi),
        CODE => code_call(f.rdi, f.rsi),
        GS if f.rdi < USER_END => {
            sched::set_gs_base(f.rdi);
            0
        }
        GS => INVALID,
        PORT_IN => match legacy_port(f.rdi, f.rsi) {
            Some(port) => crate::arch::inb(port) as i64,
            None => NO_RIGHT,
        },
        PORT_OUT => match legacy_port(f.rdi, f.rsi) {
            Some(port) => {
                crate::arch::outb(port, f.rdx as u8);
                0
            }
            None => NO_RIGHT,
        },
        IRQ_ENABLE => match device(f.rdi) {
            Some(n) => crate::irq::enable(n),
            None => BAD_CAP,
        },
        IRQ_WAIT => match device(f.rdi) {
            Some(n) => match crate::irq::wait(n, f.rsi, frame) {
                Ok(result) => result,
                Err(next) => return next,
            },
            None => BAD_CAP,
        },
        SLEEP if TICKS.load(Ordering::Relaxed) < f.rdi => return sched::wait_until(f.rdi, frame),
        SLEEP => 0,
        _ => NO_CALL,
    };
    f.rax = result as u64;
    frame
}

/// Copies `out.len()` bytes of the task's memory at `ptr`; false if any of it is not the
/// task's to read.
pub fn copy_from_user(ptr: u64, out: &mut [u8]) -> bool {
    copy_user(ptr, out.len() as u64, false, |at, phys, n| unsafe {
        core::ptr::copy_nonoverlapping(memory::virt(phys), out.as_mut_ptr().add(at), n)
    })
}

/// Copies `data` into the task's memory at `ptr`; false if any of it is not the task's to
/// write (and then nothing is written).
pub fn copy_to_user(ptr: u64, data: &[u8]) -> bool {
    if !copy_user(ptr, data.len() as u64, true, |_, _, _| {}) {
        return false;
    }
    copy_user(ptr, data.len() as u64, true, |at, phys, n| unsafe {
        core::ptr::copy_nonoverlapping(data.as_ptr().add(at), memory::virt(phys), n)
    })
}

/// Walks `len` bytes of the task's memory at `ptr` page by page, calling `each(offset,
/// physical address, bytes)`; false at the first page the task may not use that way.
pub fn copy_user(ptr: u64, len: u64, write: bool, mut each: impl FnMut(usize, u64, usize)) -> bool {
    let Some(end) = ptr.checked_add(len) else { return false };
    if end > USER_END {
        return false;
    }
    let root = sched::current_root();
    let mut at = ptr;
    while at < end {
        let page = at & !(PAGE - 1);
        // A Linux task's memory that is not touched yet gets its page now (hito N8).
        let phys = match memory::user_page(root, page, write) {
            Some(phys) => phys,
            None if linux::demand(page, write) => match memory::user_page(root, page, write) {
                Some(phys) => phys,
                None => return false,
            },
            None => return false,
        };
        let n = ((at & !(PAGE - 1)) + PAGE).min(end) - at;
        each((at - ptr) as usize, phys + (at & (PAGE - 1)), n as usize);
        at += n;
    }
    true
}

/// Writes the task's text to the console, one line per call, after the task's name. Out of
/// line: not on the way of a message.
#[inline(never)]
fn write(ptr: u64, len: u64) -> i64 {
    if len > MAX_WRITE {
        return INVALID;
    }
    let mut text = [0u8; MAX_WRITE as usize];
    if !copy_from_user(ptr, &mut text[..len as usize]) {
        return FAULT;
    }
    if len > 0 {
        let line = core::str::from_utf8(&text[..len as usize]).unwrap_or("(not UTF-8)");
        kprintln!("HELIX-TASK {}: {}", sched::current_name(), line.trim_end());
    }
    len as i64
}

/// A new channel, and a capability for it with every right, in a free slot.
#[inline(never)]
fn channel() -> i64 {
    let Some(channel) = ipc::create() else { return NO_ROOM };
    match sched::add_cap(Cap { channel, rights: ipc::ALL }) {
        Some(slot) => slot as i64,
        None => NO_ROOM,
    }
}

/// send(slot, data, length, slot to grant or NONE, rights to grant).
fn send(f: &TrapFrame) -> i64 {
    let Some(cap) = sched::cap(f.rdi) else { return BAD_CAP };
    if cap.rights & SEND == 0 {
        return NO_RIGHT;
    }
    if f.rdx > MESSAGE as u64 {
        return INVALID;
    }
    let (id, name) = sched::current_task();
    let mut message = Message { len: f.rdx as usize, data: [0; MESSAGE], from: id, cap: None, grant: None };
    if !copy_from_user(f.rsi, &mut message.data[..message.len]) {
        return FAULT;
    }
    if f.r10 != NONE {
        let Some(given) = sched::cap(f.r10) else { return BAD_CAP };
        let rights = f.r8 as u8;
        // Only with the right to grant, and never more rights than are held.
        if given.rights & GRANT == 0 || rights == 0 || f.r8 > 0xff || rights & !given.rights != 0 {
            return NO_RIGHT;
        }
        message.cap = Some(Cap { channel: given.channel, rights });
    }
    if !immune::law_allows(id, name, cap.channel) {
        return FORBIDDEN;
    }
    deliver(cap.channel, message)
}

/// Puts `message` on `channel`, or hands it to the kernel if the kernel is who listens there
/// (the file server's answers, storage.rs; a keyboard's or a mouse's events, input.rs). In
/// line: it is on the way of every send.
#[inline(always)]
fn deliver(channel: u16, message: Message) -> i64 {
    if storage::listens(channel) {
        storage::answer(channel, &message);
        return 0;
    }
    if input::listens(channel) {
        input::deliver(channel, &message);
        return 0;
    }
    // ampliacion.md, D4: the sound card's driver: its pages, its answers, what it played.
    if sound::listens(channel) {
        sound::deliver(&message);
        return 0;
    }
    // Hito N15: the network stack's answers fill their slot, and its events update the
    // readiness table and wake whoever waits on those handles (net.rs).
    if net::listens_answers(channel) {
        net::answer(&message);
        return 0;
    }
    if net::listens_events(channel) {
        net::event(&message);
        return 0;
    }
    if !ipc::push(channel, message) {
        return AGAIN;
    }
    sched::wake(channel);
    0
}

/// receive(slot, buffer, its length): the message's length, with the slot of the
/// capability that came with it in rdx (NONE if none), the sender in r10, and where the
/// pages shared with it were mapped in r8 and how many in r9 (0 and 0 if none). With no
/// message waiting, `Err`: the task waits on the channel.
fn receive(f: &mut TrapFrame) -> Result<i64, ()> {
    let Some(cap) = sched::cap(f.rdi) else { return Ok(BAD_CAP) };
    if cap.rights & RECEIVE == 0 {
        return Ok(NO_RIGHT);
    }
    // Hito N15: with bit 0 of r10, an empty channel answers AGAIN instead of waiting (the
    // network stack's task polls its frames and its requests in one loop).
    let Some(message) = ipc::peek(cap.channel) else { return if f.r10 & 1 != 0 { Ok(AGAIN) } else { Err(()) } };
    let n = message.len.min(f.rdx as usize);
    // Everything that can fail is checked before the message leaves the channel.
    if !copy_user(f.rsi, n as u64, true, |_, _, _| {}) {
        return Ok(FAULT);
    }
    if message.cap.is_some() && !sched::has_free_slot() {
        return Ok(NO_ROOM);
    }
    let message = ipc::pop(cap.channel).expect("the message just seen");
    copy_to_user(f.rsi, &message.data[..n]);
    f.rdx = match message.cap {
        Some(given) => sched::add_cap(given).map_or(NONE, |slot| slot as u64),
        None => NONE,
    };
    f.r10 = message.from;
    (f.r8, f.r9) = match message.grant {
        Some(i) => map_grant(i),
        None => (0, 0),
    };
    Ok(message.len as i64)
}

/// The pages of grant `i` in the receiving task: (where, how many). They go to a place of
/// its half that nothing has used, read-only unless they were shared to be written, never
/// executable, and never its own. Out of line, as every call that is not a message's: the
/// way of a message has to stay small (`.text.hot`).
#[inline(never)]
fn map_grant(i: u8) -> (u64, u64) {
    let grant = ipc::take_grant(i);
    let root = sched::current_root();
    let at = sched::received_room(grant.count as u64);
    let flags = USER | NO_EXECUTE | SHARED | RECEIVED | if grant.writable { WRITABLE } else { 0 };
    for (p, &frame) in grant.frames[..grant.count].iter().enumerate() {
        memory::map(root, at + p as u64 * PAGE, frame, flags);
    }
    (at, grant.count as u64)
}

/// The device capability in `slot`: its device's number.
fn device(slot: u64) -> Option<u16> {
    sched::cap(slot).filter(|c| c.rights & DEVICE != 0).map(|c| c.channel)
}

/// D7: `port`, if the device capability in `slot` is a legacy device's that has it (the i8042:
/// 0x60 and 0x64). No task touches any other port: `in` and `out` themselves fault in ring 3.
#[inline(never)]
fn legacy_port(slot: u64, port: u64) -> Option<u16> {
    (device(slot) == Some(pci::LEGACY_I8042) && (port == 0x60 || port == 0x64)).then_some(port as u16)
}

/// device_config(slot, buffer): the device's configuration space, 256 bytes.
#[inline(never)]
fn device_config(slot: u64, at: u64) -> i64 {
    let Some(n) = device(slot) else { return BAD_CAP };
    let mut space = [0u8; 256];
    if !pci::config(n, &mut space) {
        return BAD_CAP;
    }
    if copy_to_user(at, &space) { 256 } else { FAULT }
}

/// map_device(slot, bar, at): the device's registers in that BAR, mapped at `at`; their size.
#[inline(never)]
fn map_device(slot: u64, bar: u64, at: u64) -> i64 {
    let Some(n) = device(slot) else { return BAD_CAP };
    match pci::map_bar(n, bar, sched::current_root(), at) {
        Some(size) => size as i64,
        None => INVALID,
    }
}

/// dma(slot, at, pages, addresses): fresh pages for the device's DMA at `at`, and their
/// physical addresses written to `addresses` (8 bytes each). With pci::CONTIGUOUS in `pages`
/// (hito N16), they are one run of frames, below 4 GiB.
#[inline(never)]
fn dma(slot: u64, at: u64, pages: u64, out: u64) -> i64 {
    let Some(n) = device(slot) else { return BAD_CAP };
    let count = pages & !pci::CONTIGUOUS;
    if count == 0 || count > pci::MAX_DMA_PAGES || !copy_user(out, count * 8, true, |_, _, _| {}) {
        return INVALID;
    }
    let mut phys = Vec::with_capacity(count as usize);
    if !pci::dma(n, sched::current_task().0, sched::current_root(), at, pages, &mut phys) {
        return NO_ROOM;
    }
    let bytes: Vec<u8> = phys.iter().flat_map(|p| p.to_le_bytes()).collect();
    copy_to_user(out, &bytes);
    count as i64
}

/// share(slot, data, length, at, pages, writable): a message, as `send`, that brings
/// `pages` pages of the task's own from `at`, to be read (and written, if `writable` and
/// they are writable) by whoever receives it. Only the task's own pages: not borrowed, not
/// a device's, not shared with it by someone else.
#[inline(never)]
fn share(f: &TrapFrame) -> i64 {
    let Some(cap) = sched::cap(f.rdi) else { return BAD_CAP };
    if cap.rights & SEND == 0 {
        return NO_RIGHT;
    }
    let (at, count, writable) = (f.r10, f.r8, f.r9 != 0);
    if f.rdx > MESSAGE as u64 || count == 0 || count > GRANT_PAGES as u64 || at % PAGE != 0 || f.r9 > 1 {
        return INVALID;
    }
    let root = sched::current_root();
    let mut grant = Grant { frames: [0; GRANT_PAGES], count: count as usize, writable };
    for p in 0..count {
        let Some(page) = at.checked_add(p * PAGE).filter(|&a| a < USER_END) else { return FAULT };
        let Some((frame, flags)) = memory::page(root, page) else { return FAULT };
        if flags & USER == 0 || flags & (BORROWED | RECEIVED) != 0 || (writable && flags & WRITABLE == 0) {
            return NO_RIGHT;
        }
        grant.frames[p as usize] = frame;
    }
    let (id, name) = sched::current_task();
    let mut message = Message { len: f.rdx as usize, data: [0; MESSAGE], from: id, cap: None, grant: None };
    if !copy_from_user(f.rsi, &mut message.data[..message.len]) {
        return FAULT;
    }
    if !immune::law_allows(id, name, cap.channel) {
        return FORBIDDEN;
    }
    if storage::listens(cap.channel) {
        return NO_RIGHT; // the kernel takes no pages
    }
    let Some(i) = ipc::keep_grant(grant) else { return AGAIN };
    message.grant = Some(i);
    if ipc::queued(cap.channel) == ipc::QUEUE {
        ipc::take_grant(i);
        return AGAIN;
    }
    // The frames are held for the receiver from now on; the sender's pages become shared.
    for p in 0..count {
        let page = at + p * PAGE;
        let (frame, flags) = memory::page(root, page).expect("checked above");
        if flags & SHARED == 0 {
            memory::remap(root, page, frame, flags | SHARED);
        }
        memory::hold(frame);
    }
    deliver(cap.channel, message)
}

/// unmap(at, pages): the task lets go of its pages there; how many were mapped.
#[inline(never)]
/// memory(at, pages): `pages` fresh zeroed pages at `at`, the task's to read and write, never
/// to run (W^X). Where something is mapped already, or past the task's half, INVALID; with
/// no memory left, NO_ROOM, and nothing is mapped. At most 16 MiB at a time.
fn memory_call(at: u64, pages: u64) -> i64 {
    if at % PAGE != 0
        || at < PAGE
        || pages == 0
        || pages > 4096
        || at.checked_add(pages * PAGE).is_none_or(|e| e > USER_END)
    {
        return INVALID;
    }
    let root = sched::current_root();
    if (0..pages).any(|p| memory::page(root, at + p * PAGE).is_some()) {
        return INVALID;
    }
    for p in 0..pages {
        let Some(frame) = memory::alloc_frame() else {
            for q in 0..p {
                memory::release(root, at + q * PAGE);
            }
            return NO_ROOM;
        };
        unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
        memory::map(root, at + p * PAGE, frame, memory::USER | memory::WRITABLE | memory::NO_EXECUTE);
    }
    0
}

/// Hito N16: `pages` pages at `at`, of the task's own memory (`memory`: its own frames, writable,
/// not running), become code it can run and can no longer write. One way only: a page is never
/// writable and runnable at once (W^X), and nothing makes code writable again; to change it, a
/// task unmaps it and asks for fresh memory. `linuxkpi` loads a Linux driver so, untouched: it
/// writes the module's sections and their relocations, then makes them code.
///
/// Only the task's own frames: not a device's registers, a boot file's pages (BORROWED), nor
/// memory it shares with another task or was given by one (SHARED, RECEIVED), which another
/// holder could go on writing after it became code here.
fn code_call(at: u64, pages: u64) -> i64 {
    if at % PAGE != 0
        || at < PAGE
        || pages == 0
        || pages > 4096
        || at.checked_add(pages * PAGE).is_none_or(|e| e > USER_END)
    {
        return INVALID;
    }
    let root = sched::current_root();
    let own = |flags: u64| {
        flags & (memory::USER | memory::WRITABLE | memory::NO_EXECUTE)
            == memory::USER | memory::WRITABLE | memory::NO_EXECUTE
            && flags & (memory::BORROWED | memory::SHARED | memory::RECEIVED) == 0
    };
    let mut found = alloc::vec::Vec::with_capacity(pages as usize);
    for p in 0..pages {
        match memory::page(root, at + p * PAGE) {
            Some((frame, flags)) if own(flags) => found.push((frame, flags)),
            _ => return INVALID,
        }
    }
    for (p, (frame, flags)) in found.into_iter().enumerate() {
        memory::remap(root, at + p as u64 * PAGE, frame, flags & !(memory::WRITABLE | memory::NO_EXECUTE));
    }
    0
}

fn unmap(at: u64, pages: u64) -> i64 {
    if at % PAGE != 0 || pages > 1 << 20 || at.checked_add(pages * PAGE).is_none_or(|e| e > USER_END) {
        return INVALID;
    }
    let root = sched::current_root();
    (0..pages).filter(|p| memory::release(root, at + p * PAGE)).count() as i64
}
