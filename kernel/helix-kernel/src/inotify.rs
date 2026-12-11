//! I2 (docs/ampliacion.md): inotify for the Linux personality. GLib's file monitors (the
//! desktop's programs, GTK's file chooser), dbus-daemon (its configuration) and WebKit ask for it;
//! until I2 they got ENOSYS and looked again every so often.
//!
//! An instance is a descriptor (`What::Inotify`); what it does is inotify_logic.rs's. The
//! personality tells it what changes (`changed`) where a call that changes something ends well:
//! files made, removed, renamed, written, emptied, their permissions, owner and dates, opened
//! and closed; and a stick that goes. Every change a Linux program makes passes through there;
//! what Hélix's own tasks do to files (a USB stick's server, the kernel itself) is not seen, but
//! for a stick's mount and unmount.
//!
//! A reader of an empty instance waits (`Step::Block`) until an event comes, as an eventfd's.

use alloc::rc::{Rc, Weak};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::arch::Global;
use crate::inotify_logic::{Change, Instance, mask};
use crate::linux::{self, Fd, Open, Step, Task, What};
use crate::sched;
use crate::syscall::copy_to_user;

const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
const AT_FDCWD: u64 = -100i64 as u64;
const EAGAIN: i64 = 11;
const EBADF: i64 = 9;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;

/// An instance, and who waits to read it.
pub struct Inotify {
    pub inner: Instance,
    waiting: Vec<u64>,
}

/// Every instance there is (those whose descriptors all closed are let go here).
static LIVE: Global<Vec<Weak<RefCell<Inotify>>>> = Global::new(Vec::new());
/// The cookie of the next rename.
static COOKIE: AtomicU32 = AtomicU32::new(0);

fn live() -> &'static mut Vec<Weak<RefCell<Inotify>>> {
    unsafe { &mut *LIVE.get() }
}

/// Whether anyone watches anything: a change is not even looked at otherwise.
pub fn watched() -> bool {
    !live().is_empty()
}

/// What changed, to every instance; whoever waits for one that has events now is woken.
pub fn changed(change: Change) {
    let instances = live();
    if instances.is_empty() {
        return;
    }
    instances.retain(|w| w.strong_count() > 0);
    for weak in instances.iter() {
        let Some(rc) = weak.upgrade() else { continue };
        // A change made while an instance is being read (it cannot be: a call is one at a
        // time), or by a descriptor dropped inside one: let it be.
        let Ok(mut n) = rc.try_borrow_mut() else { continue };
        n.inner.notify(&change);
        if n.inner.has_events() {
            for id in n.waiting.drain(..) {
                sched::wake_task(id);
            }
        }
    }
}

/// A rename's cookie, the same for its two events.
pub fn cookie() -> u32 {
    COOKIE.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// inotify_init1(flags) and inotify_init().
pub fn init(p: &mut Task, flags: u64) -> i64 {
    if flags & !(O_NONBLOCK | O_CLOEXEC) != 0 {
        return -EINVAL;
    }
    let Some(fd) = p.free_fd(0) else { return -EMFILE };
    let rc = Rc::new(RefCell::new(Inotify { inner: Instance::new(), waiting: Vec::new() }));
    live().push(Rc::downgrade(&rc));
    let open = Open::new(What::Inotify(rc));
    open.nonblocking.set(flags & O_NONBLOCK != 0);
    p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
    fd as i64
}

fn instance(p: &Task, fd: u64) -> Result<Rc<RefCell<Inotify>>, i64> {
    match p.what(fd) {
        Some(What::Inotify(n)) => Ok(n.clone()),
        Some(_) => Err(-EINVAL),
        None => Err(-EBADF),
    }
}

/// inotify_add_watch(fd, path, mask): the path has to be there, and readable by the process (as
/// on Linux); it is watched by its absolute path.
pub fn add_watch(p: &mut Task, id: u64, fd: u64, at: u64, asked: u64) -> Step {
    let n = match instance(p, fd) {
        Ok(n) => n,
        Err(e) => return Step::Done(e),
    };
    let asked = asked as u32;
    if asked & mask::ALL_EVENTS == 0 {
        return Step::Done(-EINVAL);
    }
    let name = match linux::path(at) {
        Ok(name) => name,
        Err(e) => return Step::Done(e),
    };
    let follow = asked & mask::DONT_FOLLOW == 0;
    let attributes = match linux::look_up_name(p, id, AT_FDCWD, &name, follow) {
        Ok(a) => a,
        Err(step) => return step,
    };
    if !p.creds.may(attributes.uid, attributes.gid, attributes.mode, 4, false) {
        return Step::Done(-EACCES);
    }
    let full = match linux::absolute(p, AT_FDCWD, &name) {
        Ok((full, _)) => full,
        Err(e) => return Step::Done(e),
    };
    let r = n.borrow_mut().inner.add(&full, attributes.is_directory(), asked);
    Step::Done(match r {
        Ok(wd) => wd as i64,
        Err(e) => -(e as i64),
    })
}

/// inotify_rm_watch(fd, wd).
pub fn rm_watch(p: &mut Task, fd: u64, wd: u64) -> i64 {
    let n = match instance(p, fd) {
        Ok(n) => n,
        Err(e) => return e,
    };
    let mut n = n.borrow_mut();
    match n.inner.remove(wd as i32) {
        Ok(()) => {
            for id in n.waiting.drain(..) {
                sched::wake_task(id);
            }
            0
        }
        Err(e) => -(e as i64),
    }
}

/// A read: whole events into the buffers, in order; or EAGAIN, or the thread waits, while there
/// are none.
pub fn read(n: &RefCell<Inotify>, id: u64, nonblocking: bool, buffers: &[(u64, u64)]) -> Step {
    let mut n = n.borrow_mut();
    if !n.inner.has_events() {
        if nonblocking {
            return Step::Done(-EAGAIN);
        }
        if !n.waiting.contains(&id) {
            n.waiting.push(id);
        }
        return Step::Block;
    }
    let room: u64 = buffers.iter().map(|&(_, len)| len).sum();
    let bytes = match n.inner.read(room.min(1 << 20) as usize) {
        Ok(b) => b,
        Err(e) => return Step::Done(-(e as i64)),
    };
    let mut done = 0;
    for &(ptr, len) in buffers {
        let take = (len as usize).min(bytes.len() - done);
        if take > 0 && !copy_to_user(ptr, &bytes[done..done + take]) {
            return Step::Done(-EFAULT);
        }
        done += take;
    }
    Step::Done(done as i64)
}

/// POLLIN with events queued.
pub fn events(n: &RefCell<Inotify>, events: u16) -> u16 {
    if n.borrow().inner.has_events() { events & 1 } else { 0 }
}

/// A poll that waits on it.
pub fn wait(n: &RefCell<Inotify>, id: u64) {
    let mut n = n.borrow_mut();
    if !n.waiting.contains(&id) {
        n.waiting.push(id);
    }
}

/// FIONREAD: the bytes of what is queued.
pub fn queued(n: &RefCell<Inotify>) -> u32 {
    n.borrow().inner.queued_bytes() as u32
}
