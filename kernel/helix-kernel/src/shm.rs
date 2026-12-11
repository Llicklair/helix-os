//! M2 (docs/ampliacion.md): System V shared memory of the Linux personality, as Linux 6.8's
//! (shmget, shmat, shmdt, shmctl). X11's MIT-SHM is made of it: an X client puts its images in a
//! segment and the server (Xwayland, X1) reads them there, without copying them through the socket.
//!
//! A segment is frames of the kernel's, zeros at first, held by the segment while it is there and
//! by each place it is attached (memory::hold): the last to let one go frees it. Attachments go
//! with fork (the child shares them, as its memory does), and end with execve and the process's end.
//! IPC_RMID takes its key away at once and frees it when nothing has it attached.
//!
//! Permissions as files' (U1): read to attach it read-only, read and write otherwise; changing or
//! removing it is its owner's or creator's.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::arch::Global;
use crate::linux::{self, Task};
use crate::memory::{self, PAGE};
use crate::syscall::{copy_from_user, copy_to_user};

const IPC_PRIVATE: u64 = 0;
const IPC_CREAT: u64 = 0o1000;
const IPC_EXCL: u64 = 0o2000;
const IPC_RMID: u64 = 0;
const IPC_SET: u64 = 1;
const IPC_STAT: u64 = 2;
const IPC_INFO: u64 = 3;
const SHM_STAT: u64 = 13;
const SHM_INFO: u64 = 14;
const IPC_64: u64 = 0x100;
const SHM_RDONLY: u64 = 0o10000;
const SHM_RND: u64 = 0o20000;
const SHM_REMAP: u64 = 0o40000;
const SHM_DEST: u32 = 0o1000;

const EPERM: i64 = 1;
const ENOENT: i64 = 2;
const ENOMEM: i64 = 12;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EEXIST: i64 = 17;
const EINVAL: i64 = 22;
const ENOSPC: i64 = 28;

/// Linux's SHMMNI, and the largest segment here (frames are memory: 1 GiB).
const MOST_SEGMENTS: usize = 4096;
const LARGEST: u64 = 1 << 30;

struct Segment {
    key: i32,
    frames: Vec<u64>,
    size: u64,
    uid: u32,
    gid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
    /// Removed (IPC_RMID): freed once nothing has it attached.
    removed: bool,
    attached: u64,
    cpid: u32,
    lpid: u32,
    times: [i64; 3],
}

/// The segments, by their number, and each process's attachments (where, which segment).
static SEGMENTS: Global<BTreeMap<u32, Segment>> = Global::new(BTreeMap::new());
static ATTACHED: Global<BTreeMap<(u64, u64), u32>> = Global::new(BTreeMap::new());
static NEXT: Global<u32> = Global::new(0);

fn segments() -> &'static mut BTreeMap<u32, Segment> {
    unsafe { &mut *SEGMENTS.get() }
}
fn attached() -> &'static mut BTreeMap<(u64, u64), u32> {
    unsafe { &mut *ATTACHED.get() }
}

fn now() -> i64 {
    (linux::realtime_ns() / 1_000_000_000) as i64
}

/// Whether `p` may do `want` (4 read, 2 write) with `s`, as with a file.
fn may(p: &Task, s: &Segment, want: u32) -> bool {
    let owner = if p.creds.euid == s.uid || p.creds.euid == s.cuid {
        s.mode >> 6
    } else if p.creds.egid == s.gid || p.creds.egid == s.cgid || p.creds.groups().contains(&s.gid) {
        s.mode >> 3
    } else {
        s.mode
    };
    owner & want == want
}

/// A segment with no attachments left and removed: its frames go (each freed by whoever lets it
/// go last).
fn maybe_free(id: u32) {
    if segments().get(&id).is_some_and(|s| s.removed && s.attached == 0)
        && let Some(s) = segments().remove(&id)
    {
        for f in s.frames {
            memory::let_go(f);
        }
    }
}

