//! U1 (docs/ampliacion.md): entering as a user, without root. A process writes "user", a new line
//! and the password to /dev/helix/login (linux.rs); a kernel thread reads the accounts of the
//! sealed system (/etc/passwd, /etc/group and /etc/shadow, which no process may read) and checks
//! the password; if it is right, the process becomes that user, its six ids and its groups.
//! What BusyBox's login does as root, the kernel does here. A wrong one is told after 2 seconds,
//! as login does, and nothing changes.
//!
//! The passwords are in Hélix's own form (kernel/accounts.py makes them):
//! `$helix-pbkdf2-sha256$<rounds>$<salt in hex>$<key in hex>`, PBKDF2 (RFC 8018) with
//! HMAC-SHA256 (RFC 2104) and a key of 32 bytes.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::sha256::Sha256;
use crate::users::{Credentials, MAX_GROUPS};
use crate::{memory, sched, storage};

const EACCES: i64 = 13;
const EAGAIN: i64 = 11;
/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
const FORM: &[u8] = b"$helix-pbkdf2-sha256$";

struct Job {
    task: u64,
    user: Vec<u8>,
    password: Vec<u8>,
    answer: Option<Result<Credentials, i64>>,
}

static JOBS: Global<Vec<Job>> = Global::new(Vec::new());
/// The kernel thread that checks them (0 until the first).
static THREAD: AtomicU64 = AtomicU64::new(0);

fn jobs() -> &'static mut Vec<Job> {
    unsafe { &mut *JOBS.get() }
}

/// Task `task` asks to be `user`, with `password`: the kernel thread looks at it. False if the
/// thread could not start.
pub fn ask(task: u64, user: &[u8], password: &[u8]) -> bool {
    let mut thread = THREAD.load(Ordering::Relaxed);
    if thread == 0 {
        let Some(t) = sched::spawn_kernel("login", worker, 0, false) else { return false };
        thread = t;
        THREAD.store(t, Ordering::Relaxed);
    }
    without_interrupts(|| {
        jobs().retain(|j| j.task != task);
        jobs().push(Job { task, user: user.to_vec(), password: password.to_vec(), answer: None });
    });
    sched::wake_thread(thread);
    true
}

/// Whether task `task` has asked, and the answer has not come yet.
pub fn waiting(task: u64) -> bool {
    without_interrupts(|| jobs().iter().any(|j| j.task == task && j.answer.is_none()))
}

/// The answer to task `task`, once it has come: its credentials, or an error.
pub fn answer(task: u64) -> Option<Result<Credentials, i64>> {
    without_interrupts(|| {
        let i = jobs().iter().position(|j| j.task == task && j.answer.is_some())?;
        jobs().remove(i).answer
    })
}

extern "sysv64" fn worker(_: u64) -> ! {
    loop {
        let next = without_interrupts(|| {
            let j = jobs().iter_mut().find(|j| j.answer.is_none())?;
            Some((j.task, j.user.clone(), core::mem::take(&mut j.password)))
        });
        let Some((task, user, mut password)) = next else {
            sched::nap(10 * SECOND, || without_interrupts(|| jobs().iter().any(|j| j.answer.is_none())));
            continue;
        };
        let result = check(&user, &password);
        password.fill(0);
        if result.is_err() {
            sched::sleep(2 * SECOND);
        }
        without_interrupts(|| {
            if let Some(j) = jobs().iter_mut().find(|j| j.task == task && j.answer.is_none()) {
                j.answer = Some(result);
            }
        });
        sched::wake_task(task);
    }
}

/// A whole small file of the sealed system, as the kernel reads it.
fn read(path: &[u8]) -> Option<Vec<u8>> {
    let (frames, attributes, _) = storage::read_file(path).ok()?;
    let mut bytes = Vec::with_capacity(attributes.size as usize);
    for (i, &frame) in frames.iter().enumerate() {
        let n = (attributes.size as usize - i * 4096).min(4096);
        bytes.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
    }
    storage::drop_file(frames);
    Some(bytes)
}

