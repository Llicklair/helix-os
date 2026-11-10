//! U1 (docs/ampliacion.md): the users of the Linux personality, without root (hito N3). Each
//! process has credentials as Linux's (real, effective, saved and file-system uid and gid, and
//! up to four supplementary groups), and changes them by Linux's rules for a process without
//! CAP_SETUID or CAP_SETGID, which nobody has. Only the kernel makes a process another user,
//! when its password is right (login.rs). The file servers know each set of credentials that
//! reaches them by a number (`id_of`), the kernel's own being 0.

use alloc::vec::Vec;

use crate::arch::{Global, without_interrupts};

/// `helix` (hito N10): who every process the kernel starts is.
pub const HELIX: u32 = 1000;
/// Supplementary groups, at most.
pub const MAX_GROUPS: usize = 4;
/// -1, for an id that stays as it is.
const KEEP: u32 = u32::MAX;
const EPERM: i64 = 1;
const EINVAL: i64 = 22;

/// Run (or, of a folder, go through): what `may` asks for a program.
pub const RUN: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Credentials {
    pub uid: u32,
    pub euid: u32,
    pub suid: u32,
    pub fsuid: u32,
    pub gid: u32,
    pub egid: u32,
    pub sgid: u32,
    pub fsgid: u32,
    pub groups: [u32; MAX_GROUPS],
    pub ngroups: usize,
}

impl Default for Credentials {
    fn default() -> Self {
        Credentials::of(HELIX, HELIX, &[])
    }
}

impl Credentials {
    /// A user's, all six ids: theirs (login.rs).
    pub fn of(uid: u32, gid: u32, groups: &[u32]) -> Credentials {
        let mut c = Credentials {
            uid,
            euid: uid,
            suid: uid,
            fsuid: uid,
            gid,
            egid: gid,
            sgid: gid,
            fsgid: gid,
            groups: [0; MAX_GROUPS],
            ngroups: groups.len().min(MAX_GROUPS),
        };
        c.groups[..c.ngroups].copy_from_slice(&groups[..c.ngroups]);
        c
    }

    pub fn groups(&self) -> &[u32] {
        &self.groups[..self.ngroups]
    }

    /// Whether it is in group `gid`: its effective (file-system) one or a supplementary one.
    fn in_group(&self, gid: u32) -> bool {
        self.fsgid == gid || self.groups().contains(&gid)
    }

    /// Whether it may do `want` (READ, WRITE, RUN, or'd) on a file of `owner`:`group` with
    /// permissions `mode`, by Linux's rules for who is not root: the owner's bits, else the
    /// group's, else the others'. With the real ids (`real`: access and faccessat) or the
    /// file-system ones.
    pub fn may(&self, owner: u32, group: u32, mode: u32, want: u32, real: bool) -> bool {
        let (uid, member) = if real {
            (self.uid, self.gid == group || self.groups().contains(&group))
        } else {
            (self.fsuid, self.in_group(group))
        };
        let bits = if uid == owner {
            (mode >> 6) & 7
        } else if member {
            (mode >> 3) & 7
        } else {
            mode & 7
        };
        bits & want == want
    }

    /// Whether it may send a signal to a process with `target`'s credentials (Linux's
    /// kill_ok_by_cred, without the capability): its real or effective uid is the target's real
    /// or saved one.
    pub fn may_signal(&self, target: &Credentials) -> bool {
        [self.uid, self.euid].iter().any(|&u| u == target.uid || u == target.suid)
    }

    /// execve: the saved ids become the effective ones (no setuid programs: the bits are
    /// ignored, as on a disk mounted nosuid).
    pub fn exec(&mut self) {
        self.suid = self.euid;
        self.sgid = self.egid;
        self.fsuid = self.euid;
        self.fsgid = self.egid;
    }

    /// setuid(2) without CAP_SETUID: the effective uid, to the real or the saved one.
    pub fn setuid(&mut self, uid: u32) -> i64 {
        if uid == KEEP {
            return -EINVAL;
        }
        if uid != self.uid && uid != self.suid {
            return -EPERM;
        }
        self.euid = uid;
        self.fsuid = uid;
        0
    }

