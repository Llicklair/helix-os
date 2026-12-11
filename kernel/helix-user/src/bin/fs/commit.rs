//! Mejora 7 (docs/helixfs.md): the writable layer kept on the disk, and the disk read as a
//! mount reads it.
//!
//! helixfs version 2 has two superblocks, in blocks 0 and 1, each with a generation and its
//! own SHA-256; the good one with the highest generation is the disk. A commit never writes a
//! live block: what changed (the contents of files, links and folders, and a whole new inode
//! table) goes to free blocks, then a flush, then the new superblock in the other one's place,
//! then a flush. Until that one write of one block, the disk is the old one; from it on, the
//! new one. What is free is not kept anywhere: it is what the superblocks, the table and the
//! contents of its inodes do not use, worked out from the table.
//!
//! Mejora 8: helixfs version 3 is version 2 with a list of snapshots (snapshots.rs), each the
//! inode table of a state kept; what is free is then what none of the tables uses.
//!
//! Inode numbers are kept: a node of the layer that came from a disk inode (copied up, or
//! kept by an earlier commit) keeps that number; a new one takes the lowest free. The kernel
//! keeps pages of disk files by number (mejora 6), so SYNC's answer says which inodes the
//! commit changed or freed, for the kernel to forget.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec;
use alloc::vec::Vec;

use helix_user::block::{self, WINDOW_PAGES};
use helix_user::files::{Check, DiskInfo, error};
use helix_user::sha256::{self, Sha256};

use super::{
    BLOCK, DIRECTORY, FILE, INODE, Kind, MAX_INODES, MTIME, Node, OWNER, PAGE, SYMLINK, Server, entries_of, fail,
    record, split_last, u32_at, u64_at,
};

const MAGIC: &[u8; 8] = b"HELIXFS\0";
/// A superblock of version 2: its fields, then their SHA-256.
const SUPER_FIELDS: usize = 96;
const SUPER: usize = SUPER_FIELDS + 32;
/// Of version 3 (mejora 8): those fields, and where the list of snapshots is, how many there
/// are and its SHA-256; then the SHA-256 of all of them.
const SUPER3_FIELDS: usize = 144;
pub(super) const SUPER3: usize = SUPER3_FIELDS + 32;

/// A superblock, of any version (0 and 1 have no generation, and only one superblock).
#[derive(Clone, Copy)]
pub(super) struct Super {
    pub version: u32,
    pub blocks: u64,
    pub inodes: usize,
    pub table_first: u64,
    pub table_blocks: u64,
    pub table_sha256: [u8; 32],
    pub generation: u64,
    pub slot: u64,
    /// Version 3: the block of the list of snapshots (0 for none), how many, and the SHA-256 of
    /// their entries.
    pub list_first: u64,
    pub snapshots: u64,
    pub list_sha256: [u8; 32],
}

impl Super {
    pub(super) fn superblocks(&self) -> u64 {
        if self.version >= 2 { 2 } else { 1 }
    }
}

/// What a mount finds: the superblock that counts, and the inode table it vouches for.
pub(super) struct Mounted {
    pub sb: Super,
    pub table: Vec<u8>,
    /// Mejora 8: the snapshots of the list, each with its table.
    pub snapshots: Vec<Snapshot>,
}

/// A snapshot (mejora 8): a state of the disk kept, by its inode table.
#[derive(Clone)]
pub(super) struct Snapshot {
    pub name: Vec<u8>,
    pub generation: u64,
    pub table_first: u64,
    pub table_blocks: u64,
    pub inodes: usize,
    pub table_sha256: [u8; 32],
    pub table: Vec<u8>,
}

/// What a walk of the tree found.
pub(super) struct Walked {
    pub files: u64,
    pub folders: u64,
    pub links: u64,
    /// Every folder and link matched its SHA-256, every inode in use was reached from the
    /// root once, and every content is where it may be.
    pub whole: bool,
    /// Every file matched its SHA-256.
    pub files_ok: bool,
    /// Bytes of VERIFY's lines written.
    pub written: usize,
}

/// What a commit writes, before the table: where, and from what.
enum Source {
    Layer(usize),
    Bytes(Vec<u8>),
}

struct Content {
    first: u64,
    blocks: u64,
    size: u64,
    source: Source,
}

/// A commit, worked out before anything is written.
pub(super) struct Plan {
    table: Vec<u8>,
    inodes: usize,
    contents: Vec<Content>,
    /// The disk inode each named node of the layer is from this commit on.
    numbers: BTreeMap<usize, u32>,
    /// Inodes of the old table whose record is not the same in the new one.
    changed: Vec<u32>,
    /// Inodes of the old table that the new one does not have.
    freed: BTreeSet<u32>,
    sb: Super,
}

