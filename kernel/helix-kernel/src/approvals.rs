//! A1 (docs/ampliacion.md): installed programs, which run when the person approves them. With the
//! seal (hito N11) only what is on the sealed disk is code; a file elsewhere is code too if the
//! SHA-256 of its whole content is in the list of what the person approved (person.rs, a
//! proposal `program <path>`), as macOS's Gatekeeper lets a program run that someone vouches for.
//!
//! The list is kept on the data volume (V1), in /home/.helix/programs, of user 0 and 0600, so that
//! no program reads or changes it; the kernel reads it the first time it is needed. With no data
//! volume it lives in memory only. A kernel thread hashes what a process asks (a proposal, an
//! mmap with PROT_EXEC), with that process's credentials, and keeps the list on the disk.
//!
//! A3: a whole package at once (a proposal `package`): each of its files' SHA-256 goes in with
//! why, the user who asked and the package, so that removing it (`forget`) takes those away and
//! nothing else. A content is approved while there is one reason for it. On the disk, a line
//! `<sha256>` is A1's, and `<sha256> <uid> <package>` A3's.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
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

/// Why a content may run: the person approved it as a program (A1), or as a file of a package
/// some user installed (A3).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Why {
    Program,
    Package { uid: u32, name: String },
}

static APPROVED: Global<BTreeMap<[u8; 32], BTreeSet<Why>>> = Global::new(BTreeMap::new());
static LOADED: AtomicBool = AtomicBool::new(false);
/// The list changed since it was last kept on the disk.
static DIRTY: AtomicBool = AtomicBool::new(false);
static THREAD: AtomicU64 = AtomicU64::new(0);

/// What a file was found to be: its SHA-256 and size, or why not (a negative errno).
pub type Hashed = Result<([u8; 32], u64), i64>;

struct Job {
    task: u64,
    paths: Vec<Vec<u8>>,
    cred: u16,
    /// Each file's SHA-256 and size, or why not, once worked out.
    answer: Option<Vec<Hashed>>,
}

static JOBS: Global<Vec<Job>> = Global::new(Vec::new());

fn jobs() -> &'static mut Vec<Job> {
    unsafe { &mut *JOBS.get() }
}

fn approved_set() -> &'static mut BTreeMap<[u8; 32], BTreeSet<Why>> {
    unsafe { &mut *APPROVED.get() }
}

/// Whether `sha` is approved. From a kernel thread (the list is read from the disk the first
/// time).
pub fn approved(sha: &[u8; 32]) -> bool {
    load();
    approved_now(sha)
}

/// Whether `sha` is in the list as it is in memory now (from a system call: the thread that
/// answered a process has read the list from the disk already).
pub fn approved_now(sha: &[u8; 32]) -> bool {
    without_interrupts(|| approved_set().contains_key(sha))
}

fn add(sha: [u8; 32], why: Why) {
    without_interrupts(|| approved_set().entry(sha).or_default().insert(why));
    DIRTY.store(true, Ordering::SeqCst);
    wake();
}

/// The person approved `sha` (person.rs): in the list from now on, and on the disk soon.
pub fn approve(sha: [u8; 32]) {
    add(sha, Why::Program);
}

/// A3: the person approved a package user `uid` installs: each of its files' SHA-256, with the
/// package it is of.
pub fn approve_package(uid: u32, files: &[([u8; 32], String)]) {
    for (sha, name) in files {
        add(*sha, Why::Package { uid, name: name.clone() });
    }
}

