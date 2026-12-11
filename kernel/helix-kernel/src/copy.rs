//! S3 (docs/ampliacion.md): sendfile, splice, tee and copy_file_range of the Linux personality:
//! bytes from one descriptor to another without going through the program's memory. coreutils'
//! cp asks copy_file_range first, Python's shutil sendfile, BusyBox's cat sendfile; until S3 they
//! got ENOSYS and copied through a buffer of their own.
//!
//! What is between: files of the disk (through the file server, 64 KiB a request) and pipes,
//! named or not (pipes.rs). A socket is not (EINVAL: the program copies it itself, as it does when
//! Linux says so).
//!
//! A call may take several requests and waits: what it has moved, what it read and has not put
//! yet, and which request it waits for are its task's (`Task::copying`), so that the call made
//! again goes on where it was. Read bytes are never lost: they wait for room. A signal before a
//! wait ends the call with what it moved (EINTR if nothing), as Linux's.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::linux::{Step, Task, What, ask, ask_with, request};
use crate::pipes::Pipe;
use crate::storage::protocol::{SLOT_DATA, op};
use crate::syscall::{copy_from_user, copy_to_user};
use crate::{signals, storage};

const SPLICE_F_NONBLOCK: u64 = 2;
const SPLICE_FLAGS: u64 = 1 | 2 | 4 | 8;
const EBADF: i64 = 9;
const EAGAIN: i64 = 11;
const EINTR: i64 = 4;
const EFAULT: i64 = 14;
const EISDIR: i64 = 21;
const EINVAL: i64 = 22;
const ESPIPE: i64 = 29;
const EPIPE: i64 = 32;

/// What a call in the middle of a copy has done and holds.
#[derive(Default)]
pub struct Copying {
    done: u64,
    held: Vec<u8>,
    /// The request it waits for the answer of: a read of this many bytes, or the write of `held`.
    reading: Option<u64>,
    writing: bool,
}

/// One end of a copy.
enum End {
    /// A file of the disk: its handle, its path (for inotify), and the offset given (pread's and
    /// pwrite's way: the file's own position stays), if one was.
    Disk {
        handle: u64,
        path: Vec<u8>,
        at: Option<u64>,
    },
    Pipe {
        pipe: Rc<RefCell<Pipe>>,
        nonblocking: bool,
    },
}

/// The end `fd` is, to read from it (`reading`) or write to it.
fn end(p: &Task, fd: u64, reading: bool, at: Option<u64>, nonblocking: bool) -> Result<End, i64> {
    let Some(open) = p.file(fd) else { return Err(-EBADF) };
    let nonblocking = nonblocking || open.nonblocking.get();
    match &open.what {
        What::Disk { directory: true, .. } => Err(-EISDIR),
        What::Disk { access, .. } if (reading && *access == 1) || (!reading && *access == 0) => Err(-EBADF),
        What::Disk { handle, path, .. } => Ok(End::Disk { handle: *handle, path: path.clone(), at }),
        What::Reads(_) | What::Writes(_) | What::Fifo(_) if at.is_some() => Err(-ESPIPE),
        What::Reads(pipe) if reading => Ok(End::Pipe { pipe: pipe.clone(), nonblocking }),
        What::Writes(pipe) if !reading => Ok(End::Pipe { pipe: pipe.clone(), nonblocking }),
        What::Fifo(pipe) => Ok(End::Pipe { pipe: pipe.clone(), nonblocking }),
        What::Reads(_) | What::Writes(_) => Err(-EBADF),
        _ => Err(-EINVAL),
    }
}

/// An offset a program gave by its address (none for 0): it has to be there and not negative.
fn offset(at: u64) -> Result<Option<u64>, i64> {
    if at == 0 {
        return Ok(None);
    }
    let mut b = [0u8; 8];
    if !copy_from_user(at, &mut b) {
        return Err(-EFAULT);
    }
    let v = i64::from_le_bytes(b);
    if v < 0 { Err(-EINVAL) } else { Ok(Some(v as u64)) }
}

/// The call ends: what it moved (or `error`, if nothing), and its state goes.
fn finish(p: &mut Task, error: Option<i64>) -> Step {
    let done = p.copying.take().map_or(0, |c| c.done);
    Step::Done(match error {
        Some(e) if done == 0 => e,
        _ => done as i64,
    })
}

/// It waits for `pipe` to change, unless a signal is there already: then it ends now.
fn wait(p: &mut Task, id: u64, pipe: &Rc<RefCell<Pipe>>) -> Step {
    if signals::cut_short() {
        return finish(p, Some(-EINTR));
    }
    pipe.borrow_mut().wait(id);
    Step::Block
}