fn decode_super(b: &[u8], slot: u64) -> Option<Super> {
    if &b[0..8] != MAGIC || u32_at(b, 12) != BLOCK as u32 || u64_at(b, 48) != 1 {
        return None;
    }
    let version = u32_at(b, 8);
    let whole = match version {
        0 | 1 => true,
        2 => sha256::hash(&b[..SUPER_FIELDS]) == b[SUPER_FIELDS..SUPER],
        3 => sha256::hash(&b[..SUPER3_FIELDS]) == b[SUPER3_FIELDS..SUPER3],
        _ => false,
    };
    if !whole {
        return None; // a superblock of version 2 or 3 written halfway is not good
    }
    let v3 = version == 3;
    Some(Super {
        version,
        blocks: u64_at(b, 16),
        inodes: u64_at(b, 24) as usize,
        table_first: u64_at(b, 32),
        table_blocks: u64_at(b, 40),
        table_sha256: b[56..88].try_into().unwrap(),
        generation: if version >= 2 { u64_at(b, 88) } else { 0 },
        slot,
        list_first: if v3 { u64_at(b, 96) } else { 0 },
        snapshots: if v3 { u64_at(b, 104) } else { 0 },
        list_sha256: if v3 { b[112..144].try_into().unwrap() } else { [0; 32] },
    })
}