/// The fields of the line of `file` (passwd, group or shadow) whose first field is `name`.
fn line_of<'a>(file: &'a [u8], name: &[u8]) -> Option<Vec<&'a [u8]>> {
    file.split(|&c| c == b'\n').map(|l| l.split(|&c| c == b':').collect::<Vec<_>>()).find(|f| f[0] == name)
}

fn number(field: &[u8]) -> Option<u32> {
    core::str::from_utf8(field).ok()?.parse().ok()
}

fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |c: u8| (c as char).to_digit(16);
    text.chunks(2).map(|p| Some((digit(*p.first()?)? * 16 + digit(*p.get(1)?)?) as u8)).collect()
}

/// Whether `password` is `user`'s: their credentials, with their groups (their own, and those of
/// /etc/group that list them), or EACCES. Without the accounts, EAGAIN.
fn check(user: &[u8], password: &[u8]) -> Result<Credentials, i64> {
    let (Some(passwd), Some(shadow), Some(group)) = (read(b"/etc/passwd"), read(b"/etc/shadow"), read(b"/etc/group"))
    else {
        return Err(-EAGAIN);
    };
    let account = line_of(&passwd, user).filter(|f| f.len() >= 7).ok_or(-EACCES)?;
    let (uid, gid) = (number(account[2]).ok_or(-EACCES)?, number(account[3]).ok_or(-EACCES)?);
    let stored = line_of(&shadow, user).and_then(|f| f.get(1).map(|h| h.to_vec())).ok_or(-EACCES)?;
    let rest = stored.strip_prefix(FORM).ok_or(-EACCES)?;
    let parts: Vec<&[u8]> = rest.split(|&c| c == b'$').collect();
    let [rounds, salt, key] = parts[..] else { return Err(-EACCES) };
    let rounds = number(rounds).filter(|&r| r > 0).ok_or(-EACCES)?;
    let (salt, key) = (unhex(salt).ok_or(-EACCES)?, unhex(key).ok_or(-EACCES)?);
    let made = pbkdf2(password, &salt, rounds);
    // Every byte compared, whatever the first differing one.
    if key.len() != 32 || made.iter().zip(&key).fold(0u8, |d, (a, b)| d | (a ^ b)) != 0 {
        return Err(-EACCES);
    }
    // Its own group first, then those that list it, as Linux's initgroups.
    let mut groups = alloc::vec![gid];
    for line in group.split(|&c| c == b'\n') {
        let f: Vec<&[u8]> = line.split(|&c| c == b':').collect();
        if f.len() >= 4 && f[3].split(|&c| c == b',').any(|m| m == user) {
            if let Some(g) = number(f[2]).filter(|&g| g != gid) {
                groups.push(g);
            }
        }
    }
    groups.truncate(MAX_GROUPS);
    Ok(Credentials::of(uid, gid, &groups))
}

/// PBKDF2 (RFC 8018, 5.2) with HMAC-SHA256 (RFC 2104): its first block, 32 bytes.
fn pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut key = [0u8; 64];
    if password.len() > 64 {
        key[..32].copy_from_slice(&crate::sha256::hash(password));
    } else {
        key[..password.len()].copy_from_slice(password);
    }
    // The inner and outer hashes with their padded keys, once: each round goes on from them.
    let (mut inner, mut outer) = (Sha256::new(), Sha256::new());
    inner.update(&key.map(|b| b ^ 0x36));
    outer.update(&key.map(|b| b ^ 0x5c));
    let hmac = |message: &[&[u8]]| {
        let mut i = inner.clone();
        for part in message {
            i.update(part);
        }
        let mut o = outer.clone();
        o.update(&i.finish());
        o.finish()
    };
    let mut u = hmac(&[salt, &1u32.to_be_bytes()]);
    let mut t = u;
    for _ in 1..rounds {
        u = hmac(&[&u]);
        for (a, b) in t.iter_mut().zip(u) {
            *a ^= b;
        }
    }
    key.fill(0);
    t
}
