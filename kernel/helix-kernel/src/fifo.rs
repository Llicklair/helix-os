//! F2 (docs/ampliacion.md): named pipes (mkfifo) of the Linux personality. The name is the file
//! server's (a node of the writable layer, `fs`'s Kind::Fifo); what goes through it is a pipe of
//! the kernel's (pipes.rs), one for each such file, by its inode, while any end of it is open.
//!
//! Opening one, as Linux 6.8's fifo_open:
//! - to read and write (O_RDWR), at once: one descriptor that is both ends (`What::Fifo`);
//! - to read, at once with O_NONBLOCK; otherwise once a writer opens it (or has it open);
//! - to write, once a reader opens it; with O_NONBLOCK and no reader, ENXIO.
//!
//! A waiting opener holds its end already (as Linux counts it), in its task (`Task::fifo_pending`):
//! the other side's open sees it and goes on, and the waiter takes it when it is woken and makes
//! its call again. A signal that cuts the wait short lets that end go (EINTR). When no end is
//! open any more, what was in the pipe goes, and so does the pipe.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::arch::Global;
use crate::linux::{Fd, Open, Step, Task, What};
use crate::pipes::Pipe;
use crate::sched;

const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
const EINTR: i64 = 4;
const ENXIO: i64 = 6;
const EMFILE: i64 = 24;

/// A named pipe's: its pipe, how many times each end was opened (what a waiter looks for), and
/// who waits for the other end.
struct Named {
    pipe: Rc<RefCell<Pipe>>,
    readers_opened: u64,
    writers_opened: u64,
    waiting: Vec<u64>,
}

/// An opener that waits: the inode, whether it reads, its end, and the other end's count when it
/// began to wait.
pub struct Pending {
    inode: u64,
    reader: bool,
    open: Rc<Open>,
    seen: u64,
}

static NAMED: Global<BTreeMap<u64, Named>> = Global::new(BTreeMap::new());

fn named() -> &'static mut BTreeMap<u64, Named> {
    unsafe { &mut *NAMED.get() }
}

/// The named pipe of `inode`; those no end has open any more go (and what they held).
fn of(inode: u64) -> &'static mut Named {
    named().retain(|&i, n| {
        let p = n.pipe.borrow();
        i == inode || p.readers() > 0 || p.writers() > 0 || !n.waiting.is_empty()
    });
    named().entry(inode).or_insert_with(|| Named {
        pipe: Rc::new(RefCell::new(Pipe::unopened(inode))),
        readers_opened: 0,
        writers_opened: 0,
        waiting: Vec::new(),
    })
}

fn install(p: &mut Task, open: Rc<Open>, flags: u64) -> Step {
    let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
    open.nonblocking.set(flags & O_NONBLOCK != 0);
    p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
    Step::Done(fd as i64)
}

/// An end newly open: counted, and whoever waits for this side runs again.
fn opened(n: &mut Named, reader: bool) {
    if n.pipe.borrow().readers() == 0 && n.pipe.borrow().writers() == 0 {
        n.pipe.borrow_mut().empty_out();
    }
    n.pipe.borrow_mut().open_end(reader);
    if reader {
        n.readers_opened += 1;
    } else {
        n.writers_opened += 1;
    }
    for id in n.waiting.drain(..) {
        sched::wake_task(id);
    }
}

/// open of the named pipe of `inode` (its name the file server's), as `flags` say.
pub fn open(p: &mut Task, id: u64, inode: u64, flags: u64) -> Step {
    let n = of(inode);
    let access = flags & 3;
    if access == 2 {
        opened(n, true);
        opened(n, false);
        return install(p, Open::new(What::Fifo(n.pipe.clone())), flags);
    }
    let reader = access == 0;
    // Its call again, after the wait: the other side opened meanwhile, or is open. (A pending end
    // of another open than this one goes.)
    if let Some(w) = p.fifo_pending.take()
        && w.inode == inode
        && w.reader == reader
    {
        let other_now = if reader { n.writers_opened } else { n.readers_opened };
        let other_open = if reader { n.pipe.borrow().writers() } else { n.pipe.borrow().readers() };
        if other_now != w.seen || other_open > 0 {
            return install(p, w.open, flags);
        }
        return wait(p, id, n, w);
    }
    if !reader && flags & O_NONBLOCK != 0 && n.pipe.borrow().readers() == 0 {
        return Step::Done(-ENXIO);
    }
    opened(n, reader);
    let open = Open::new(if reader { What::Reads(n.pipe.clone()) } else { What::Writes(n.pipe.clone()) });
    let other_open = if reader { n.pipe.borrow().writers() } else { n.pipe.borrow().readers() };
    if flags & O_NONBLOCK != 0 || other_open > 0 {
        return install(p, open, flags);
    }
    let seen = if reader { n.writers_opened } else { n.readers_opened };
    wait(p, id, n, Pending { inode, reader, open, seen })
}

/// The opener waits for the other side, holding its end; a signal first lets it go (EINTR).
fn wait(p: &mut Task, id: u64, n: &mut Named, w: Pending) -> Step {
    if crate::signals::cut_short() {
        return Step::Done(-EINTR);
    }
    if !n.waiting.contains(&id) {
        n.waiting.push(id);
    }
    p.fifo_pending = Some(w);
    Step::Block
}
