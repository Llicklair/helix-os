//! Pipes of the Linux personality (hito N7): 64 KiB each, as on Linux. Reading an empty one
//! waits while someone may still write; writing a full one waits while someone may still
//! read; writing one nobody can read is EPIPE, and SIGPIPE for the writer. A write of up to
//! PIPE_BUF bytes goes in whole or not at all, as POSIX says.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::linux::Step;
use crate::memory;
use crate::sched;
use crate::syscall::copy_user;

/// What a pipe holds at most.
pub const SIZE: usize = 64 << 10;
/// Writes up to this are never split.
const PIPE_BUF: u64 = 4096;

pub struct Pipe {
    data: VecDeque<u8>,
    /// Open ends: the files of each end that are still open somewhere.
    readers: u32,
    writers: u32,
    /// Tasks that wait for it to change (to read or to write): all are woken when it does.
    waiting: Vec<u64>,
    /// A number of its own, for fstat (st_ino).
    pub number: u64,
}

impl Pipe {
    pub fn new(number: u64) -> Self {
        Pipe { data: VecDeque::new(), readers: 1, writers: 1, waiting: Vec::new(), number }
    }

    /// F2: a named pipe's, with no end open yet (fifo.rs opens them).
    pub fn unopened(number: u64) -> Self {
        Pipe { data: VecDeque::new(), readers: 0, writers: 0, waiting: Vec::new(), number }
    }

    /// F2: one more end open, to read or to write; who waits for the pipe looks again.
    pub fn open_end(&mut self, reader: bool) {
        if reader {
            self.readers += 1;
        } else {
            self.writers += 1;
        }
        self.changed();
    }

    /// S3: room for this many bytes now.
    pub fn room(&self) -> usize {
        SIZE - self.data.len()
    }

    /// S3: up to `max` bytes out of it, for the kernel (splice, tee: `keep` leaves them in).
    pub fn take(&mut self, max: usize, keep: bool) -> Vec<u8> {
        let n = max.min(self.data.len());
        let out: Vec<u8> = self.data.iter().take(n).copied().collect();
        if !keep && n > 0 {
            self.data.drain(..n);
            self.changed();
        }
        out
    }

    /// S3: `data` from the kernel into it, as much as fits: how many.
    pub fn put(&mut self, data: &[u8]) -> usize {
        let n = data.len().min(self.room());
        self.data.extend(&data[..n]);
        if n > 0 {
            self.changed();
        }
        n
    }

    /// F2: what is in it goes, as when the last end of a named pipe closes on Linux.
    pub fn empty_out(&mut self) {
        self.data.clear();
    }

    fn changed(&mut self) {
        for id in self.waiting.drain(..) {
            sched::wake_task(id);
        }
    }

    pub fn wait(&mut self, id: u64) {
        if !self.waiting.contains(&id) {
            self.waiting.push(id);
        }
    }

    pub fn close_reader(&mut self) {
        self.readers -= 1;
        self.changed();
    }

    pub fn close_writer(&mut self) {
        self.writers -= 1;
        self.changed();
    }

    pub fn readers(&self) -> u32 {
        self.readers
    }

    pub fn writers(&self) -> u32 {
        self.writers
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// read and readv into `buffers` (already checked writable) for task `id`: what there is,
    /// at most what they hold; 0 once it is empty and nobody can write; or wait.
    pub fn read(&mut self, id: u64, buffers: &[(u64, u64)], nonblocking: bool) -> Step {
        let wanted: u64 = buffers.iter().map(|&(_, len)| len).sum();
        if wanted == 0 {
            return Step::Done(0);
        }
        if self.data.is_empty() {
            if self.writers == 0 {
                return Step::Done(0);
            }
            if nonblocking {
                return Step::Done(-11); // EAGAIN
            }
            self.wait(id);
            return Step::Block;
        }
        let mut total = 0usize;
        for &(at, len) in buffers {
            let n = (len as usize).min(self.data.len());
            if n == 0 {
                break;
            }
            let (front, back) = self.data.as_slices();
            copy_user(at, n as u64, true, |offset, phys, k| {
                let dst = memory::virt(phys);
                let mut i = 0;
                while i < k {
                    let j = offset + i;
                    let src = if j < front.len() { &front[j..] } else { &back[j - front.len()..] };
                    let m = src.len().min(k - i);
                    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst.add(i), m) };
                    i += m;
                }
            });
            self.data.drain(..n);
            total += n;
        }
        self.changed();
        Step::Done(total as i64)
    }

    /// write and writev from `buffers` (already checked readable) for task `id`, which has
    /// written `done` bytes of them so far (it waited): it goes on from there. Gives how many
    /// it wrote in all, or waits; `Err(done)` if nobody can read (EPIPE, and SIGPIPE).
    pub fn write(&mut self, id: u64, buffers: &[(u64, u64)], done: u64, nonblocking: bool) -> Result<Step, u64> {
        if self.readers == 0 {
            return Err(done);
        }
        let total: u64 = buffers.iter().map(|&(_, len)| len).sum();
        let mut written = done;
        let room = (SIZE - self.data.len()) as u64;
        // Up to PIPE_BUF, all at once or nothing yet.
        let fits = total - written <= room || total > PIPE_BUF;
        if fits && room > 0 {
            let mut skip = written;
            for &(at, len) in buffers {
                if skip >= len {
                    skip -= len;
                    continue;
                }
                let n = (len - skip).min((SIZE - self.data.len()) as u64);
                if n == 0 {
                    break;
                }
                let data = &mut self.data;
                copy_user(at + skip, n, false, |_, phys, k| {
                    data.extend(unsafe { core::slice::from_raw_parts(memory::virt(phys), k) });
                });
                written += n;
                skip = 0;
            }
            self.changed();
        }
        if written == total {
            return Ok(Step::Done(total as i64));
        }
        if nonblocking {
            return Ok(Step::Done(if written > 0 { written as i64 } else { -11 })); // EAGAIN
        }
        self.wait(id);
        Ok(Step::Wrote(written))
    }
}
