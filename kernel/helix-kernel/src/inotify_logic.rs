//! I2 (docs/ampliacion.md): inotify's logic, with nothing of the kernel in it, so that the host
//! can test it (kernel/inotify-test.rs, `rustc --test`). inotify.rs gives it its descriptors and
//! tells it what changed.
//!
//! An instance (inotify_init) has watches (inotify_add_watch), each a path with the events it
//! wants, and a queue of events, read as Linux's `struct inotify_event`: wd, mask, cookie, len,
//! and the name padded with zeros to a multiple of 16 bytes. As Linux's fsnotify:
//! - a change to something reaches the watches on it (without a name) and, if they are folders,
//!   the watches on its folder (with its name); the folder's first;
//! - IN_ISDIR when it is a folder; IN_DELETE goes to the folder, IN_DELETE_SELF and IN_IGNORED
//!   to what was removed; a rename is IN_MOVED_FROM and IN_MOVED_TO with one cookie, and
//!   IN_MOVE_SELF to what moved, whose watches (and those under it) follow it;
//! - an event equal to the last one queued and not read yet is not queued again; past
//!   MAX_EVENTS, one IN_Q_OVERFLOW (wd -1) and nothing else until it is read;
//! - IN_ONESHOT ends a watch after its first event (IN_IGNORED), IN_MASK_ADD adds to its
//!   events, IN_MASK_CREATE refuses a path watched already (EEXIST), IN_ONLYDIR one that is not a
//!   folder (ENOTDIR).
//!
//! Watches are paths, absolute, not inodes: every change a Linux program makes passes through
//! the personality with its path (inotify.rs). A file with two names is two paths.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub mod mask {
    pub const ACCESS: u32 = 0x1;
    pub const MODIFY: u32 = 0x2;
    pub const ATTRIB: u32 = 0x4;
    pub const CLOSE_WRITE: u32 = 0x8;
    pub const CLOSE_NOWRITE: u32 = 0x10;
    pub const OPEN: u32 = 0x20;
    pub const MOVED_FROM: u32 = 0x40;
    pub const MOVED_TO: u32 = 0x80;
    pub const CREATE: u32 = 0x100;
    pub const DELETE: u32 = 0x200;
    pub const DELETE_SELF: u32 = 0x400;
    pub const MOVE_SELF: u32 = 0x800;
    pub const ALL_EVENTS: u32 = 0xfff;
    pub const UNMOUNT: u32 = 0x2000;
    pub const Q_OVERFLOW: u32 = 0x4000;
    pub const IGNORED: u32 = 0x8000;
    pub const ONLYDIR: u32 = 0x0100_0000;
    pub const DONT_FOLLOW: u32 = 0x0200_0000;
    pub const EXCL_UNLINK: u32 = 0x0400_0000;
    pub const MASK_CREATE: u32 = 0x1000_0000;
    pub const MASK_ADD: u32 = 0x2000_0000;
    pub const ISDIR: u32 = 0x4000_0000;
    pub const ONESHOT: u32 = 0x8000_0000;
}
use mask::*;

/// Linux's /proc/sys/fs/inotify/max_queued_events.
pub const MAX_EVENTS: usize = 16384;
/// Watches an instance may have (Linux counts them per user, from the memory it has).
pub const MAX_WATCHES: usize = 65536;
/// Errors, as positive numbers.
pub const EEXIST: i32 = 17;
pub const ENOTDIR: i32 = 20;
pub const EINVAL: i32 = 22;
pub const ENOSPC: i32 = 28;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub wd: i32,
    pub mask: u32,
    pub cookie: u32,
    pub name: Vec<u8>,
}

impl Event {
    /// Its name's room: with its ending 0, up to a multiple of 16 (none without a name).
    fn name_room(&self) -> usize {
        if self.name.is_empty() { 0 } else { (self.name.len() + 1).div_ceil(16) * 16 }
    }

    pub fn size(&self) -> usize {
        16 + self.name_room()
    }

    fn encode(&self, out: &mut Vec<u8>) {
        let room = self.name_room();
        out.extend_from_slice(&self.wd.to_le_bytes());
        out.extend_from_slice(&self.mask.to_le_bytes());
        out.extend_from_slice(&self.cookie.to_le_bytes());
        out.extend_from_slice(&(room as u32).to_le_bytes());
        out.extend_from_slice(&self.name);
        out.resize(out.len() + room - self.name.len(), 0);
    }
}

