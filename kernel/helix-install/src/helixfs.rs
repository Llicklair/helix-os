//! The data volume (docs/ampliacion.md, V1 and I1): helixfs version 3 (docs/helixfs.md), made as
//! kernel/helixfs.py makes it with `--empty --version 3`, byte for byte, with Hélix's own code here:
//! - the nodes numbered breadth first from the root (1), each folder's entries in the order of
//!   their names' bytes; each folder's content its entries (inode, kind, name), padded to 8;
//! - two superblocks (the first with generation 1, the second zeros), then the inode table, then
//!   each content in blocks one after another, the same content kept once;
//! - the superblock of version 3: version 2's fields, the list of snapshots (none), and the
//!   SHA-256 of all that;
//! - every date 2026-11-02 00:00:00 UTC, as helixfs.py's and the file server's.
//!
//! What it makes is a list of (block, bytes) to write: the superblocks, the table and the contents.
//! The free blocks are not written: helixfs does not keep what is free.

use std::collections::{BTreeMap, HashMap};

use crate::Fail;
use crate::sha256::{Sha256, hash};

pub const BLOCK: u64 = 4096;
pub const INODE: usize = 128;
pub const MAGIC: &[u8; 8] = b"HELIXFS\0";
/// 2026-11-02 00:00:00 UTC.
pub const MTIME: i64 = 1_793_577_600;
const FILE: u16 = 1;
const FOLDER: u16 = 2;

/// A node of the tree, with its owner, group and permissions.
pub enum Node {
    File { data: Vec<u8>, uid: u32, gid: u32, mode: u16 },
    Folder { entries: BTreeMap<Vec<u8>, Node>, uid: u32, gid: u32, mode: u16 },
}

impl Node {
    pub fn folder(uid: u32, gid: u32, mode: u16) -> Node {
        Node::Folder { entries: BTreeMap::new(), uid, gid, mode }
    }

    pub fn file(data: &[u8], uid: u32, gid: u32, mode: u16) -> Node {
        Node::File { data: data.to_vec(), uid, gid, mode }
    }

    /// Puts `node` at `name` in this folder.
    pub fn put(&mut self, name: &str, node: Node) -> Result<(), Fail> {
        let Node::Folder { entries, .. } = self else { return Err(format!("{name}: not in a folder")) };
        if name.is_empty() || name.len() > 255 || name.contains('/') || name.contains('\0') {
            return Err(format!("{name:?}: not a name helixfs keeps"));
        }
        if entries.insert(name.as_bytes().to_vec(), node).is_some() {
            return Err(format!("{name}: twice"));
        }
        Ok(())
    }

    fn kind(&self) -> u16 {
        match self {
            Node::File { .. } => FILE,
            Node::Folder { .. } => FOLDER,
        }
    }
}

/// A volume, once made: its regions to write (by block), how many blocks it has and its table's
/// SHA-256.
pub struct Volume {
    pub regions: Vec<(u64, Vec<u8>)>,
    pub blocks: u64,
    pub used: u64,
    pub inodes: usize,
    pub table_sha256: [u8; 32],
}

/// The superblock of version 3: (version 2's fields with generation 1, no snapshots, the SHA-256
/// of none) and the SHA-256 of those 144 bytes.
fn superblock(blocks: u64, inodes: u64, table_first: u64, table_blocks: u64, table_sha256: &[u8; 32]) -> Vec<u8> {
    let mut head = Vec::with_capacity(176);
    head.extend_from_slice(MAGIC);
    head.extend_from_slice(&3u32.to_le_bytes());
    head.extend_from_slice(&(BLOCK as u32).to_le_bytes());
    for v in [blocks, inodes, table_first, table_blocks, 1] {
        head.extend_from_slice(&v.to_le_bytes());
    }
    head.extend_from_slice(table_sha256);
    for v in [1u64, 0, 0] {
        head.extend_from_slice(&v.to_le_bytes()); // generation 1; no list of snapshots, none in it
    }
    head.extend_from_slice(&hash(b""));
    let own = hash(&head);
    head.extend_from_slice(&own);
    head
}

