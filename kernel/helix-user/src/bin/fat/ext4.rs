//! E2 (docs/ampliacion.md): an ext2, ext3 or ext4 volume, read only, for the `fat` server (whose
//! volume.rs serves it as it serves FAT32 and exFAT). From the on-disk format as Linux 6.8 keeps
//! it (fs/ext4/ext4.h, ext4_extents.h): the superblock and the group descriptors (32 or 64 bits),
//! inodes (their extra part's nanoseconds too), extent trees of any depth (uninitialized extents
//! read as zeros) and ext2/ext3's block maps up to triple indirection, and folders as linear lists
//! of entries (an htree's index blocks are entries of inode 0 to a linear reader, as Linux made
//! them to be). What it does not read, it refuses at mounting: compression, inline data,
//! encryption, case-folding, meta_bg, a journal on another device.
//!
//! A file's blocks become runs as FAT's clusters do: (first block, blocks), block 0 being a hole
//! (no data block is ever block 0: the boot block and the superblock are there). Pure logic.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::disk::{Device, Disk, err};
use crate::volume::{Entry, Place, Unix};

const MAGIC: u16 = 0xef53;
const ROOT: u32 = 2;
/// s_feature_incompat.
const FILETYPE: u32 = 0x2;
const META_BG: u32 = 0x10;
const BITS64: u32 = 0x80;
const REFUSED: u32 = 0x1 | 0x8 | META_BG | 0x1000 | 0x8000 | 0x10000 | 0x20000;
/// i_flags.
const EXTENTS_FL: u32 = 0x80000;
const INLINE_DATA_FL: u32 = 0x1000_0000;
const EXTENT_MAGIC: u16 = 0xf30a;
/// i_mode's type.
const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