/// A superblock of version 2, or of 3 (mejora 8), as the disk keeps it.
pub(super) fn encode_super(s: &Super) -> [u8; SUPER3] {
    let mut b = [0u8; SUPER3];
    b[0..8].copy_from_slice(MAGIC);
    b[8..12].copy_from_slice(&s.version.to_le_bytes());
    b[12..16].copy_from_slice(&(BLOCK as u32).to_le_bytes());
    for (at, v) in [(16, s.blocks), (24, s.inodes as u64), (32, s.table_first), (40, s.table_blocks), (48, 1)] {
        b[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
    b[56..88].copy_from_slice(&s.table_sha256);
    b[88..96].copy_from_slice(&s.generation.to_le_bytes());
    if s.version == 3 {
        b[96..104].copy_from_slice(&s.list_first.to_le_bytes());
        b[104..112].copy_from_slice(&s.snapshots.to_le_bytes());
        b[112..144].copy_from_slice(&s.list_sha256);
        let own = sha256::hash(&b[..SUPER3_FIELDS]);
        b[SUPER3_FIELDS..SUPER3].copy_from_slice(&own);
    } else {
        let own = sha256::hash(&b[..SUPER_FIELDS]);
        b[SUPER_FIELDS..SUPER].copy_from_slice(&own);
    }
    b
}

/// A tree of the disk, for what is free: its table, its inodes, and where the table is.
pub(super) type Tree<'a> = (&'a [u8], usize, (u64, u64));

/// The free blocks of a disk, as runs (first, count) in order: what neither the superblocks,
/// the list of snapshots (block `list`, 0 for none), nor any of `trees` (the live one, and each
/// snapshot's: mejora 8) uses, its table or any of its contents.
pub(super) fn free_runs(trees: &[Tree], blocks: u64, head: u64, list: u64) -> Vec<(u64, u64)> {
    let mut used = vec![(0, head)];
    if list != 0 {
        used.push((list, 1));
    }
    for &(table, inodes, table_at) in trees {
        used.push(table_at);
        for n in 1..=inodes as u32 {
            if let Some(i) = record(table, inodes, n)
                && i.kind != 0
                && i.blocks > 0
            {
                used.push((i.first, i.blocks));
            }
        }
    }
    used.sort_unstable();
    let mut free = Vec::new();
    let mut at = 0u64;
    for (first, count) in used {
        if first > at {
            free.push((at, first.min(blocks) - at.min(blocks)));
        }
        at = at.max(first.saturating_add(count));
    }
    if blocks > at {
        free.push((at, blocks - at));
    }
    free.retain(|&(_, n)| n > 0);
    free
}

/// The first `count` free blocks in a row, taken: where they start (0 for none at all).
pub(super) fn take_run(free: &mut Vec<(u64, u64)>, count: u64) -> Option<u64> {
    if count == 0 {
        return Some(0);
    }
    let i = free.iter().position(|&(_, n)| n >= count)?;
    let first = free[i].0;
    free[i] = (first + count, free[i].1 - count);
    if free[i].1 == 0 {
        free.remove(i);
    }
    Some(first)
}

fn code(kind: Kind) -> u16 {
    match kind {
        Kind::File => FILE,
        Kind::Directory => DIRECTORY,
        Kind::Symlink => SYMLINK,
        Kind::Socket | Kind::Fifo => 0,
    }
}

/// Inode `n` of `table`, as helixfs.py writes one (docs/helixfs.md).
#[allow(clippy::too_many_arguments)]
fn put_record(
    table: &mut [u8],
    n: u32,
    kind: u16,
    (mode, uid, gid): (u16, u32, u32),
    links: u32,
    size: u64,
    (first, blocks): (u64, u64),
    sha: &[u8; 32],
    (mtime, mtime_ns): (i64, u32),
) {
    let b = &mut table[(n as usize - 1) * INODE..n as usize * INODE];
    b.fill(0);
    b[0..2].copy_from_slice(&kind.to_le_bytes());
    b[2..4].copy_from_slice(&mode.to_le_bytes());
    b[4..8].copy_from_slice(&uid.to_le_bytes());
    b[8..12].copy_from_slice(&gid.to_le_bytes());
    b[12..16].copy_from_slice(&links.to_le_bytes());
    b[16..24].copy_from_slice(&size.to_le_bytes());
    b[24..32].copy_from_slice(&mtime.to_le_bytes());
    b[32..36].copy_from_slice(&mtime_ns.to_le_bytes()); // T3: its own date
    b[40..48].copy_from_slice(&first.to_le_bytes());
    b[48..56].copy_from_slice(&blocks.to_le_bytes());
    b[56..88].copy_from_slice(sha);
}

/// An entry of a folder's content: the inode, the kind, the name's length and the name,
/// padded to 8 bytes.
fn put_entry(out: &mut Vec<u8>, n: u32, kind: u16, name: &[u8]) {
    out.extend_from_slice(&(n as u64).to_le_bytes());
    out.push(kind as u8);
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    while !out.len().is_multiple_of(8) {
        out.push(0);
    }
}

impl Server {
    pub(super) fn superblocks(&self) -> u64 {
        if self.version >= 2 { 2 } else { 1 }
    }

    /// Whether a commit can write this disk: version 2 or 3, on a device that can be written.
    pub(super) fn writable(&self) -> bool {
        self.version >= 2 && self.device_can & block::ready::READ_ONLY == 0
    }

    /// What is free now: what neither the live tree nor any snapshot's uses (mejora 8).
    pub(super) fn free_now(&self) -> Vec<(u64, u64)> {
        let mut trees: Vec<Tree> = vec![(&self.table, self.inodes, (self.table_first, self.table_blocks))];
        for s in &self.snapshots {
            trees.push((&s.table, s.inodes, (s.table_first, s.table_blocks)));
        }
        free_runs(&trees, self.blocks, self.superblocks(), self.list_first)
    }

    fn any_mapped(&self) -> bool {
        self.names.values().any(|&id| self.upper(id).mapped)
    }

    // --- Mounting: what is on the disk -----------------------------------------------------------

    /// The superblock that counts: version 0 or 1's, or of version 2's (or 3's) two the good one
    /// with the highest generation.
    pub(super) fn read_supers(&mut self) -> Result<Super, &'static str> {
        if self.read_blocks(0, 2).is_err() {
            return Err("fs: cannot read the superblocks");
        }
        let w = self.window();
        let first = decode_super(&w[..BLOCK as usize], 0);
        if let Some(s) = first
            && s.version < 2
        {
            return Ok(s); // one superblock, and the table in block 1
        }
        let second = decode_super(&w[BLOCK as usize..2 * BLOCK as usize], 1).filter(|s| s.version >= 2);
        match (first, second) {
            (Some(a), Some(b)) => Ok(if b.generation > a.generation { b } else { a }),
            (Some(a), None) => Ok(a),
            (None, Some(b)) => Ok(b),
            (None, None) => Err("fs: no good superblock: not helixfs version 0 to 3 with 4 KiB blocks"),
        }
    }

    /// What a mount finds, read from the disk: the superblock and its table, checked against
    /// each other. What is mounted does not change.
    pub(super) fn load(&mut self) -> Result<Mounted, &'static str> {
        let sb = self.read_supers()?;
        if sb.inodes == 0 || sb.inodes > MAX_INODES || sb.table_blocks * BLOCK < (sb.inodes * INODE) as u64 {
            return Err("fs: an inode table this server cannot keep");
        }
        if sb.blocks > self.device_blocks || sb.table_first.saturating_add(sb.table_blocks) > sb.blocks {
            return Err("fs: a superblock its disk cannot have");
        }
        let table = self.read_table(sb.table_first, sb.table_blocks, sb.inodes)?;
        if sha256::hash(&table) != sb.table_sha256 {
            return Err("fs: the inode table does not match the SHA-256 its superblock keeps");
        }
        let snapshots = if sb.version == 3 { self.load_snapshots(&sb)? } else { Vec::new() };
        Ok(Mounted { sb, table, snapshots })
    }

    /// An inode table of `inodes`, in `blocks` blocks from `first`.
    pub(super) fn read_table(&mut self, first: u64, blocks: u64, inodes: usize) -> Result<Vec<u8>, &'static str> {
        let mut table = vec![0u8; inodes * INODE];
        let mut done = 0;
        while done < blocks {
            let count = (blocks - done).min(WINDOW_PAGES);
            if self.read_blocks(first + done, count).is_err() {
                return Err("fs: cannot read an inode table");
            }
            let from = (done * BLOCK) as usize;
            let n = ((count * BLOCK) as usize).min(table.len() - from.min(table.len()));
            table[from..from + n].copy_from_slice(&self.window()[..n]);
            done += count;
        }
        Ok(table)
    }

    /// Mounts what `load` found.
    pub(super) fn take(&mut self, m: Mounted) {
        let sb = m.sb;
        self.version = sb.version;
        self.blocks = sb.blocks;
        self.inodes = sb.inodes;
        self.generation = sb.generation;
        self.slot = sb.slot;
        self.table_first = sb.table_first;
        self.table_blocks = sb.table_blocks;
        self.table_sha256 = sb.table_sha256;
        self.table = m.table;
        self.list_first = sb.list_first;
        self.list_sha256 = sb.list_sha256;
        self.snapshots = m.snapshots;
        self.free = self.free_now();
    }

    /// Walks the tree of `table` from the root (1), reading every content and checking each
    /// against the SHA-256 its inode keeps; with `lines`, one line per file there:
    /// "<sha256> <path> ok|BAD". Nothing is followed through a folder that does not match.
    pub(super) fn walk(
        &mut self,
        table: &[u8],
        inodes: usize,
        blocks: u64,
        head: u64,
        mut lines: Option<&mut [u8]>,
    ) -> Result<Walked, i64> {
        let mut w = Walked { files: 0, folders: 0, links: 0, whole: true, files_ok: true, written: 0 };
        let mut seen = vec![false; inodes + 1];
        let mut queue: VecDeque<(u32, Vec<u8>)> = VecDeque::new();
        queue.push_back((1, Vec::new()));
        let mut chunk = vec![0u8; 65536];
        while let Some((n, path)) = queue.pop_front() {
            let Some(inode) = record(table, inodes, n).filter(|i| i.kind != 0) else {
                w.whole = false; // an entry for an inode not in use
                continue;
            };
            if core::mem::replace(&mut seen[n as usize], true) {
                w.whole = false; // reached twice
                continue;
            }
            let misplaced = inode.blocks != inode.size.div_ceil(BLOCK)
                || (inode.blocks == 0 && inode.first != 0)
                || (inode.blocks > 0
                    && (inode.first < head || inode.first.checked_add(inode.blocks).is_none_or(|e| e > blocks)));
            if misplaced {
                w.whole = false;
                continue;
            }
            let mut sha = Sha256::new();
            let mut content = Vec::new();
            let mut position = 0;
            while position < inode.size {
                let got = self.read_raw(&inode, position, &mut chunk)?;
                if got == 0 {
                    break;
                }
                sha.update(&chunk[..got]);
                if inode.kind == DIRECTORY {
                    content.extend_from_slice(&chunk[..got]);
                }
                position += got as u64;
            }
            let digest = sha.finish();
            let good = digest == inode.sha256 && position == inode.size;
            match inode.kind {
                DIRECTORY => {
                    w.folders += 1;
                    w.whole &= good;
                    if good {
                        for (child, _, name) in entries_of(&content) {
                            let mut p = path.clone();
                            p.push(b'/');
                            p.extend_from_slice(&name);
                            queue.push_back((child, p));
                        }
                    }
                }
                SYMLINK => {
                    w.links += 1;
                    w.whole &= good;
                }
                FILE => {
                    w.files += 1;
                    w.files_ok &= good;
                    if let Some(out) = lines.as_deref_mut() {
                        let verdict: &[u8] = if good { b" ok\n" } else { b" BAD\n" };
                        let (at, line) = (w.written, 64 + 1 + path.len() + verdict.len());
                        if at + line > out.len() {
                            return Err(error::INVALID);
                        }
                        out[at..at + 64].copy_from_slice(&sha256::hex(&digest));
                        out[at + 64] = b' ';
                        out[at + 65..at + 65 + path.len()].copy_from_slice(&path);
                        out[at + 65 + path.len()..at + line].copy_from_slice(verdict);
                        w.written += line;
                    }
                }
                _ => w.whole = false,
            }
        }
        // Every inode in use, reached from the root: none is an orphan.
        for n in 1..=inodes as u32 {
            if record(table, inodes, n).is_some_and(|i| i.kind != 0) && !seen[n as usize] {
                w.whole = false;
            }
        }
        Ok(w)
    }

    /// CHECK: what a fresh mount would find, read cold from the disk, every SHA-256 checked.
    pub(super) fn check(&mut self, out: &mut [u8]) -> usize {
        let mut c = Check::default();
        if let Ok(m) = self.load() {
            let sb = m.sb;
            c.generation = sb.generation;
            c.slot = sb.slot;
            c.inodes = sb.inodes as u64;
            c.table_sha256 = sb.table_sha256;
            c.snapshots = m.snapshots.len() as u64;
            c.list_sha256 = sb.list_sha256;
            let mut trees: Vec<Tree> = vec![(&m.table, sb.inodes, (sb.table_first, sb.table_blocks))];
            for s in &m.snapshots {
                trees.push((&s.table, s.inodes, (s.table_first, s.table_blocks)));
            }
            let free = free_runs(&trees, sb.blocks, sb.superblocks(), sb.list_first);
            c.free_blocks = free.iter().map(|r| r.1).sum();
            if let Ok(w) = self.walk(&m.table, sb.inodes, sb.blocks, sb.superblocks(), None) {
                c.files = w.files;
                c.folders = w.folders;
                c.links = w.links;
                c.good = (w.whole && w.files_ok) as u64;
            }
            // Mejora 8: every snapshot's tree, as whole as the live one.
            for s in &m.snapshots {
                let good = self
                    .walk(&s.table, s.inodes, sb.blocks, sb.superblocks(), None)
                    .is_ok_and(|w| w.whole && w.files_ok);
                if !good {
                    c.good = 0;
                }
            }
        }
        c.encode(out)
    }

    /// DISK: what is mounted now.
    pub(super) fn disk_info(&self) -> DiskInfo {
        let in_use = (1..=self.inodes as u32).filter(|&n| self.inode(n).is_some_and(|i| i.kind != 0)).count();
        DiskInfo {
            version: self.version as u64,
            writable: self.writable() as u64,
            generation: self.generation,
            blocks: self.blocks,
            free_blocks: self.free.iter().map(|r| r.1).sum(),
            inodes: self.inodes as u64,
            in_use: in_use as u64,
            commits: self.commits,
            last_requests: self.last_requests,
            last_blocks: self.last_blocks,
            table_sha256: self.table_sha256,
            snapshots: self.snapshots.len() as u64,
            list_sha256: self.list_sha256,
        }
    }

    // --- Committing ----------------------------------------------------------------------------

    /// SYNC: the layer kept on the disk, as one commit. In `out`, the inodes the kernel is to
    /// forget.
    pub(super) fn sync(&mut self, out: &mut [u8]) -> Result<i64, i64> {
        out[..8].fill(0);
        if !self.writable() || !self.changed {
            return Ok(0); // in memory it stays, as in a tmpfs
        }
        self.committing = true;
        self.stopped = false;
        self.memo = Some(BTreeMap::new());
        self.requests = 0;
        self.blocks_written = 0;
        // A plan made with a read that failed is not the layer's: it is not written at all.
        let planned = self.plan().and_then(|p| if self.stopped { Err(error::IO) } else { Ok(p) });
        let plan = match planned {
            Ok(Some(plan)) => plan,
            other => {
                // Nothing to write, or stopped before writing anything.
                self.committing = false;
                self.memo = None;
                if matches!(other, Ok(None)) {
                    self.changed = self.any_mapped();
                }
                return other.map(|_| 0);
            }
        };
        let done = self.retire_handles(&plan).and_then(|()| self.carry_out(&plan));
        self.committing = false;
        self.memo = None;
        if let Err(e) = done
            && !self.reconcile(&plan)
        {
            return Err(e); // the disk is as it was, and the layer keeps it all for the next
        }
        self.adopt(plan, out);
        Ok(0)
    }

    /// Works a commit out: the new table and what is to be written, from the layer. Reads the
    /// disk's folders that change (once each), and writes nothing. None if nothing changes.
    fn plan(&mut self) -> Result<Option<Plan>, i64> {
        let mut free = self.free.clone();
        let mut table = self.table.clone();
        let old = self.inodes;
        // What goes to the disk: every name of the layer, but a socket's or a named pipe's (F2:
        // helixfs has no such inodes; they are gone after a restart) and a stray "/".
        let live: Vec<(Vec<u8>, usize)> = self
            .names
            .iter()
            .filter(|(p, id)| p.as_slice() != b"/" && !matches!(self.upper(**id).kind, Kind::Socket | Kind::Fifo))
            .map(|(p, &id)| (p.clone(), id))
            .collect();

        // 1. Numbers: a node's disk inode, if it is still there and of its kind; else the
        // lowest free one (never one this commit frees, nor a retired one), or a new one.
        let mut claimed: BTreeSet<u32> = BTreeSet::new();
        let mut numbers: BTreeMap<usize, u32> = BTreeMap::new();
        for (_, id) in &live {
            let u = self.upper(*id);
            if let Some(n) = u.disk
                && self.inode(n).is_some_and(|i| i.kind == code(u.kind))
                && claimed.insert(n)
            {
                numbers.insert(*id, n);
            }
        }
        let (mut next, mut inodes) = (1u32, old);
        for (_, id) in &live {
            if numbers.contains_key(id) {
                continue;
            }
            while next as usize <= old
                && (self.inode(next).is_some_and(|i| i.kind != 0)
                    || claimed.contains(&next)
                    || self.retired.contains(&next))
            {
                next += 1;
            }
            let n = if next as usize <= old {
                next
            } else {
                inodes += 1;
                while self.retired.contains(&(inodes as u32)) {
                    inodes += 1;
                }
                inodes as u32
            };
            claimed.insert(n);
            numbers.insert(*id, n);
        }
        if inodes > MAX_INODES {
            return Err(error::NO_SPACE);
        }
        table.resize(inodes * INODE, 0);

        // 2. The folders whose entries may change: where a name of the layer is or a whiteout
        // was, and the layer's own folders.
        let mut folders: BTreeSet<Vec<u8>> = BTreeSet::new();
        for (path, id) in &live {
            folders.insert(split_last(path).0);
            if self.upper(*id).kind == Kind::Directory {
                folders.insert(path.clone());
            }
        }
        for path in &self.whiteouts {
            folders.insert(split_last(path).0);
        }
        // T3: and the disk's folders whose dates changed.
        for (_, path) in self.dir_times.values() {
            folders.insert(path.clone());
        }
        let mut contents = Vec::new();
        let mut dropped: BTreeSet<u32> = BTreeSet::new();
        let mut listed: BTreeSet<u32> = BTreeSet::new();
        for path in &folders {
            // Inside something removed: nothing of it stays. But a read that failed stops it all.
            let found = match self.resolve(path, false) {
                Ok(found) => found,
                Err(e) if e == error::NOT_FOUND || e == error::NOT_DIRECTORY => continue,
                Err(e) => return Err(e),
            };
            if !self.is_dir(found.node) {
                continue;
            }
            // U1: with its owner and group.
            let (number, mode) = match found.node {
                Node::Lower(n) => (n, self.inode(n).map_or((0o755, OWNER, OWNER), |i| (i.mode, i.uid, i.gid))),
                Node::Upper(id) => match numbers.get(&id) {
                    Some(&n) => (n, (self.upper(id).mode, self.upper(id).uid, self.upper(id).gid)),
                    None => continue,
                },
            };
            let (merged, lower) = self.merged(&found)?;
            let mut content = Vec::new();
            let mut subfolders = 0;
            for (name, node) in &merged {
                let (child, kind) = match *node {
                    Node::Lower(n) => (n, self.inode(n).ok_or(error::IO)?.kind),
                    Node::Upper(id) => match numbers.get(&id) {
                        Some(&n) => (n, code(self.upper(id).kind)),
                        None => continue, // a socket's name stays in the layer
                    },
                };
                subfolders += (kind == DIRECTORY) as u32;
                listed.insert(child);
                put_entry(&mut content, child, kind, name);
            }
            // What it listed on the disk until now.
            if self.inode(number).is_some_and(|i| i.kind == DIRECTORY) {
                if found.lower_dir == Some(number) {
                    dropped.extend(lower.iter().map(|e| e.0));
                } else {
                    dropped.extend(self.lower_entries(number)?.into_iter().map(|e| e.0));
                }
            }
            let sha = sha256::hash(&content);
            let size = content.len() as u64;
            let same = self.inode(number).filter(|i| i.kind == DIRECTORY && i.sha256 == sha && i.size == size);
            let (first, blocks) = match same {
                Some(i) => (i.first, i.blocks), // the same entries: its content stays where it is
                None => {
                    let blocks = size.div_ceil(BLOCK);
                    let first = take_run(&mut free, blocks).ok_or(error::NO_SPACE)?;
                    contents.push(Content { first, blocks, size, source: Source::Bytes(content) });
                    (first, blocks)
                }
            };
            // T3: its date, the layer's or the disk's (changed, or as it was).
            let date = match found.node {
                Node::Upper(id) => self.upper(id).times[1],
                Node::Lower(n) => self
                    .dir_times
                    .get(&n)
                    .map(|t| t.0[1])
                    .unwrap_or_else(|| self.inode(n).map_or((MTIME, 0), |i| (i.mtime, i.mtime_ns))),
            };
            put_record(&mut table, number, DIRECTORY, mode, 2 + subfolders, size, (first, blocks), &sha, date);
        }

        // 3. The files and links of the layer, written whole: all but those kept by the last
        // commit and unchanged since. L2: a file with several names is one inode, and says how
        // many.
        let mut name_count: BTreeMap<usize, u32> = BTreeMap::new();
        for (_, id) in &live {
            *name_count.entry(*id).or_default() += 1;
        }
        let mut written: BTreeSet<usize> = BTreeSet::new();
        for (_, id) in &live {
            if !written.insert(*id) {
                continue; // another name of one written already
            }
            let u = self.upper(*id);
            let n = numbers[id];
            if u.kind == Kind::Directory || (!u.dirty && !u.mapped && u.disk == Some(n)) {
                continue;
            }
            let (kind, size, sha, source) = match u.kind {
                Kind::Symlink => {
                    (SYMLINK, u.target.len() as u64, sha256::hash(&u.target), Source::Bytes(u.target.clone()))
                }
                _ => (FILE, u.size, self.hash_layer(*id), Source::Layer(*id)),
            };
            let mode = (u.mode, u.uid, u.gid);
            let blocks = size.div_ceil(BLOCK);
            let first = take_run(&mut free, blocks).ok_or(error::NO_SPACE)?;
            put_record(&mut table, n, kind, mode, name_count[id], size, (first, blocks), &sha, u.times[1]);
            contents.push(Content { first, blocks, size, source });
        }

        // 4. What no folder lists any more goes, and everything under it.
        let mut freed = BTreeSet::new();
        let mut todo: Vec<u32> =
            dropped.iter().copied().filter(|n| !listed.contains(n) && !claimed.contains(n)).collect();
        while let Some(n) = todo.pop() {
            if n == 1 || n as usize > old || !freed.insert(n) {
                continue;
            }
            if self.inode(n).is_some_and(|i| i.kind == DIRECTORY) {
                for (child, _, _) in self.lower_entries(n)? {
                    if !listed.contains(&child) && !claimed.contains(&child) {
                        todo.push(child);
                    }
                }
            }
            table[(n as usize - 1) * INODE..n as usize * INODE].fill(0);
        }

        // 5. What the kernel is to forget, and the free records at the end, gone.
        let changed: Vec<u32> = (1..=old)
            .filter(|&n| self.table[(n - 1) * INODE..n * INODE] != table[(n - 1) * INODE..n * INODE])
            .map(|n| n as u32)
            .collect();
        while inodes > 1 && table[(inodes - 1) * INODE..inodes * INODE].iter().all(|&b| b == 0) {
            inodes -= 1;
        }
        table.truncate(inodes * INODE);
        if contents.is_empty() && table == self.table {
            return Ok(None);
        }

        // 6. The new table, and the superblock that will make it the disk's.
        let table_blocks = (table.len() as u64).div_ceil(BLOCK);
        let table_first = take_run(&mut free, table_blocks).ok_or(error::NO_SPACE)?;
        let sb = Super {
            version: self.version,
            blocks: self.blocks,
            inodes,
            table_first,
            table_blocks,
            table_sha256: sha256::hash(&table),
            generation: self.generation + 1,
            slot: 1 - self.slot,
            list_first: self.list_first,
            snapshots: self.snapshots.len() as u64,
            list_sha256: self.list_sha256,
        };
        Ok(Some(Plan { table, inodes, contents, numbers, changed, freed, sb }))
    }

    /// The SHA-256 of a file of the layer (its pages never written are zeros).
    fn hash_layer(&self, id: usize) -> [u8; 32] {
        let u = self.upper(id);
        let zeros = [0u8; PAGE as usize];
        let mut sha = Sha256::new();
        let mut at = 0;
        while at < u.size {
            let n = (u.size - at).min(PAGE) as usize;
            match u.pages.get((at / PAGE) as usize).copied().unwrap_or(0) {
                0 => sha.update(&zeros[..n]),
                page => sha.update(unsafe { core::slice::from_raw_parts(page as *const u8, n) }),
            }
            at += PAGE;
        }
        sha.finish()
    }

    /// Handles on disk inodes the commit frees (a file removed while it was open) get, in the
    /// layer and with no name, what they had: after the next commit, those blocks may hold
    /// something else. Their numbers are retired.
    fn retire_handles(&mut self, plan: &Plan) -> Result<(), i64> {
        let mut copies: BTreeMap<u32, usize> = BTreeMap::new();
        for i in 0..self.handles.len() {
            let Some(Node::Lower(n)) = self.handles[i].as_ref().map(|h| h.node) else { continue };
            if !plan.freed.contains(&n) {
                continue;
            }
            let id = match copies.get(&n) {
                Some(&id) => id,
                None => {
                    let id = self.copy_of(n)?;
                    copies.insert(n, id);
                    id
                }
            };
            self.upper_mut(id).open += 1;
            if let Some(h) = self.handles[i].as_mut() {
                h.node = Node::Upper(id);
                h.lower_dir = None;
            }
            self.retired.insert(n);
        }
        Ok(())
    }

    /// Writes the plan: the contents, the table, a flush, the superblock, a flush.
    fn carry_out(&mut self, plan: &Plan) -> Result<(), i64> {
        for c in &plan.contents {
            let bytes = match &c.source {
                Source::Bytes(b) => Some(b.as_slice()),
                Source::Layer(_) => None,
            };
            let layer = match c.source {
                Source::Layer(id) => Some(id),
                Source::Bytes(_) => None,
            };
            self.write_content(c.first, c.blocks, c.size, bytes, layer)?;
        }
        self.write_content(
            plan.sb.table_first,
            plan.sb.table_blocks,
            plan.table.len() as u64,
            Some(&plan.table),
            None,
        )?;
        self.flush()?;
        // The one write that makes the disk the new one.
        self.write_super(&plan.sb)
    }

    /// The superblock `sb` in its place, and a flush: the one write that makes the disk the
    /// new one.
    pub(super) fn write_super(&mut self, sb: &Super) -> Result<(), i64> {
        let bytes = encode_super(sb);
        let w = self.window_mut();
        w[..BLOCK as usize].fill(0);
        w[..SUPER3].copy_from_slice(&bytes);
        self.write_blocks(sb.slot, 1)?;
        self.flush()
    }

    /// Writes `size` bytes in `blocks` blocks from `first`, from `bytes` or from the pages of
    /// layer file `layer`, through the window; what is past `size` is zeros.
    pub(super) fn write_content(
        &mut self,
        first: u64,
        blocks: u64,
        size: u64,
        bytes: Option<&[u8]>,
        layer: Option<usize>,
    ) -> Result<(), i64> {
        let mut done = 0;
        while done < blocks {
            let n = (blocks - done).min(WINDOW_PAGES);
            for b in 0..n {
                let block = done + b;
                let from = block * BLOCK;
                let len = size.saturating_sub(from).min(BLOCK) as usize;
                let window =
                    unsafe { core::slice::from_raw_parts_mut((self.window + b * BLOCK) as *mut u8, BLOCK as usize) };
                window.fill(0);
                if let Some(bytes) = bytes {
                    window[..len].copy_from_slice(&bytes[from as usize..from as usize + len]);
                } else if let Some(id) = layer
                    && let Some(&page) = self.upper(id).pages.get(block as usize)
                    && page != 0
                {
                    window[..len].copy_from_slice(unsafe { core::slice::from_raw_parts(page as *const u8, len) });
                }
            }
            self.write_blocks(first + done, n)?;
            done += n;
        }
        Ok(())
    }

    /// After a commit that stopped: whether its superblock is on the disk after all. What
    /// reached the device's cache goes to the disk first, so that what is read is what stays.
    fn reconcile(&mut self, plan: &Plan) -> bool {
        let _ = self.flush();
        match self.read_supers() {
            Ok(sb) if sb.generation == plan.sb.generation && sb.table_sha256 == plan.sb.table_sha256 => true,
            Ok(sb) if sb.generation == self.generation && sb.table_sha256 == self.table_sha256 => false,
            _ => fail("fs: after a commit that stopped, the disk is neither as it was nor as the commit left it"),
        }
    }

    /// The commit is on the disk: it is what is mounted now, and the layer empties. A file
    /// still open or mapped stays in the layer, kept and unchanged. In `out`, what the kernel
    /// is to forget.
    fn adopt(&mut self, plan: Plan, out: &mut [u8]) {
        let room = out.len() / 8 - 1;
        if plan.changed.len() > room {
            out[..8].copy_from_slice(&u64::MAX.to_le_bytes());
        } else {
            out[..8].copy_from_slice(&(plan.changed.len() as u64).to_le_bytes());
            for (i, &n) in plan.changed.iter().enumerate() {
                out[8 + i * 8..16 + i * 8].copy_from_slice(&(n as u64).to_le_bytes());
            }
        }
        let Plan { table, inodes, numbers, sb, .. } = plan;
        self.table = table;
        self.inodes = inodes;
        self.generation = sb.generation;
        self.slot = sb.slot;
        self.table_first = sb.table_first;
        self.table_blocks = sb.table_blocks;
        self.table_sha256 = sb.table_sha256;
        self.free = self.free_now();
        let named: Vec<(Vec<u8>, usize)> = self.names.iter().map(|(p, &id)| (p.clone(), id)).collect();
        for (path, id) in named {
            let (kind, open, mapped) = {
                let u = self.upper(id);
                (u.kind, u.open, u.mapped)
            };
            if matches!(kind, Kind::Socket | Kind::Fifo) {
                continue;
            }
            let number = numbers.get(&id).copied();
            if let Some(n) = number
                && kind == Kind::File
                && (open > 0 || mapped)
            {
                let u = self.upper_mut(id);
                u.dirty = false;
                u.disk = Some(n);
                continue;
            }
            self.names.remove(&path);
            if let Some(n) = number {
                // A folder open (to list it) is the disk's from now on.
                let folder = kind == Kind::Directory;
                for h in self.handles.iter_mut().flatten() {
                    if h.node == Node::Upper(id) {
                        h.node = Node::Lower(n);
                        h.lower_dir = folder.then_some(n);
                    }
                }
                self.upper_mut(id).open = 0;
            }
            self.upper_mut(id).names = 0;
            self.maybe_free(id);
        }
        self.whiteouts.clear();
        self.dir_times.clear(); // T3: written into their inodes
        self.changed = self.any_mapped();
        self.commits += 1;
        self.last_requests = self.requests;
        self.last_blocks = self.blocks_written;
    }
}
