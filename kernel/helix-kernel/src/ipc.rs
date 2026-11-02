//! Channels and capabilities (docs/nucleo.md, hito N3).
//!
//! A channel is a bounded queue of small messages in the kernel. A task never names a
//! channel: it names a slot of its own capability table, and a capability is a channel
//! plus rights (send, receive, grant). A task gets one by creating a channel, or in a
//! message from someone who holds it with the right to grant it, with the same rights or
//! fewer. Nothing else hands out capabilities, so a task can reach only what it was given.

use crate::arch::{Global, without_interrupts};

pub const SEND: u8 = 1;
pub const RECEIVE: u8 = 2;
pub const GRANT: u8 = 4;
pub const ALL: u8 = SEND | RECEIVE | GRANT;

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
}

const EMPTY: Message = Message { len: 0, data: [0; MESSAGE], from: 0, cap: None };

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

/// The oldest message on `channel`, left on it.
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
