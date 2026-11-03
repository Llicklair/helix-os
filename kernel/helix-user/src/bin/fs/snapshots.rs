//! Mejora 8 (docs/helixfs.md): snapshots, on a disk of helixfs version 3, as APFS's.
//!
//! A snapshot is the inode table of a state, kept in a list of at most 32 that the superblock
//! points to, with the list's SHA-256: the Merkle tree stays whole from the superblock down,
//! through every snapshot. Copy on write (commit.rs) never writes over a table or a content,
//! so keeping one costs no copy at all: only that nothing it uses counts as free.
//!
//! SNAPSHOT, ROLLBACK and FORGET each end as a commit does: the new list (if it changes) in a
//! free block, a flush, the superblock in the other one's place, a flush. Until that one write
//! of one block the disk is the old one, and from it on the new one.

use alloc::vec::Vec;

use helix_user::files::{SNAPSHOT_ENTRY, error};
use helix_user::sha256;

use super::Server;
use super::commit::{Snapshot, Super, take_run};
use super::{BLOCK, u64_at};

/// The most snapshots a disk keeps: their list is one block.
const MAX_SNAPSHOTS: usize = BLOCK as usize / SNAPSHOT_ENTRY;
/// The longest name.
const NAME: usize = 64;

fn encode(list: &[Snapshot]) -> Vec<u8> {
    let mut out = alloc::vec![0u8; list.len() * SNAPSHOT_ENTRY];
    for (i, s) in list.iter().enumerate() {
        let e = &mut out[i * SNAPSHOT_ENTRY..(i + 1) * SNAPSHOT_ENTRY];
        e[..s.name.len()].copy_from_slice(&s.name);
        for (at, v) in [(64, s.generation), (72, s.table_first), (80, s.table_blocks), (88, s.inodes as u64)] {
            e[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        e[96..128].copy_from_slice(&s.table_sha256);
    }
    out
}

/// A snapshot's name: 1 to 64 bytes, with no "/" and no 0.
fn good_name(name: &[u8]) -> bool {
    !name.is_empty() && name.len() <= NAME && !name.contains(&0) && !name.contains(&b'/')
}

impl Server {
    /// The list of snapshots `sb` points to, each with its table, every SHA-256 checked.
    pub(super) fn load_snapshots(&mut self, sb: &Super) -> Result<Vec<Snapshot>, &'static str> {
        let count = sb.snapshots as usize;
        if count == 0 {
            return if sb.list_first == 0 { Ok(Vec::new()) } else { Err("fs: a list of snapshots with none in it") };
        }
        if count > MAX_SNAPSHOTS || sb.list_first < sb.superblocks() || sb.list_first >= sb.blocks {
            return Err("fs: a list of snapshots this disk cannot have");
        }
        if self.read_blocks(sb.list_first, 1).is_err() {
            return Err("fs: cannot read the list of snapshots");
        }
        let bytes = self.window()[..count * SNAPSHOT_ENTRY].to_vec();
        if sha256::hash(&bytes) != sb.list_sha256 {
            return Err("fs: the list of snapshots does not match the SHA-256 its superblock keeps");
        }
        let mut list = Vec::with_capacity(count);
        for e in bytes.chunks(SNAPSHOT_ENTRY) {
            let name = e[..NAME].iter().copied().take_while(|&c| c != 0).collect::<Vec<u8>>();
            let (first, blocks, inodes) = (u64_at(e, 72), u64_at(e, 80), u64_at(e, 88) as usize);
            if !good_name(&name) || inodes == 0 || first.saturating_add(blocks) > sb.blocks {
                return Err("fs: a snapshot this disk cannot have");
            }
            let table = self.read_table(first, blocks, inodes)?;
            let table_sha256: [u8; 32] = e[96..128].try_into().unwrap();
            if sha256::hash(&table) != table_sha256 {
                return Err("fs: a snapshot's inode table does not match the SHA-256 the list keeps");
            }
            list.push(Snapshot {
                name,
                generation: u64_at(e, 64),
                table_first: first,
                table_blocks: blocks,
                inodes,
                table_sha256,
                table,
            });
        }
        Ok(list)
    }

    /// SNAPSHOT: a commit of the layer, then the live table kept in the list as `name`.
    pub(super) fn snapshot(&mut self, name: &[u8], out: &mut [u8]) -> Result<i64, i64> {
        out[..8].fill(0); // nothing to forget, unless the commit says so
        if self.version != 3 || !self.writable() || !good_name(name) {
            return Err(error::INVALID);
        }
        if self.snapshots.iter().any(|s| s.name == name) {
            return Err(error::EXISTS);
        }
        if self.snapshots.len() >= MAX_SNAPSHOTS {
            return Err(error::NO_SPACE);
        }
        self.sync(out)?;
        let mut list = self.snapshots.clone();
        list.push(Snapshot {
            name: name.to_vec(),
            generation: self.generation,
            table_first: self.table_first,
            table_blocks: self.table_blocks,
            inodes: self.inodes,
            table_sha256: self.table_sha256,
            table: self.table.clone(),
        });
        self.new_state(Some(list), None)?;
        Ok(0)
    }

    /// ROLLBACK: the disk as snapshot `name` was, with nothing in the layer and no handle open.
    pub(super) fn rollback(&mut self, name: &[u8], out: &mut [u8]) -> Result<i64, i64> {
        out[..8].fill(0);
        if self.version != 3 || !self.writable() {
            return Err(error::INVALID);
        }
        let Some(snap) = self.snapshots.iter().find(|s| s.name == name).cloned() else {
            return Err(error::NOT_FOUND);
        };
        if self.changed
            || !self.names.is_empty()
            || !self.whiteouts.is_empty()
            || self.handles.iter().any(Option::is_some)
        {
            return Err(error::BUSY);
        }
        self.new_state(None, Some(snap))?;
        // Every disk inode may be another file now: the kernel forgets every page it keeps.
        out[..8].copy_from_slice(&u64::MAX.to_le_bytes());
        self.retired.clear();
        Ok(0)
    }

    /// FORGET: snapshot `name` leaves the list.
    pub(super) fn forget(&mut self, name: &[u8]) -> Result<i64, i64> {
        if self.version != 3 || !self.writable() {
            return Err(error::INVALID);
        }
        if !self.snapshots.iter().any(|s| s.name == name) {
            return Err(error::NOT_FOUND);
        }
        let list: Vec<Snapshot> = self.snapshots.iter().filter(|s| s.name != name).cloned().collect();
        self.new_state(Some(list), None)?;
        Ok(0)
    }

    /// SNAPSHOTS: the list, as the disk keeps it.
    pub(super) fn list_snapshots(&self, out: &mut [u8]) -> usize {
        let bytes = encode(&self.snapshots);
        let n = bytes.len().min(out.len() / SNAPSHOT_ENTRY * SNAPSHOT_ENTRY);
        out[..n].copy_from_slice(&bytes[..n]);
        n / SNAPSHOT_ENTRY
    }

    /// The disk with `list` as its snapshots (None: the same) and `live` as its live tree (None:
    /// the same), written as a commit ends: the list in a block that is free now, a flush, the
    /// superblock, a flush. If that stops, the disk is what the superblocks then say: the old
    /// one (the error), or the new one after all.
    fn new_state(&mut self, list: Option<Vec<Snapshot>>, live: Option<Snapshot>) -> Result<(), i64> {
        self.committing = true;
        self.stopped = false;
        self.requests = 0;
        self.blocks_written = 0;
        let mut sb = Super {
            version: 3,
            blocks: self.blocks,
            inodes: self.inodes,
            table_first: self.table_first,
            table_blocks: self.table_blocks,
            table_sha256: self.table_sha256,
            generation: self.generation + 1,
            slot: 1 - self.slot,
            list_first: self.list_first,
            snapshots: self.snapshots.len() as u64,
            list_sha256: self.list_sha256,
        };
        if let Some(s) = &live {
            sb.inodes = s.inodes;
            sb.table_first = s.table_first;
            sb.table_blocks = s.table_blocks;
            sb.table_sha256 = s.table_sha256;
        }
        let done = (|| {
            if let Some(list) = &list {
                let bytes = encode(list);
                sb.snapshots = list.len() as u64;
                sb.list_sha256 = sha256::hash(&bytes);
                sb.list_first = 0;
                if !list.is_empty() {
                    // Never a block the disk uses now: until the superblock, it is the old one.
                    let mut free = self.free.clone();
                    let at = take_run(&mut free, 1).ok_or(error::NO_SPACE)?;
                    self.write_content(at, 1, bytes.len() as u64, Some(&bytes), None)?;
                    self.flush()?;
                    sb.list_first = at;
                }
            }
            self.write_super(&sb)
        })();
        self.committing = false;
        if let Err(e) = done {
            // What reached the device's cache goes to the disk first, so that what is read is
            // what stays.
            let _ = self.flush();
            match self.read_supers() {
                Ok(now)
                    if now.generation == sb.generation
                        && now.table_sha256 == sb.table_sha256
                        && now.list_sha256 == sb.list_sha256 => {}
                Ok(now) if now.generation == self.generation => return Err(e),
                _ => {
                    super::fail("fs: after a snapshot that stopped, the disk is neither as it was nor as it was to be")
                }
            }
        }
        // The disk is the new one: so is what is mounted.
        self.generation = sb.generation;
        self.slot = sb.slot;
        self.list_first = sb.list_first;
        self.list_sha256 = sb.list_sha256;
        if let Some(list) = list {
            self.snapshots = list;
        }
        if let Some(s) = live {
            self.inodes = s.inodes;
            self.table_first = s.table_first;
            self.table_blocks = s.table_blocks;
            self.table_sha256 = s.table_sha256;
            self.table = s.table;
        }
        self.free = self.free_now();
        self.commits += 1;
        self.last_requests = self.requests;
        self.last_blocks = self.blocks_written;
        Ok(())
    }
}
