//! The system calls (helix-user's `call` numbers): what a task can ask the kernel for.
//! Everything a task hands over is checked against its own page tables before the kernel
//! touches it, so a bad pointer is an error for the task and never a fault in the kernel.
//! Every call also goes to the immune system (immune.rs), before it is carried out. A
//! Linux task's calls are Linux's, and go to linux.rs.

use core::sync::atomic::Ordering;

use crate::ipc::{self, Cap, GRANT, MESSAGE, Message, RECEIVE, SEND};
use crate::memory::{self, PAGE, USER_END};
use crate::sched::{self, Personality};
use crate::trap::{TICKS, TrapFrame};
use crate::{immune, linux};

const WRITE: u64 = 0;
const YIELD: u64 = 1;
const TIME: u64 = 2;
const EXIT: u64 = 3;
const NOTHING: u64 = 4;
const CHANNEL: u64 = 5;
const SEND_CALL: u64 = 6;
const RECEIVE_CALL: u64 = 7;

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

#[unsafe(link_section = ".text.hot")]
pub fn dispatch(frame: *mut TrapFrame) -> *mut TrapFrame {
    if sched::current_personality() == Personality::Linux {
        return linux::dispatch(frame);
    }
    let f = unsafe { &mut *frame };
    // A receive that waited and runs again is not a new call: not counted twice.
    if sched::count_syscall() {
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
        let Some(phys) = memory::user_page(root, at & !(PAGE - 1), write) else { return false };
        let n = ((at & !(PAGE - 1)) + PAGE).min(end) - at;
        each((at - ptr) as usize, phys + (at & (PAGE - 1)), n as usize);
        at += n;
    }
    true
}

/// Writes the task's text to the console, one line per call, after the task's name.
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
    let mut message = Message { len: f.rdx as usize, data: [0; MESSAGE], from: id, cap: None };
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
    if !ipc::push(cap.channel, message) {
        return AGAIN;
    }
    sched::wake(cap.channel);
    0
}

/// receive(slot, buffer, its length): the message's length, with the slot of the
/// capability that came with it in rdx (NONE if none) and the sender in r10. With no
/// message waiting, `Err`: the task waits on the channel.
fn receive(f: &mut TrapFrame) -> Result<i64, ()> {
    let Some(cap) = sched::cap(f.rdi) else { return Ok(BAD_CAP) };
    if cap.rights & RECEIVE == 0 {
        return Ok(NO_RIGHT);
    }
    let Some(message) = ipc::peek(cap.channel) else { return Err(()) };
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
    Ok(message.len as i64)
}