    pub fn setgid(&mut self, gid: u32) -> i64 {
        if gid == KEEP {
            return -EINVAL;
        }
        if gid != self.gid && gid != self.sgid {
            return -EPERM;
        }
        self.egid = gid;
        self.fsgid = gid;
        0
    }

    /// setreuid(2): the real uid to the real or effective one; the effective one to any of the
    /// three; the saved one follows the effective one if the real one was set, or the effective
    /// one is set to other than the old real one.
    pub fn setreuid(&mut self, r: u32, e: u32) -> i64 {
        let old = *self;
        if r != KEEP && r != old.uid && r != old.euid {
            return -EPERM;
        }
        if e != KEEP && e != old.uid && e != old.euid && e != old.suid {
            return -EPERM;
        }
        if r != KEEP {
            self.uid = r;
        }
        if e != KEEP {
            self.euid = e;
        }
        if r != KEEP || (e != KEEP && e != old.uid) {
            self.suid = self.euid;
        }
        self.fsuid = self.euid;
        0
    }

    pub fn setregid(&mut self, r: u32, e: u32) -> i64 {
        let old = *self;
        if r != KEEP && r != old.gid && r != old.egid {
            return -EPERM;
        }
        if e != KEEP && e != old.gid && e != old.egid && e != old.sgid {
            return -EPERM;
        }
        if r != KEEP {
            self.gid = r;
        }
        if e != KEEP {
            self.egid = e;
        }
        if r != KEEP || (e != KEEP && e != old.gid) {
            self.sgid = self.egid;
        }
        self.fsgid = self.egid;
        0
    }

    /// setresuid(2): each new one has to be one of the three it has.
    pub fn setresuid(&mut self, r: u32, e: u32, s: u32) -> i64 {
        let had = [self.uid, self.euid, self.suid];
        if [r, e, s].iter().any(|&v| v != KEEP && !had.contains(&v)) {
            return -EPERM;
        }
        if r != KEEP {
            self.uid = r;
        }
        if e != KEEP {
            self.euid = e;
        }
        if s != KEEP {
            self.suid = s;
        }
        self.fsuid = self.euid;
        0
    }

    pub fn setresgid(&mut self, r: u32, e: u32, s: u32) -> i64 {
        let had = [self.gid, self.egid, self.sgid];
        if [r, e, s].iter().any(|&v| v != KEEP && !had.contains(&v)) {
            return -EPERM;
        }
        if r != KEEP {
            self.gid = r;
        }
        if e != KEEP {
            self.egid = e;
        }
        if s != KEEP {
            self.sgid = s;
        }
        self.fsgid = self.egid;
        0
    }

    /// setfsuid(2): to one of the four it has, else nothing changes; it says the old one always.
    pub fn setfsuid(&mut self, uid: u32) -> i64 {
        let old = self.fsuid;
        if [self.uid, self.euid, self.suid, self.fsuid].contains(&uid) {
            self.fsuid = uid;
        }
        old as i64
    }

    pub fn setfsgid(&mut self, gid: u32) -> i64 {
        let old = self.fsgid;
        if [self.gid, self.egid, self.sgid, self.fsgid].contains(&gid) {
            self.fsgid = gid;
        }
        old as i64
    }
}

/// The sets of credentials the file servers know, by number less 1: (file-system uid, gid, and
/// the supplementary groups). The number goes with every request (fs-protocol.rs, `cred`).
static SETS: Global<Vec<(u32, u32, [u32; MAX_GROUPS], usize)>> = Global::new(Vec::new());

/// The number the file servers know credentials `c` by (from 1).
pub fn id_of(c: &Credentials) -> u16 {
    let key = (c.fsuid, c.fsgid, c.groups, c.ngroups);
    without_interrupts(|| {
        let sets = unsafe { &mut *SETS.get() };
        if let Some(i) = sets.iter().position(|s| *s == key) {
            return i as u16 + 1;
        }
        sets.push(key);
        sets.len() as u16
    })
}

/// Set number `id`: (uid, gid, groups), as `id_of` gave it.
pub fn set(id: u16) -> Option<(u32, u32, [u32; MAX_GROUPS], usize)> {
    without_interrupts(|| {
        let sets = unsafe { &*SETS.get() };
        sets.get((id as usize).checked_sub(1)?).copied()
    })
}