/// Whether the 1024 bytes at the volume's byte 1024 are an ext2/3/4 superblock.
pub fn is_ext4(sb: &[u8]) -> bool {
    sb.len() >= 1024 && u16::from_le_bytes([sb[0x38], sb[0x39]]) == MAGIC
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

pub struct Ext4 {
    pub block: u64,
    pub label: String,
    pub uuid: [u8; 16],
    /// What blkid calls it: ext2, ext3 or ext4.
    pub kind: &'static str,
    /// Its root folder (inode 2), read at mounting: nothing changes it.
    pub root: Entry,
    inodes_per_group: u32,
    inode_size: u64,
    inodes: u32,
    filetype: bool,
    /// Each group's inode table, by its first block.
    tables: Vec<u64>,
}

/// An inode, as much of it as is read.
#[derive(Clone)]
pub struct Inode {
    pub mode: u32,
    pub size: u64,
    pub links: u32,
    pub flags: u32,
    pub mtime: i64,
    pub mtime_ns: u32,
    /// i_block: the extent tree's root, or the block map.
    pub blocks: [u8; 60],
}

impl Ext4 {
    /// The volume whose superblock is `sb` (its byte 1024 on).
    pub fn mount<D: Device>(disk: &mut Disk<D>, sb: &[u8]) -> Result<Ext4, i64> {
        if !is_ext4(sb) {
            return Err(err::INVALID);
        }
        let log = u32_at(sb, 0x18);
        if log > 6 {
            return Err(err::INVALID);
        }
        let block = 1024u64 << log;
        let incompat = u32_at(sb, 0x60);
        if incompat & REFUSED != 0 {
            return Err(err::INVALID);
        }
        let rev = u32_at(sb, 0x4c);
        let inode_size = if rev == 0 { 128 } else { u16_at(sb, 0x58) as u64 };
        let desc_size = if incompat & BITS64 != 0 { (u16_at(sb, 0xfe) as u64).max(32) } else { 32 };
        let blocks =
            u32_at(sb, 0x04) as u64 | if incompat & BITS64 != 0 { (u32_at(sb, 0x150) as u64) << 32 } else { 0 };
        let (per_group, inodes_per_group) = (u32_at(sb, 0x20) as u64, u32_at(sb, 0x28));
        let first_data = u32_at(sb, 0x14) as u64;
        if per_group == 0 || inodes_per_group == 0 || !(128..=4096).contains(&inode_size) || desc_size > 1024 {
            return Err(err::INVALID);
        }
        let groups = (blocks - first_data).div_ceil(per_group);
        if groups == 0 || groups > 1 << 24 {
            return Err(err::INVALID);
        }
        // The group descriptors, from the block after the superblock's.
        let mut table = vec![0u8; (groups * desc_size) as usize];
        disk.get((first_data + 1) * block, &mut table)?;
        let tables = (0..groups as usize)
            .map(|g| {
                let d = &table[g * desc_size as usize..];
                let hi = if desc_size >= 64 { (u32_at(d, 0x28) as u64) << 32 } else { 0 };
                u32_at(d, 0x08) as u64 | hi
            })
            .collect();
        let name = &sb[0x78..0x88];
        let len = name.iter().position(|&b| b == 0).unwrap_or(16);
        // As blkid tells them apart: what ext3 did not have is ext4; a journal, ext3.
        let (compat, ro_compat) = (u32_at(sb, 0x5c), u32_at(sb, 0x64));
        let kind = if incompat & !(FILETYPE | 0x4 | META_BG) != 0 || ro_compat & !0x7 != 0 {
            "ext4"
        } else if compat & 0x4 != 0 {
            "ext3"
        } else {
            "ext2"
        };
        let mut x = Ext4 {
            block,
            label: String::from_utf8_lossy(&name[..len]).into_owned(),
            uuid: sb[0x68..0x78].try_into().unwrap(),
            kind,
            root: Entry {
                name: String::new(),
                at: None,
                first: ROOT,
                size: 0,
                valid: 0,
                contiguous: false,
                folder: true,
                read_only: true,
                mtime: 0,
                mtime_ns: 0,
                unix: None,
            },
            inodes_per_group,
            inode_size,
            inodes: u32_at(sb, 0x00),
            filetype: incompat & FILETYPE != 0,
            tables,
        };
        let i = x.inode(disk, ROOT)?;
        if i.mode & S_IFMT != S_IFDIR {
            return Err(err::INVALID);
        }
        x.root = x.entry_of(&i, ROOT, String::new(), None);
        Ok(x)
    }

    /// Its UUID as blkid writes it.
    pub fn uuid_text(&self) -> String {
        let mut s = String::new();
        for (k, b) in self.uuid.iter().enumerate() {
            if matches!(k, 4 | 6 | 8 | 10) {
                s.push('-');
            }
            s.push_str(&alloc::format!("{b:02x}"));
        }
        s
    }

    /// Where block `b` is on the volume, in bytes.
    pub fn offset(&self, b: u32) -> u64 {
        b as u64 * self.block
    }

    pub fn inode<D: Device>(&self, disk: &mut Disk<D>, number: u32) -> Result<Inode, i64> {
        if number == 0 || number > self.inodes {
            return Err(err::IO);
        }
        let (group, index) = ((number - 1) / self.inodes_per_group, (number - 1) % self.inodes_per_group);
        let table = *self.tables.get(group as usize).ok_or(err::IO)?;
        let mut b = vec![0u8; self.inode_size as usize];
        disk.get(table * self.block + index as u64 * self.inode_size, &mut b)?;
        let extra = if self.inode_size > 128 { u16_at(&b, 0x80) as u64 } else { 0 };
        let (seconds, ns) = (u32_at(&b, 0x10) as i32 as i64, if extra >= 12 { u32_at(&b, 0x88) } else { 0 });
        let flags = u32_at(&b, 0x20);
        let mode = u16_at(&b, 0x00) as u32;
        let size = u32_at(&b, 0x04) as u64 | (u32_at(&b, 0x6c) as u64) << 32;
        Ok(Inode {
            mode,
            size,
            links: u16_at(&b, 0x1a) as u32,
            flags,
            // The extra part's two low bits extend the seconds past 2038; the rest is nanoseconds.
            mtime: seconds + (((ns & 3) as i64) << 32),
            mtime_ns: ns >> 2,
            blocks: b[0x28..0x64].try_into().unwrap(),
        })
    }

    /// The entry of inode `number`, named `name`, in folder `dir` (None: the root). Its place is
    /// its inode (`dir` 0): the server's number for it (`inode_of`) is then the inode's, and its
    /// names, hard links, are one open file.
    fn entry_of(&self, i: &Inode, number: u32, name: String, dir: Option<u32>) -> Entry {
        Entry {
            name,
            at: dir.map(|_| Place { dir: 0, start: number, end: number }),
            first: number,
            size: i.size,
            valid: i.size,
            contiguous: false,
            folder: i.mode & S_IFMT == S_IFDIR,
            read_only: true,
            mtime: i.mtime,
            mtime_ns: i.mtime_ns,
            unix: Some(Unix { mode: i.mode, links: i.links }),
        }
    }

    /// Inode `number`'s blocks as runs, in order of its own blocks, covering its size: (first
    /// block, blocks), block 0 for a hole or an uninitialized extent (zeros).
    pub fn runs<D: Device>(&self, disk: &mut Disk<D>, number: u32) -> Result<Vec<(u32, u32)>, i64> {
        let i = self.inode(disk, number)?;
        if i.flags & INLINE_DATA_FL != 0 {
            return Err(err::IO);
        }
        let count = i.size.div_ceil(self.block);
        let mut pieces: Vec<(u64, u64, u64)> = Vec::new(); // (logical, physical, blocks); physical 0: zeros
        if i.flags & EXTENTS_FL != 0 {
            self.extents(disk, &i.blocks, 0, &mut pieces)?;
        } else {
            self.mapped(disk, &i.blocks, count, &mut pieces)?;
        }
        pieces.sort_unstable_by_key(|p| p.0);
        let mut runs: Vec<(u32, u32)> = Vec::new();
        let mut at = 0u64;
        let push = |start: u64, n: u64, runs: &mut Vec<(u32, u32)>| -> Result<(), i64> {
            let mut left = n;
            let mut start = start;
            while left > 0 {
                let take = left.min(u32::MAX as u64);
                let s = u32::try_from(start).map_err(|_| err::TOO_BIG)?;
                match runs.last_mut() {
                    Some(last) if s != 0 && last.0 != 0 && last.0 as u64 + last.1 as u64 == start => {
                        last.1 += take as u32
                    }
                    Some(last) if s == 0 && last.0 == 0 => last.1 += take as u32,
                    _ => runs.push((s, take as u32)),
                }
                left -= take;
                if start != 0 {
                    start += take;
                }
            }
            Ok(())
        };
        for (logical, physical, n) in pieces {
            if logical >= count || logical < at {
                continue;
            }
            if logical > at {
                push(0, logical - at, &mut runs)?;
            }
            let n = n.min(count - logical);
            push(physical, n, &mut runs)?;
            at = logical + n;
        }
        if at < count {
            push(0, count - at, &mut runs)?;
        }
        Ok(runs)
    }

    /// An extent tree's node (`node`, its header first), at `depth` levels from the root, into
    /// `pieces`.
    fn extents<D: Device>(
        &self,
        disk: &mut Disk<D>,
        node: &[u8],
        depth: u32,
        pieces: &mut Vec<(u64, u64, u64)>,
    ) -> Result<(), i64> {
        if node.len() < 12 || u16_at(node, 0) != EXTENT_MAGIC || depth > 8 {
            return Err(err::IO);
        }
        let entries = (u16_at(node, 2) as usize).min((node.len() - 12) / 12);
        let leaf = u16_at(node, 6) == 0;
        for k in 0..entries {
            let e = &node[12 + k * 12..24 + k * 12];
            if leaf {
                let len = u16_at(e, 4) as u64;
                let (len, zeros) = if len > 32768 { (len - 32768, true) } else { (len, false) };
                let start = (u16_at(e, 6) as u64) << 32 | u32_at(e, 8) as u64;
                pieces.push((u32_at(e, 0) as u64, if zeros { 0 } else { start }, len));
            } else {
                let child = (u16_at(e, 8) as u64) << 32 | u32_at(e, 4) as u64;
                let mut b = vec![0u8; self.block as usize];
                disk.get(child * self.block, &mut b)?;
                self.extents(disk, &b, depth + 1, pieces)?;
            }
        }
        Ok(())
    }

    /// ext2/ext3's block map: twelve blocks, then single, double and triple indirect ones.
    fn mapped<D: Device>(
        &self,
        disk: &mut Disk<D>,
        map: &[u8; 60],
        count: u64,
        pieces: &mut Vec<(u64, u64, u64)>,
    ) -> Result<(), i64> {
        let per = self.block / 4;
        let mut logical = 0u64;
        for k in 0..12 {
            if logical >= count {
                return Ok(());
            }
            let b = u32_at(map, k * 4) as u64;
            pieces.push((logical, b, 1));
            logical += 1;
        }
        for (k, level) in [(12usize, 1u32), (13, 2), (14, 3)] {
            if logical >= count {
                break;
            }
            let b = u32_at(map, k * 4) as u64;
            let span = per.pow(level);
            if b == 0 {
                pieces.push((logical, 0, span));
            } else {
                self.indirect(disk, b, level, logical, count, pieces)?;
            }
            logical += span;
        }
        Ok(())
    }

    /// An indirect block `b` of `level` (1 single), mapping from `logical`.
    fn indirect<D: Device>(
        &self,
        disk: &mut Disk<D>,
        b: u64,
        level: u32,
        logical: u64,
        count: u64,
        pieces: &mut Vec<(u64, u64, u64)>,
    ) -> Result<(), i64> {
        let per = self.block / 4;
        let mut table = vec![0u8; self.block as usize];
        disk.get(b * self.block, &mut table)?;
        let span = per.pow(level - 1);
        for k in 0..per {
            let at = logical + k * span;
            if at >= count {
                break;
            }
            let child = u32_at(&table, k as usize * 4) as u64;
            if level == 1 || child == 0 {
                pieces.push((at, child, span));
            } else {
                self.indirect(disk, child, level - 1, at, count, pieces)?;
            }
        }
        Ok(())
    }

    /// A folder's entries: its files and folders (links, devices, sockets and pipes are not
    /// served here), without `.` and `..`.
    pub fn list<D: Device>(&self, disk: &mut Disk<D>, dir: &Entry) -> Result<Vec<Entry>, i64> {
        let runs = self.runs(disk, dir.first)?;
        let mut out = Vec::new();
        for (first, n) in runs {
            if first == 0 {
                continue;
            }
            let mut data = vec![0u8; (n as u64 * self.block) as usize];
            disk.get(self.offset(first), &mut data)?;
            for chunk in data.chunks(self.block as usize) {
                let mut at = 0;
                while at + 8 <= chunk.len() {
                    let number = u32_at(chunk, at);
                    let raw = u16_at(chunk, at + 4) as u64;
                    // Linux's ext4_rec_len_from_disk: a block of 64 KiB keeps the length in 16 bits.
                    let len = if self.block < 65536 {
                        raw
                    } else if raw == 65535 || raw == 0 {
                        self.block
                    } else {
                        (raw & 65532) | (raw & 3) << 16
                    } as usize;
                    if len < 8 || at + len > chunk.len() {
                        break;
                    }
                    let name_len = if self.filetype { chunk[at + 6] as usize } else { u16_at(chunk, at + 6) as usize };
                    let name = &chunk[at + 8..(at + 8 + name_len).min(at + len)];
                    if number != 0 && name != b"." && name != b".." {
                        let i = self.inode(disk, number)?;
                        if matches!(i.mode & S_IFMT, S_IFDIR | S_IFREG) {
                            let name = String::from_utf8_lossy(name).into_owned();
                            out.push(self.entry_of(&i, number, name, Some(dir.first)));
                        }
                    }
                    at += len;
                }
            }
        }
        Ok(out)
    }
}