#[derive(Clone, Debug)]
pub struct Watch {
    pub wd: i32,
    pub path: Vec<u8>,
    pub mask: u32,
    pub folder: bool,
}

/// What changed, as the personality saw it happen (paths absolute).
#[derive(Clone, Copy, Debug)]
pub enum Change<'a> {
    Created {
        path: &'a [u8],
        folder: bool,
    },
    Deleted {
        path: &'a [u8],
        folder: bool,
    },
    Moved {
        from: &'a [u8],
        to: &'a [u8],
        cookie: u32,
    },
    Modified {
        path: &'a [u8],
    },
    /// Its permissions, owner or dates; `folder` if known.
    Attrib {
        path: &'a [u8],
        folder: bool,
    },
    Opened {
        path: &'a [u8],
        folder: bool,
    },
    Accessed {
        path: &'a [u8],
    },
    Closed {
        path: &'a [u8],
        folder: bool,
        wrote: bool,
    },
    /// A volume mounted at `under` went (a USB stick): its watches end.
    Unmounted {
        under: &'a [u8],
    },
}

/// Its folder and its name: "/a/b" is ("/a", "b"), "/b" is ("/", "b").
pub fn split(path: &[u8]) -> (&[u8], &[u8]) {
    match path.iter().rposition(|&c| c == b'/') {
        Some(0) => (b"/", &path[1..]),
        Some(i) => (&path[..i], &path[i + 1..]),
        None => (b"", path),
    }
}

/// Whether `path` is `top` or inside it.
pub fn under(path: &[u8], top: &[u8]) -> bool {
    path == top || (path.starts_with(top) && (top == b"/" || path.get(top.len()) == Some(&b'/')))
}

#[derive(Default)]
pub struct Instance {
    watches: Vec<Watch>,
    last_wd: i32,
    queue: VecDeque<Event>,
    bytes: usize,
}

impl Instance {
    pub fn new() -> Instance {
        Instance::default()
    }

    #[allow(dead_code)] // the host's tests look at them
    pub fn watches(&self) -> &[Watch] {
        &self.watches
    }

    /// inotify_add_watch of `path` (a folder or not): its watch's number, a new one or the one
    /// it had.
    pub fn add(&mut self, path: &[u8], folder: bool, asked: u32) -> Result<i32, i32> {
        if asked & ALL_EVENTS == 0 || (asked & MASK_ADD != 0 && asked & MASK_CREATE != 0) {
            return Err(EINVAL);
        }
        if asked & ONLYDIR != 0 && !folder {
            return Err(ENOTDIR);
        }
        let kept = asked & (ALL_EVENTS | EXCL_UNLINK | ONESHOT);
        if let Some(w) = self.watches.iter_mut().find(|w| w.path == path) {
            if asked & MASK_CREATE != 0 {
                return Err(EEXIST);
            }
            w.mask = if asked & MASK_ADD != 0 { w.mask | kept } else { kept };
            w.folder = folder;
            return Ok(w.wd);
        }
        if self.watches.len() >= MAX_WATCHES {
            return Err(ENOSPC);
        }
        self.last_wd = self.last_wd.checked_add(1).unwrap_or(1);
        self.watches.push(Watch { wd: self.last_wd, path: path.to_vec(), mask: kept, folder });
        Ok(self.last_wd)
    }

    /// inotify_rm_watch: it ends, with an IN_IGNORED.
    pub fn remove(&mut self, wd: i32) -> Result<(), i32> {
        let i = self.watches.iter().position(|w| w.wd == wd).ok_or(EINVAL)?;
        self.watches.remove(i);
        self.push(Event { wd, mask: IGNORED, cookie: 0, name: Vec::new() });
        Ok(())
    }

    pub fn has_events(&self) -> bool {
        !self.queue.is_empty()
    }

    /// What FIONREAD says: the bytes of what is queued.
    pub fn queued_bytes(&self) -> usize {
        self.bytes
    }

    /// A read of `room` bytes: as many whole events as fit (none if there are none: the reader
    /// waits). EINVAL if not even the first fits, as Linux.
    pub fn read(&mut self, room: usize) -> Result<Vec<u8>, i32> {
        let mut out = Vec::new();
        while let Some(e) = self.queue.front() {
            if out.len() + e.size() > room {
                if out.is_empty() {
                    return Err(EINVAL);
                }
                break;
            }
            let e = self.queue.pop_front().unwrap();
            self.bytes -= e.size();
            e.encode(&mut out);
        }
        Ok(out)
    }