/// shmget(key, size, flags).
pub fn shmget(p: &Task, key: u64, size: u64, flags: u64) -> i64 {
    let key = key as i32;
    let perms = (flags & 0o777) as u32;
    if key as u64 != IPC_PRIVATE
        && let Some((&id, s)) = segments().iter().find(|(_, s)| s.key == key && !s.removed)
    {
        if flags & IPC_CREAT != 0 && flags & IPC_EXCL != 0 {
            return -EEXIST;
        }
        if size > s.size {
            return -EINVAL;
        }
        if !may(p, s, (perms >> 6) & 6) {
            return -EACCES;
        }
        return id as i64;
    }
    if key as u64 != IPC_PRIVATE && flags & IPC_CREAT == 0 {
        return -ENOENT;
    }
    if size == 0 || size > LARGEST {
        return -EINVAL;
    }
    if segments().len() >= MOST_SEGMENTS {
        return -ENOSPC;
    }
    let pages = size.div_ceil(PAGE);
    let mut frames = Vec::with_capacity(pages as usize);
    for _ in 0..pages {
        let Some(f) = memory::alloc_frame() else {
            for f in frames {
                memory::let_go(f);
            }
            return -ENOMEM;
        };
        unsafe { core::ptr::write_bytes(memory::virt(f), 0, PAGE as usize) };
        frames.push(f);
    }
    let next = unsafe { &mut *NEXT.get() };
    let id = *next;
    *next = next.wrapping_add(1);
    let (uid, gid) = (p.creds.euid, p.creds.egid);
    segments().insert(
        id,
        Segment {
            key,
            frames,
            size,
            uid,
            gid,
            cuid: uid,
            cgid: gid,
            mode: perms,
            removed: false,
            attached: 0,
            cpid: p.pid as u32,
            lpid: 0,
            times: [0, 0, now()],
        },
    );
    id as i64
}

/// shmat(shmid, addr, flags): where it is attached.
pub fn shmat(p: &mut Task, id: u64, addr: u64, flags: u64) -> i64 {
    let Ok(id) = u32::try_from(id) else { return -EINVAL };
    let Some(s) = segments().get(&id) else { return -EINVAL };
    let read_only = flags & SHM_RDONLY != 0;
    if !may(p, s, if read_only { 4 } else { 6 }) {
        return -EACCES;
    }
    let addr = if flags & SHM_RND != 0 { addr & !(PAGE - 1) } else { addr };
    if !addr.is_multiple_of(PAGE) {
        return -EINVAL;
    }
    let place = match (addr, flags & SHM_REMAP != 0) {
        (0, true) => return -EINVAL,
        (0, false) => 0,
        (_, true) => linux::PLACE_FIXED,
        (_, false) => linux::PLACE_NOREPLACE,
    };
    let frames = s.frames.clone();
    let at = match linux::attach_frames(p, addr, place, &frames, read_only) {
        Ok(at) => at,
        Err(e) if e == -EEXIST => return -EINVAL, // something there, and no SHM_REMAP
        Err(e) => return e,
    };
    attached().insert((p.pid, at), id);
    if let Some(s) = segments().get_mut(&id) {
        s.attached += 1;
        s.lpid = p.pid as u32;
        s.times[0] = now();
    }
    at as i64
}

/// shmdt(addr).
pub fn shmdt(p: &mut Task, addr: u64) -> i64 {
    let Some(id) = attached().remove(&(p.pid, addr)) else { return -EINVAL };
    let pages = segments().get(&id).map_or(0, |s| s.frames.len() as u64);
    linux::detach_frames(p, addr, pages);
    detached(id, p.pid as u32);
    0
}

fn detached(id: u32, pid: u32) {
    if let Some(s) = segments().get_mut(&id) {
        s.attached = s.attached.saturating_sub(1);
        s.lpid = pid;
        s.times[1] = now();
    }
    maybe_free(id);
}

