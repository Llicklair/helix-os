//! A1 (docs/ampliacion.md): installed programs, which run when the person approves them. With the
//! seal (hito N11) only what is on the sealed disk is code; a file elsewhere is code too if the
//! SHA-256 of its whole content is in the list of what the person approved (person.rs, a
//! proposal `program <path>`), as macOS's Gatekeeper lets a program run that someone vouches for.
//!
//! The list is kept on the data volume (V1), in /home/.helix/programs, of user 0 and 0600, so that
//! no program reads or changes it; the kernel reads it the first time it is needed. With no data
//! volume it lives in memory only. A kernel thread hashes what a process asks (a proposal, an
//! mmap with PROT_EXEC), with that process's credentials, and keeps the list on the disk.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::sha256::Sha256;
use crate::storage::protocol::{Request, op};
use crate::{memory, sched, storage};

const LIST: &[u8] = b"/home/.helix/programs";
const FOLDER: &[u8] = b"/home/.helix";
/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
// Linux's open flags, as CREATE takes them.
const O_WRONLY: u64 = 1;
const O_CREAT: u64 = 0o100;
const O_TRUNC: u64 = 0o1000;

static APPROVED: Global<BTreeSet<[u8; 32]>> = Global::new(BTreeSet::new());
static LOADED: AtomicBool = AtomicBool::new(false);
/// The list changed since it was last kept on the disk.
static DIRTY: AtomicBool = AtomicBool::new(false);
static THREAD: AtomicU64 = AtomicU64::new(0);

struct Job {
    task: u64,
    path: Vec<u8>,
    cred: u16,
    /// The file's SHA-256 and size, or why not.
    answer: Option<Result<([u8; 32], u64), i64>>,
}

static JOBS: Global<Vec<Job>> = Global::new(Vec::new());

fn jobs() -> &'static mut Vec<Job> {
    unsafe { &mut *JOBS.get() }
}

fn approved_set() -> &'static mut BTreeSet<[u8; 32]> {
    unsafe { &mut *APPROVED.get() }
}

/// Whether `sha` is approved. From a kernel thread (the list is read from the disk the first
/// time).
pub fn approved(sha: &[u8; 32]) -> bool {
    load();
    without_interrupts(|| approved_set().contains(sha))
}

/// Whether `sha` is in the list as it is in memory now (from a system call: the thread that
/// answered a process has read the list from the disk already).
pub fn approved_now(sha: &[u8; 32]) -> bool {
    without_interrupts(|| approved_set().contains(sha))
}

/// The person approved `sha` (person.rs): in the list from now on, and on the disk soon.
pub fn approve(sha: [u8; 32]) {
    without_interrupts(|| approved_set().insert(sha));
    DIRTY.store(true, Ordering::SeqCst);
    wake();
}

/// The SHA-256 of a whole file, from its frames.
pub fn hash_frames(frames: &[u64], size: u64) -> [u8; 32] {
    let mut sha = Sha256::new();
    for (i, &frame) in frames.iter().enumerate() {
        let n = (size as usize).saturating_sub(i * 4096).min(4096);
        sha.update(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
    }
    sha.finish()
}

fn wake() {
    let mut thread = THREAD.load(Ordering::Relaxed);
    if thread == 0 {
        let Some(t) = sched::spawn_kernel("approvals", worker, 0, false) else { return };
        thread = t;
        THREAD.store(t, Ordering::Relaxed);
    }
    sched::wake_thread(thread);
}

/// Task `task` asks for the SHA-256 and size of the file at `path`, read with credentials
/// `cred` (users.rs): the thread works it out. False if it could not start.
pub fn ask(task: u64, path: &[u8], cred: u16) -> bool {
    without_interrupts(|| {
        jobs().retain(|j| j.task != task);
        jobs().push(Job { task, path: path.to_vec(), cred, answer: None });
    });
    wake();
    THREAD.load(Ordering::Relaxed) != 0
}

/// Whether task `task` asked, and the answer has not come yet.
pub fn waiting(task: u64) -> bool {
    without_interrupts(|| jobs().iter().any(|j| j.task == task && j.answer.is_none()))
}

/// The answer to task `task`, once it has come, for `path`: (SHA-256, size), or an error.
pub fn answer(task: u64, path: &[u8]) -> Option<Result<([u8; 32], u64), i64>> {
    without_interrupts(|| {
        let i = jobs().iter().position(|j| j.task == task && j.path == path && j.answer.is_some())?;
        jobs().remove(i).answer
    })
}

/// The list, from the data volume, the first time (from a kernel thread).
fn load() {
    if LOADED.load(Ordering::SeqCst) || !storage::started() {
        return;
    }
    LOADED.store(true, Ordering::SeqCst);
    if !storage::data_volume() {
        return;
    }
    let Ok((frames, attributes, _)) = storage::read_file(LIST) else { return };
    let mut text = Vec::with_capacity(attributes.size as usize);
    for (i, &frame) in frames.iter().enumerate() {
        let n = (attributes.size as usize).saturating_sub(i * 4096).min(4096);
        text.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
    }
    storage::drop_file(frames);
    let digit = |c: u8| (c as char).to_digit(16);
    let mut read = 0;
    for line in text.split(|&c| c == b'\n').filter(|l| l.len() == 64) {
        let mut sha = [0u8; 32];
        let good = line.chunks(2).zip(sha.iter_mut()).all(|(pair, b)| match (digit(pair[0]), digit(pair[1])) {
            (Some(h), Some(l)) => {
                *b = (h * 16 + l) as u8;
                true
            }
            _ => false,
        });
        if good {
            without_interrupts(|| approved_set().insert(sha));
            read += 1;
        }
    }
    kprintln!("HELIX-KERNEL: approvals: {read} program(s) the person approved, from the data volume");
}

fn request(op: u8, handle: u64, position: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 }
}