    fn push(&mut self, e: Event) {
        if self.queue.back() == Some(&e) {
            return;
        }
        if self.queue.len() >= MAX_EVENTS {
            let overflow = Event { wd: -1, mask: Q_OVERFLOW, cookie: 0, name: Vec::new() };
            if self.queue.back() != Some(&overflow) {
                self.bytes += overflow.size();
                self.queue.push_back(overflow);
            }
            return;
        }
        self.bytes += e.size();
        self.queue.push_back(e);
    }

    /// `m` (an event and maybe IN_ISDIR) to the watches it reaches: those on `path`'s folder, with
    /// its name, if `folder_too`; then those on `path` itself, without.
    fn deliver(&mut self, path: &[u8], m: u32, cookie: u32, folder_too: bool, itself: bool) {
        let (dir, name) = split(path);
        let mut ended = Vec::new();
        for pass in [0, 1] {
            if (pass == 0 && !folder_too) || (pass == 1 && !itself) {
                continue;
            }
            let mut i = 0;
            while i < self.watches.len() {
                let w = &self.watches[i];
                let reached = if pass == 0 { w.folder && w.path == dir } else { w.path == path };
                if reached && w.mask & m & ALL_EVENTS != 0 {
                    let (wd, oneshot) = (w.wd, w.mask & ONESHOT != 0);
                    let name = if pass == 0 { name.to_vec() } else { Vec::new() };
                    self.push(Event { wd, mask: m, cookie, name });
                    if oneshot {
                        ended.push(wd);
                    }
                }
                i += 1;
            }
        }
        for wd in ended {
            let _ = self.remove(wd);
        }
    }

    /// The watches on `path` and under it end: IN_DELETE_SELF (if `deleted`) and IN_IGNORED.
    fn gone(&mut self, path: &[u8], deleted: bool) {
        let ending: Vec<i32> = self.watches.iter().filter(|w| under(&w.path, path)).map(|w| w.wd).collect();
        for wd in ending {
            if deleted {
                self.push(Event { wd, mask: DELETE_SELF, cookie: 0, name: Vec::new() });
            }
            let _ = self.remove(wd);
        }
    }

    /// Whether `path` is a folder, as far as the watches know: one on it is, or one is under it.
    fn known_folder(&self, path: &[u8]) -> bool {
        self.watches.iter().any(|w| (w.path == path && w.folder) || (w.path.len() > path.len() && under(&w.path, path)))
    }

    /// What changed, to the watches it reaches.
    pub fn notify(&mut self, change: &Change) {
        let dir = |folder: bool| if folder { ISDIR } else { 0 };
        match *change {
            Change::Created { path, folder } => self.deliver(path, CREATE | dir(folder), 0, true, false),
            Change::Deleted { path, folder } => {
                self.deliver(path, DELETE | dir(folder), 0, true, false);
                self.gone(path, true);
            }
            Change::Moved { from, to, cookie } => {
                let folder = self.known_folder(from);
                self.deliver(from, MOVED_FROM | dir(folder), cookie, true, false);
                self.deliver(to, MOVED_TO | dir(folder), cookie, true, false);
                // What was at `to` is replaced; what moved is there now, with its watches.
                if from != to {
                    self.gone(to, true);
                }
                self.deliver(from, MOVE_SELF, 0, false, true);
                for w in self.watches.iter_mut().filter(|w| under(&w.path, from)) {
                    let mut moved = to.to_vec();
                    moved.extend_from_slice(&w.path[from.len()..]);
                    w.path = moved;
                }
            }
            Change::Modified { path } => self.deliver(path, MODIFY, 0, true, true),
            Change::Attrib { path, folder } => {
                let folder = folder || self.known_folder(path);
                self.deliver(path, ATTRIB | dir(folder), 0, true, true)
            }
            Change::Opened { path, folder } => self.deliver(path, OPEN | dir(folder), 0, true, true),
            Change::Accessed { path } => self.deliver(path, ACCESS, 0, true, true),
            Change::Closed { path, folder, wrote } => {
                let m = if wrote { CLOSE_WRITE } else { CLOSE_NOWRITE };
                self.deliver(path, m | dir(folder), 0, true, true)
            }
            Change::Unmounted { under: top } => {
                let ending: Vec<i32> = self.watches.iter().filter(|w| under(&w.path, top)).map(|w| w.wd).collect();
                for wd in ending {
                    self.push(Event { wd, mask: UNMOUNT, cookie: 0, name: Vec::new() });
                    let _ = self.remove(wd);
                }
            }
        }
    }
}