/// fork: the child has the parent's attachments (its memory has the pages already).
pub fn forked(parent: u64, child: u64) {
    let mine: Vec<(u64, u32)> =
        attached().iter().filter(|((pid, _), _)| *pid == parent).map(|((_, at), &id)| (*at, id)).collect();
    for (at, id) in mine {
        attached().insert((child, at), id);
        if let Some(s) = segments().get_mut(&id) {
            s.attached += 1;
        }
    }
}

/// execve, or the process's end: its attachments end (its memory goes, and the pages' holds with
/// it).
pub fn gone(pid: u64) {
    let mine: Vec<(u64, u32)> =
        attached().iter().filter(|((p, _), _)| *p == pid).map(|((_, at), &id)| (*at, id)).collect();
    for (at, id) in mine {
        attached().remove(&(pid, at));
        detached(id, pid as u32);
    }
}

/// struct shmid64_ds of `s`.
fn shmid_ds(s: &Segment) -> [u8; 112] {
    let mut b = [0u8; 112];
    let mode = s.mode | if s.removed { SHM_DEST } else { 0 };
    b[0..4].copy_from_slice(&s.key.to_le_bytes());
    for (at, v) in [(4, s.uid), (8, s.gid), (12, s.cuid), (16, s.cgid), (20, mode)] {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    b[48..56].copy_from_slice(&s.size.to_le_bytes());
    for (i, t) in s.times.iter().enumerate() {
        b[56 + i * 8..64 + i * 8].copy_from_slice(&t.to_le_bytes());
    }
    b[80..84].copy_from_slice(&s.cpid.to_le_bytes());
    b[84..88].copy_from_slice(&s.lpid.to_le_bytes());
    b[88..96].copy_from_slice(&s.attached.to_le_bytes());
    b
}

/// shmctl(shmid, cmd, buf).
pub fn shmctl(p: &Task, id: u64, cmd: u64, buf: u64) -> i64 {
    let cmd = cmd & !IPC_64;
    match cmd {
        IPC_INFO => {
            // struct shminfo64: shmmax, shmmin, shmmni, shmseg, shmall.
            let mut b = [0u8; 80];
            for (i, v) in [LARGEST, 1, MOST_SEGMENTS as u64, MOST_SEGMENTS as u64, LARGEST / PAGE].iter().enumerate() {
                b[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
            }
            return if copy_to_user(buf, &b) { segments().keys().max().map_or(0, |&m| m as i64) } else { -EFAULT };
        }
        SHM_INFO => {
            // struct shm_info: used_ids, shm_tot (pages), shm_rss, shm_swp, swap_attempts, swap_successes.
            let mut b = [0u8; 48];
            let pages: u64 = segments().values().map(|s| s.frames.len() as u64).sum();
            b[0..4].copy_from_slice(&(segments().len() as i32).to_le_bytes());
            b[8..16].copy_from_slice(&pages.to_le_bytes());
            b[16..24].copy_from_slice(&pages.to_le_bytes());
            return if copy_to_user(buf, &b) { segments().keys().max().map_or(0, |&m| m as i64) } else { -EFAULT };
        }
        _ => {}
    }
    let Ok(id) = u32::try_from(id) else { return -EINVAL };
    let Some(s) = segments().get_mut(&id) else { return -EINVAL };
    match cmd {
        IPC_STAT | SHM_STAT => {
            if !may(p, s, 4) {
                return -EACCES;
            }
            if copy_to_user(buf, &shmid_ds(s)) { if cmd == SHM_STAT { id as i64 } else { 0 } } else { -EFAULT }
        }
        IPC_SET | IPC_RMID => {
            if p.creds.euid != s.uid && p.creds.euid != s.cuid {
                return -EPERM;
            }
            if cmd == IPC_SET {
                let mut b = [0u8; 48];
                if !copy_from_user(buf, &mut b) {
                    return -EFAULT;
                }
                let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
                s.uid = word(4);
                s.gid = word(8);
                s.mode = word(20) & 0o777;
                s.times[2] = now();
            } else {
                s.removed = true;
                s.key = IPC_PRIVATE as i32;
                maybe_free(id);
            }
            0
        }
        _ => -EINVAL,
    }
}