/// Up to `count` bytes from `src` to `dst` (`keep`: tee's, which leaves them in the source pipe).
fn run(p: &mut Task, id: u64, src: &End, dst: &End, count: u64, keep: bool) -> Step {
    loop {
        let st = p.copying.get_or_insert_with(Copying::default);
        if st.held.is_empty() && !st.writing {
            if st.done >= count && st.reading.is_none() {
                return finish(p, None);
            }
            let room = match dst {
                End::Pipe { pipe, .. } => pipe.borrow().room(),
                End::Disk { .. } => SLOT_DATA,
            };
            let want = (count - st.done).min(SLOT_DATA as u64).min(room as u64);
            let data = match src {
                End::Disk { handle, at, .. } => {
                    // A read asked already: its answer, whatever room there is now.
                    let len = match st.reading {
                        Some(len) => len,
                        None if want == 0 => return full(p, id, dst),
                        None => want,
                    };
                    st.reading = Some(len);
                    let asked = match at {
                        Some(base) => request(op::READ_AT, *handle, base + st.done, len),
                        None => request(op::READ, *handle, 0, len),
                    };
                    let (n, slot) = match ask(p, id, asked, None) {
                        Ok(answer) => answer,
                        Err(step) => return step,
                    };
                    let st = p.copying.get_or_insert_with(Copying::default);
                    st.reading = None;
                    if n < 0 {
                        storage::free(slot);
                        return finish(p, Some(n));
                    }
                    let mut data = alloc::vec![0u8; n as usize];
                    storage::data(slot, 0, &mut data);
                    storage::free(slot);
                    data
                }
                End::Pipe { pipe, nonblocking } => {
                    if want == 0 {
                        return full(p, id, dst);
                    }
                    let data = pipe.borrow_mut().take(want as usize, keep);
                    if data.is_empty() {
                        let done = st.done;
                        if pipe.borrow().writers() == 0 || done > 0 {
                            return finish(p, None);
                        }
                        if *nonblocking {
                            return finish(p, Some(-EAGAIN));
                        }
                        return wait(p, id, pipe);
                    }
                    data
                }
            };
            if data.is_empty() {
                return finish(p, None); // the end of the file
            }
            let st = p.copying.get_or_insert_with(Copying::default);
            st.held = data;
            if keep {
                // tee: what it read stays in the source; it puts it once, and is done.
                if let End::Pipe { pipe, .. } = dst {
                    let n = pipe.borrow_mut().put(&st.held);
                    st.done += n as u64;
                    st.held.clear();
                }
                return finish(p, None);
            }
        }
        match dst {
            End::Disk { handle, at, .. } => {
                let st = p.copying.get_or_insert_with(Copying::default);
                let len = st.held.len() as u64;
                let asked = match at {
                    Some(base) => request(op::WRITE_AT, *handle, base + st.done, len),
                    None => request(op::WRITE, *handle, 0, len),
                };
                st.writing = true;
                let held = core::mem::take(&mut st.held);
                let answer = ask_with(p, id, asked, None, &held);
                let st = p.copying.get_or_insert_with(Copying::default);
                st.held = held;
                let (n, slot) = match answer {
                    Ok(answer) => answer,
                    Err(step) => return step,
                };
                storage::free(slot);
                st.writing = false;
                if n <= 0 {
                    return finish(p, Some(if n < 0 { n } else { -EINVAL }));
                }
                st.done += n as u64;
                st.held.drain(..(n as usize).min(st.held.len()));
                if (n as u64) < len {
                    return finish(p, None); // the disk is full: what it wrote
                }
            }
            End::Pipe { pipe, .. } => {
                if pipe.borrow().readers() == 0 {
                    signals::send_thread(
                        id,
                        signals::SIGPIPE,
                        signals::Info { code: signals::SI_USER, pid: p.pid as u32, status: 0, value: 0 },
                    );
                    return finish(p, Some(-EPIPE));
                }
                let st = p.copying.get_or_insert_with(Copying::default);
                let n = pipe.borrow_mut().put(&st.held);
                st.done += n as u64;
                st.held.drain(..n);
                if !st.held.is_empty() {
                    return wait(p, id, pipe);
                }
            }
        }
    }
}

/// The destination pipe is full: what was moved, or EAGAIN, or a wait for room.
fn full(p: &mut Task, id: u64, dst: &End) -> Step {
    let done = p.copying.as_ref().map_or(0, |c| c.done);
    match dst {
        End::Pipe { .. } if done > 0 => finish(p, None),
        End::Pipe { nonblocking: true, .. } => finish(p, Some(-EAGAIN)),
        End::Pipe { pipe, .. } => {
            let pipe = pipe.clone();
            wait(p, id, &pipe)
        }
        End::Disk { .. } => finish(p, None),
    }
}

/// I2: what a copy changed, to inotify.
fn tell(step: &Step, src: &End, dst: &End) {
    if !matches!(step, Step::Done(n) if *n > 0) || !crate::inotify::watched() {
        return;
    }
    if let End::Disk { path, .. } = src {
        crate::inotify::changed(crate::inotify_logic::Change::Accessed { path });
    }
    if let End::Disk { path, .. } = dst {
        crate::inotify::changed(crate::inotify_logic::Change::Modified { path });
    }
}