/// A3: user `uid` removed package `name`: what was approved for it is not any more (unless it
/// is for another reason too). How many of its files were in the list.
pub fn forget(uid: u32, name: &str) -> usize {
    let why = Why::Package { uid, name: name.into() };
    let n = without_interrupts(|| {
        let set = approved_set();
        let mut n = 0;
        set.retain(|_, whys| {
            if whys.remove(&why) {
                n += 1;
            }
            !whys.is_empty()
        });
        n
    });
    if n > 0 {
        DIRTY.store(true, Ordering::SeqCst);
        wake();
    }
    n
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

/// Task `task` asks for the SHA-256 and size of each file of `paths`, read with credentials
/// `cred` (users.rs): the thread works them out. False if it could not start.
pub fn ask_many(task: u64, paths: Vec<Vec<u8>>, cred: u16) -> bool {
    without_interrupts(|| {
        jobs().retain(|j| j.task != task);
        jobs().push(Job { task, paths, cred, answer: None });
    });
    wake();
    THREAD.load(Ordering::Relaxed) != 0
}

/// Task `task` asks for the SHA-256 and size of the file at `path` (A1).
pub fn ask(task: u64, path: &[u8], cred: u16) -> bool {
    ask_many(task, alloc::vec![path.to_vec()], cred)
}

/// Whether task `task` asked, and the answer has not come yet.
pub fn waiting(task: u64) -> bool {
    without_interrupts(|| jobs().iter().any(|j| j.task == task && j.answer.is_none()))
}

/// The answers to task `task`, once they have come, for `paths`.
pub fn answers(task: u64, paths: &[Vec<u8>]) -> Option<Vec<Hashed>> {
    without_interrupts(|| {
        let i = jobs().iter().position(|j| j.task == task && j.paths == paths && j.answer.is_some())?;
        jobs().remove(i).answer
    })
}

/// The answer to task `task`, once it has come, for `path`: (SHA-256, size), or an error.
pub fn answer(task: u64, path: &[u8]) -> Option<Hashed> {
    answers(task, &[path.to_vec()])?.pop()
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
    for line in text.split(|&c| c == b'\n').filter(|l| l.len() >= 64) {
        let mut sha = [0u8; 32];
        let good = line[..64].chunks(2).zip(sha.iter_mut()).all(|(pair, b)| match (digit(pair[0]), digit(pair[1])) {
            (Some(h), Some(l)) => {
                *b = (h * 16 + l) as u8;
                true
            }
            _ => false,
        });
        // A1's lines are the SHA-256 alone; A3's say the user and the package after it.
        let why = match core::str::from_utf8(&line[64..]).ok().map(str::trim) {
            Some("") => Some(Why::Program),
            Some(rest) => rest
                .split_once(' ')
                .and_then(|(uid, name)| Some(Why::Package { uid: uid.parse().ok()?, name: name.into() })),
            None => None,
        };
        if let (true, Some(why)) = (good, why) {
            without_interrupts(|| approved_set().entry(sha).or_default().insert(why));
            read += 1;
        }
    }
    kprintln!("HELIX-KERNEL: approvals: {read} approval(s) of the person, from the data volume");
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

/// The list as the disk keeps it: a line a reason.
fn text() -> Vec<u8> {
    let mut text = Vec::new();
    let all = without_interrupts(|| approved_set().iter().map(|(s, w)| (*s, w.clone())).collect::<Vec<_>>());
    for (sha, whys) in all {
        for why in whys {
            for b in sha {
                text.extend_from_slice(&[
                    b"0123456789abcdef"[(b >> 4) as usize],
                    b"0123456789abcdef"[(b & 15) as usize],
                ]);
            }
            if let Why::Package { uid, name } = why {
                text.extend_from_slice(alloc::format!(" {uid} {name}").as_bytes());
            }
            text.push(b'\n');
        }
    }
    text
}

/// Keeps the list on the data volume: the folder and the file, user 0's, then a commit.
fn keep() -> bool {
    let text = text();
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

/// The list as the data volume keeps it now (A3's test reads it).
#[allow(dead_code)]
pub fn kept() -> String {
    String::from_utf8_lossy(&text()).into_owned()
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
            Some((j.task, j.paths.clone(), j.cred))
        });
        let Some((task, paths, cred)) = next else {
            sched::nap(10 * SECOND, || {
                DIRTY.load(Ordering::SeqCst) || without_interrupts(|| jobs().iter().any(|j| j.answer.is_none()))
            });
            continue;
        };
        let mut results = Vec::with_capacity(paths.len());
        for path in &paths {
            results.push(match storage::read_file_as(path, cred) {
                Ok((frames, attributes, _)) => {
                    let sha = hash_frames(&frames, attributes.size);
                    storage::drop_file(frames);
                    Ok((sha, attributes.size))
                }
                Err((errno, _)) => Err(-errno),
            });
        }
        without_interrupts(|| {
            if let Some(j) = jobs().iter_mut().find(|j| j.task == task && j.paths == paths && j.answer.is_none()) {
                j.answer = Some(results);
            }
        });
        sched::wake_task(task);
    }
}
