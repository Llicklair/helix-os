//! Channels and capabilities (docs/nucleo.md, hito N3).
//!
//! A channel is a bounded queue of small messages in the kernel. A task never names a
//! channel: it names a slot of its own capability table, and a capability is a channel
//! plus rights (send, receive, grant). A task gets one by creating a channel, or in a
//! message from someone who holds it with the right to grant it, with the same rights or
//! fewer. Nothing else hands out capabilities, so a task can reach only what it was given.
//!
//! A message can also bring pages (hito N5): the sender's own, shared with whoever receives
//! it, with the sender's rights or fewer (syscall.rs, `share`). The frames travel in a grant
//! beside the message, held for the receiver from the moment they are sent.

use crate::arch::{Global, without_interrupts};

pub const SEND: u8 = 1;
pub const RECEIVE: u8 = 2;
pub const GRANT: u8 = 4;
pub const ALL: u8 = SEND | RECEIVE | GRANT;
/// The capability names a device (its number in pci.rs), not a channel: its holder, the
/// device's driver, may map the device's registers and get memory for its DMA. Only the
/// kernel hands these out, and they cannot be granted on.
pub const DEVICE: u8 = 8;

/// Slots in each task's capability table.
pub const SLOTS: usize = 16;
/// Messages a channel holds before a send gets `AGAIN`.
pub const QUEUE: usize = 16;
/// The most bytes a message carries.
pub const MESSAGE: usize = 64;
const CHANNELS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cap {
    pub channel: u16,
    pub rights: u8,
}

#[derive(Clone, Copy)]
pub struct Message {
    pub len: usize,
    pub data: [u8; MESSAGE],
    /// The task that sent it.
    pub from: u64,
    /// A capability granted with it.
    pub cap: Option<Cap>,
    /// Pages shared with it: their grant (`take_grant`).
    pub grant: Option<u8>,
}

const EMPTY: Message = Message { len: 0, data: [0; MESSAGE], from: 0, cap: None, grant: None };

/// The most pages one message brings.
pub const GRANT_PAGES: usize = 32;
const GRANTS: usize = 16;

/// Pages on their way: their frames (held for the receiver) and whether it may write them.
#[derive(Clone, Copy)]
pub struct Grant {
    pub frames: [u64; GRANT_PAGES],
    pub count: usize,
    pub writable: bool,
}

static GRANT_TABLE: Global<[Option<Grant>; GRANTS]> = Global::new([None; GRANTS]);

/// Keeps `grant` until its message is received; `None` when too many are on their way.
pub fn keep_grant(grant: Grant) -> Option<u8> {
    without_interrupts(|| {
        let table = unsafe { &mut *GRANT_TABLE.get() };
        let i = table.iter().position(|g| g.is_none())?;
        table[i] = Some(grant);
        Some(i as u8)
    })
}

/// The grant kept as `i`, given to its receiver.
pub fn take_grant(i: u8) -> Grant {
    without_interrupts(|| unsafe { (*GRANT_TABLE.get())[i as usize].take().expect("a grant taken twice") })
}

struct Channel {
    queue: [Message; QUEUE],
    head: usize,
    len: usize,
}

static TABLE: Global<[Option<Channel>; CHANNELS]> = Global::new([const { None }; CHANNELS]);

/// A new channel; `None` when there is no room for another.
pub fn create() -> Option<u16> {
    without_interrupts(|| {
        let table = unsafe { &mut *TABLE.get() };
        let i = table.iter().position(|c| c.is_none())?;
        table[i] = Some(Channel { queue: [EMPTY; QUEUE], head: 0, len: 0 });
        Some(i as u16)
    })
}

/// Queues `message` on `channel`; false when the queue is full.
pub fn push(channel: u16, message: Message) -> bool {
    without_interrupts(|| {
        let Some(c) = (unsafe { &mut *TABLE.get() }).get_mut(channel as usize).and_then(|c| c.as_mut()) else {
            return false;
        };
        if c.len == QUEUE {
            return false;
        }
        c.queue[(c.head + c.len) % QUEUE] = message;
        c.len += 1;
        true
    })
}

/// The oldest message on `channel`, left on it. In line: it is on the way of every receive
/// (out of line, a message round trip cost 10 000 cycles more under emulation, hito N5).
#[inline(always)]
pub fn peek(channel: u16) -> Option<Message> {
    without_interrupts(|| {
        let c = (unsafe { &*TABLE.get() }).get(channel as usize)?.as_ref()?;
        (c.len > 0).then(|| c.queue[c.head])
    })
}

/// The oldest message on `channel`, taken off it.
pub fn pop(channel: u16) -> Option<Message> {
    without_interrupts(|| {
        let c = (unsafe { &mut *TABLE.get() }).get_mut(channel as usize)?.as_mut()?;
        if c.len == 0 {
            return None;
        }
        let m = c.queue[c.head];
        c.head = (c.head + 1) % QUEUE;
        c.len -= 1;
        Some(m)
    })
}

/// Messages waiting on `channel`.
pub fn queued(channel: u16) -> usize {
    without_interrupts(|| unsafe { (*TABLE.get()).get(channel as usize).and_then(|c| c.as_ref()).map_or(0, |c| c.len) })
}