/// The offset at `at` moves on by what the call moved.
fn advance(step: &Step, at: u64, base: Option<u64>) {
    if let (Step::Done(n), Some(base)) = (step, base)
        && *n > 0
    {
        copy_to_user(at, &(base + *n as u64).to_le_bytes());
    }
}

/// sendfile(out_fd, in_fd, offset, count): from a file of the disk (Linux's needs one that can be
/// mapped) to a file or a pipe.
pub fn sendfile(p: &mut Task, id: u64, out: u64, input: u64, at: u64, count: u64) -> Step {
    let base = match offset(at) {
        Ok(b) => b,
        Err(e) => return Step::Done(e),
    };
    let src = match end(p, input, true, base, false) {
        Ok(e @ End::Disk { .. }) => e,
        Ok(End::Pipe { .. }) => return Step::Done(-EINVAL),
        Err(e) => return Step::Done(e),
    };
    let dst = match end(p, out, false, None, false) {
        Ok(e) => e,
        Err(e) => return Step::Done(e),
    };
    if (count as i64) < 0 {
        return Step::Done(-EINVAL);
    }
    let step = run(p, id, &src, &dst, count, false);
    advance(&step, at, base);
    tell(&step, &src, &dst);
    step
}

/// copy_file_range(fd_in, off_in, fd_out, off_out, len, flags): file to file.
pub fn copy_file_range(
    p: &mut Task,
    id: u64,
    (input, at_in): (u64, u64),
    (out, at_out): (u64, u64),
    len: u64,
    flags: u64,
) -> Step {
    if flags != 0 {
        return Step::Done(-EINVAL);
    }
    let (base_in, base_out) = match (offset(at_in), offset(at_out)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Step::Done(e),
    };
    let src = match end(p, input, true, base_in, false) {
        Ok(e @ End::Disk { .. }) => e,
        Ok(End::Pipe { .. }) => return Step::Done(-EINVAL),
        Err(e) => return Step::Done(e),
    };
    let dst = match end(p, out, false, base_out, false) {
        Ok(e @ End::Disk { .. }) => e,
        Ok(End::Pipe { .. }) => return Step::Done(-EINVAL),
        Err(e) => return Step::Done(e),
    };
    let step = run(p, id, &src, &dst, len, false);
    advance(&step, at_in, base_in);
    advance(&step, at_out, base_out);
    tell(&step, &src, &dst);
    step
}

/// splice(fd_in, off_in, fd_out, off_out, len, flags): one of the two a pipe (EINVAL otherwise),
/// and not the same pipe.
pub fn splice(
    p: &mut Task,
    id: u64,
    (input, at_in): (u64, u64),
    (out, at_out): (u64, u64),
    len: u64,
    flags: u64,
) -> Step {
    if flags & !SPLICE_FLAGS != 0 {
        return Step::Done(-EINVAL);
    }
    let nonblocking = flags & SPLICE_F_NONBLOCK != 0;
    let (base_in, base_out) = match (offset(at_in), offset(at_out)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Step::Done(e),
    };
    let (src, dst) = match (end(p, input, true, base_in, nonblocking), end(p, out, false, base_out, nonblocking)) {
        (Ok(s), Ok(d)) => (s, d),
        (Err(e), _) | (_, Err(e)) => return Step::Done(e),
    };
    match (&src, &dst) {
        (End::Disk { .. }, End::Disk { .. }) => return Step::Done(-EINVAL),
        (End::Pipe { pipe: a, .. }, End::Pipe { pipe: b, .. }) if Rc::ptr_eq(a, b) => return Step::Done(-EINVAL),
        _ => {}
    }
    let step = run(p, id, &src, &dst, len, false);
    advance(&step, at_in, base_in);
    advance(&step, at_out, base_out);
    tell(&step, &src, &dst);
    step
}

/// tee(fd_in, fd_out, len, flags): what is in one pipe, also into another, left in the first.
pub fn tee(p: &mut Task, id: u64, input: u64, out: u64, len: u64, flags: u64) -> Step {
    if flags & !SPLICE_FLAGS != 0 {
        return Step::Done(-EINVAL);
    }
    let nonblocking = flags & SPLICE_F_NONBLOCK != 0;
    let (src, dst) = match (end(p, input, true, None, nonblocking), end(p, out, false, None, nonblocking)) {
        (Ok(s @ End::Pipe { .. }), Ok(d @ End::Pipe { .. })) => (s, d),
        (Ok(_), Ok(_)) => return Step::Done(-EINVAL),
        (Err(e), _) | (_, Err(e)) => return Step::Done(e),
    };
    if let (End::Pipe { pipe: a, .. }, End::Pipe { pipe: b, .. }) = (&src, &dst)
        && Rc::ptr_eq(a, b)
    {
        return Step::Done(-EINVAL);
    }
    run(p, id, &src, &dst, len, true)
}