/// Asks the file server as the kernel, and lets the slot go: the result.
fn call(r: Request, path: Option<&[u8]>, data: &[u8]) -> i64 {
    match storage::call_with(r, path, data) {
        Ok((n, slot)) => {
            storage::free(slot);
            n
        }
        Err(_) => -5,
    }
}

/// Keeps the list on the data volume: the folder and the file, user 0's, then a commit.
fn keep() -> bool {
    let mut text = Vec::new();
    for sha in without_interrupts(|| approved_set().iter().copied().collect::<Vec<_>>()) {
        for b in sha {
            text.extend_from_slice(&[b"0123456789abcdef"[(b >> 4) as usize], b"0123456789abcdef"[(b & 15) as usize]]);
        }
        text.push(b'\n');
    }
    call(request(op::MKDIR, 0, 0o700, 0), Some(FOLDER), &[]);
    call(request(op::CHOWN, 0, 0, 0), Some(FOLDER), &[]);
    call(request(op::CHMOD, 0, 0o700, 0), Some(FOLDER), &[]);
    let handle = call(request(op::CREATE, 0, 0o600, O_WRONLY | O_CREAT | O_TRUNC), Some(LIST), &[]);
    if handle < 0 {
        return false;
    }
    let wrote = call(request(op::WRITE, handle as u64, 0, text.len() as u64), None, &text);
    call(request(op::CLOSE, handle as u64, 0, 0), None, &[]);
    call(request(op::CHOWN, 0, 0, 0), Some(LIST), &[]);
    call(request(op::CHMOD, 0, 0o600, 0), Some(LIST), &[]);
    wrote == text.len() as i64 && call(request(op::SYNC, 0, 0, 0), None, &[]) >= 0
}

extern "sysv64" fn worker(_: u64) -> ! {
    loop {
        load();
        if DIRTY.swap(false, Ordering::SeqCst) && storage::data_volume() {
            let kept = keep();
            kprintln!("HELIX-KERNEL: approvals: the list kept on the data volume: {}", if kept { "yes" } else { "NO" });
        }
        let next = without_interrupts(|| {
            let j = jobs().iter().find(|j| j.answer.is_none())?;
            Some((j.task, j.path.clone(), j.cred))
        });
        let Some((task, path, cred)) = next else {
            sched::nap(10 * SECOND, || {
                DIRTY.load(Ordering::SeqCst) || without_interrupts(|| jobs().iter().any(|j| j.answer.is_none()))
            });
            continue;
        };
        let result = match storage::read_file_as(&path, cred) {
            Ok((frames, attributes, _)) => {
                let sha = hash_frames(&frames, attributes.size);
                storage::drop_file(frames);
                Ok((sha, attributes.size))
            }
            Err((errno, _)) => Err(-errno),
        };
        without_interrupts(|| {
            if let Some(j) = jobs().iter_mut().find(|j| j.task == task && j.answer.is_none()) {
                j.answer = Some(result);
            }
        });
        sched::wake_task(task);
    }
}