/// A volume of `blocks` blocks with the tree under `root` (a folder).
pub fn build(root: &Node, blocks: u64) -> Result<Volume, Fail> {
    // Breadth first, each folder's entries in name order: the inodes' numbers, from 1.
    let mut order: Vec<&Node> = vec![root];
    let mut i = 0;
    while i < order.len() {
        if let Node::Folder { entries, .. } = order[i] {
            order.extend(entries.values());
        }
        i += 1;
    }
    let mut numbers: HashMap<*const Node, u64> = HashMap::new();
    for (n, node) in order.iter().enumerate() {
        numbers.insert(*node as *const Node, n as u64 + 1);
    }
    let contents: Vec<Vec<u8>> = order
        .iter()
        .map(|node| match node {
            Node::File { data, .. } => data.clone(),
            Node::Folder { entries, .. } => {
                let mut out = Vec::new();
                for (name, child) in entries {
                    let mut entry = Vec::with_capacity(10 + name.len());
                    entry.extend_from_slice(&numbers[&(child as *const Node)].to_le_bytes());
                    entry.push(child.kind() as u8);
                    entry.push(name.len() as u8);
                    entry.extend_from_slice(name);
                    entry.resize(entry.len().div_ceil(8) * 8, 0);
                    out.extend_from_slice(&entry);
                }
                out
            }
        })
        .collect();
    let table_blocks = (order.len() * INODE).div_ceil(BLOCK as usize) as u64;
    let table_first = 2;
    let mut next = table_first + table_blocks;
    let mut stored: HashMap<[u8; 32], u64> = HashMap::new();
    let mut table = Vec::with_capacity(order.len() * INODE);
    let mut regions = Vec::new();
    for (node, data) in order.iter().zip(&contents) {
        let used = (data.len() as u64).div_ceil(BLOCK);
        let digest = hash(data);
        let first = if used == 0 {
            0
        } else if let Some(&at) = stored.get(&digest) {
            at
        } else {
            stored.insert(digest, next);
            let mut padded = data.clone();
            padded.resize((used * BLOCK) as usize, 0);
            regions.push((next, padded));
            next += used;
            next - used
        };
        let (uid, gid, mode, links) = match node {
            Node::File { uid, gid, mode, .. } => (*uid, *gid, *mode, 1u32),
            Node::Folder { entries, uid, gid, mode } => {
                let below = entries.values().filter(|c| matches!(c, Node::Folder { .. })).count() as u32;
                (*uid, *gid, *mode, 2 + below)
            }
        };
        let mut inode = [0u8; INODE];
        inode[0..2].copy_from_slice(&node.kind().to_le_bytes());
        inode[2..4].copy_from_slice(&mode.to_le_bytes());
        inode[4..8].copy_from_slice(&uid.to_le_bytes());
        inode[8..12].copy_from_slice(&gid.to_le_bytes());
        inode[12..16].copy_from_slice(&links.to_le_bytes());
        inode[16..24].copy_from_slice(&(data.len() as u64).to_le_bytes());
        inode[24..32].copy_from_slice(&MTIME.to_le_bytes());
        inode[40..48].copy_from_slice(&first.to_le_bytes());
        inode[48..56].copy_from_slice(&used.to_le_bytes());
        inode[56..88].copy_from_slice(&digest);
        table.extend_from_slice(&inode);
    }
    if next > blocks {
        return Err(format!("the tree needs {next} blocks, and the volume has {blocks}"));
    }
    let mut sha = Sha256::new();
    sha.update(&table);
    let table_sha256 = sha.finish();
    let mut first = superblock(blocks, order.len() as u64, table_first, table_blocks, &table_sha256);
    first.resize(BLOCK as usize, 0);
    let mut table_bytes = table;
    table_bytes.resize((table_blocks * BLOCK) as usize, 0);
    let mut all = vec![(0, first), (1, vec![0u8; BLOCK as usize]), (table_first, table_bytes)];
    all.extend(regions);
    Ok(Volume { regions: all, blocks, used: next, inodes: order.len(), table_sha256 })
}

/// The data volume of an installed system (docs/ampliacion.md, I1): its root (/home) user 0's
/// and 0755; /.helix (0:0, 0755) with passwd and group (0644) and shadow (0600), user 0's; and the
/// first person's home, theirs and 0700, empty.
pub fn data_volume(
    user: &str,
    uid: u32,
    passwd: &[u8],
    group: &[u8],
    shadow: &[u8],
    blocks: u64,
) -> Result<Volume, Fail> {
    let mut root = Node::folder(0, 0, 0o755);
    let mut helix = Node::folder(0, 0, 0o755);
    helix.put("passwd", Node::file(passwd, 0, 0, 0o644))?;
    helix.put("group", Node::file(group, 0, 0, 0o644))?;
    helix.put("shadow", Node::file(shadow, 0, 0, 0o600))?;
    root.put(".helix", helix)?;
    root.put(user, Node::folder(uid, uid, 0o700))?;
    build(&root, blocks)
}

/// A data volume with nobody (N14.1): the root alone, the system's (0, 0755), as data_volume's.
/// The kernel makes /.helix the first time it keeps something there.
pub fn empty_data_volume(blocks: u64) -> Result<Volume, Fail> {
    build(&Node::folder(0, 0, 0o755), blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_volume_with_nobody() {
        let v = empty_data_volume(16_384).unwrap();
        assert_eq!(v.inodes, 1);
        // The same bytes every time: the image a person boots is made the same twice (N14.1).
        let again = empty_data_volume(16_384).unwrap();
        assert_eq!(v.regions, again.regions);
    }

    /// helixfs.py --empty --version 3 --free-mib 1: the root alone (1000's, 0755).
    #[test]
    fn empty_as_helixfs_py() {
        let v = build(&Node::folder(1000, 1000, 0o755), 3 + 256).unwrap();
        assert_eq!(v.inodes, 1);
        assert_eq!(v.used, 3);
        let sb = &v.regions[0].1;
        assert_eq!(&sb[..8], MAGIC);
        assert_eq!(u32::from_le_bytes(sb[8..12].try_into().unwrap()), 3);
        assert_eq!(&sb[144..176], &hash(&sb[..144]));
        // The empty folder's content: nothing, its SHA-256 that of nothing, no blocks.
        let table = &v.regions[2].1;
        assert_eq!(&table[56..88], &hash(b""));
        assert_eq!(u64::from_le_bytes(table[40..48].try_into().unwrap()), 0);
    }

    #[test]
    fn a_data_volume() {
        let v = data_volume("marcos", 1002, b"p\n", b"g\n", b"s\n", 16_384).unwrap();
        // /, /.helix, /marcos, then group, passwd, shadow.
        assert_eq!(v.inodes, 6);
        let table = &v.regions[2].1;
        let uid_of = |n: usize| u32::from_le_bytes(table[(n - 1) * INODE + 4..(n - 1) * INODE + 8].try_into().unwrap());
        let mode_of =
            |n: usize| u16::from_le_bytes(table[(n - 1) * INODE + 2..(n - 1) * INODE + 4].try_into().unwrap());
        assert_eq!((uid_of(1), mode_of(1)), (0, 0o755));
        assert_eq!((uid_of(3), mode_of(3)), (1002, 0o700));
        assert_eq!(mode_of(6), 0o600);
    }

    #[test]
    fn too_small() {
        assert!(data_volume("marcos", 1002, b"p", b"g", b"s", 4).is_err());
    }
}
