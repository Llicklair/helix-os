//! FAT32, read and written (docs/ampliacion.md, D8), from Microsoft's specification (FAT: General
//! Overview of On-Disk Format, 1.03) and what Linux's vfat does where the specification leaves a
//! choice: FAT32 is what the BPB says (FATSz16 0), the dirty state is the boot sector's byte 0x41,
//! and short names are made as vfat_create_shortname makes them. Pure logic over `Disk`.
//!
//! Every change goes through the cache of `Disk` and is written when its operation ends: all the
//! FATs (or the active one, if mirroring is off), the FSInfo sector with the free clusters counted
//! (the first change counts them in the FAT), and the folders' entries.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::disk::{Device, Disk, SECTOR, err};
use crate::names;
use crate::volume::{Entry, Place, days_from_civil};

const ATTR_READ_ONLY: u8 = 0x01;
const ATTR_VOLUME: u8 = 0x08;
const ATTR_DIRECTORY: u8 = 0x10;
const ATTR_ARCHIVE: u8 = 0x20;
const ATTR_LONG: u8 = 0x0f;
const END: u32 = 0x0fff_fff8;
const BAD: u32 = 0x0fff_fff7;
/// The most entries a folder may have (FAT spec, 6: 2 MiB of them).
const MOST_ENTRIES: u64 = 65536;
/// Linux's FAT_STATE_DIRTY, in the boot sector's byte 0x41 (BS_Reserved1).
const STATE: u64 = 0x41;

pub struct Fat32 {
    pub cluster_bytes: u64,
    fat_start: u64,
    fat_bytes: u64,
    fats: u32,
    /// With mirroring off (ExtFlags bit 7), the only FAT in use.
    active: Option<u32>,
    data_start: u64,
    /// Data clusters: 2 .. clusters + 2.
    clusters: u32,
    pub root: u32,
    fsinfo: Option<u64>,
    free: Option<u32>,
    next: u32,
    fsinfo_changed: bool,
    dirty: bool,
    pub serial: u32,
    pub label: String,
}

/// Whether sector `b` (512 bytes, the volume's first) is a FAT32 boot sector, as Linux tells:
/// valid sizes, and FATSz16 0 with FATSz32 not.
pub fn is_fat32(b: &[u8]) -> bool {
    let u16_at = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let bps = u16_at(11);
    let spc = b[13];
    b[510] == 0x55
        && b[511] == 0xaa
        && matches!(bps, 512 | 1024 | 2048 | 4096)
        && spc.is_power_of_two()
        && u16_at(14) > 0
        && b[16] > 0
        && u16_at(22) == 0
        && u32::from_le_bytes(b[36..40].try_into().unwrap()) != 0
}

fn u16_of(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_of(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// A DOS date and time (2 seconds), as seconds since 1970 in UTC (Linux's fat_time_fat2unix with
/// no time zone).
pub fn unix_of(date: u16, time: u16) -> i64 {
    let year = 1980 + (date >> 9) as i64;
    let month = ((date >> 5) & 15).max(1) as i64;
    let day = (date & 31).max(1) as i64;
    let seconds = ((time >> 11) as i64) * 3600 + ((time >> 5) & 63) as i64 * 60 + (time & 31) as i64 * 2;
    days_from_civil(year, month.min(12), day) * 86400 + seconds
}

/// Seconds since 1970 (UTC) as a DOS date and time; before 1980, its first day.
pub fn dos_of(t: i64) -> (u16, u16) {
    let t = t.max(days_from_civil(1980, 1, 1) * 86400);
    let (days, secs) = (t.div_euclid(86400), t.rem_euclid(86400));
    let (y, m, d) = crate::volume::civil_from_days(days);
    let y = (y - 1980).min(127);
    let date = (y as u16) << 9 | (m as u16) << 5 | d as u16;
    let time = ((secs / 3600) as u16) << 11 | (((secs / 60) % 60) as u16) << 5 | ((secs % 60) / 2) as u16;
    (date, time)
}

impl Fat32 {
    /// The file system whose boot sector is `b`, on `d`.
    pub fn mount<D: Device>(d: &mut Disk<D>, b: &[u8]) -> Result<Fat32, i64> {
        let bps = u16_of(b, 11) as u64;
        let spc = b[13] as u64;
        let reserved = u16_of(b, 14) as u64;
        let fats = b[16] as u32;
        let total = match u16_of(b, 19) {
            0 => u32_of(b, 32) as u64,
            n => n as u64,
        };
        let fat_sectors = u32_of(b, 36) as u64;
        let flags = u16_of(b, 40);
        let data = reserved + fats as u64 * fat_sectors;
        if total <= data {
            return Err(err::INVALID);
        }
        let by_size = (total - data) / spc;
        let by_fat = (fat_sectors * bps / 4).saturating_sub(2);
        let clusters = by_size.min(by_fat).min(0x0fff_fff5) as u32;
        let fsinfo = match u16_of(b, 48) as u64 {
            0 | 0xffff => None,
            s => Some(s * bps),
        };
        let mut fs = Fat32 {
            cluster_bytes: bps * spc,
            fat_start: reserved * bps,
            fat_bytes: fat_sectors * bps,
            fats,
            active: (flags & 0x80 != 0).then_some((flags & 0xf) as u32),
            data_start: data * bps,
            clusters,
            root: u32_of(b, 44),
            fsinfo,
            free: None,
            next: 2,
            fsinfo_changed: false,
            dirty: b[STATE as usize] & 1 != 0,
            serial: u32_of(b, 67),
            label: String::new(),
        };
        if fs.root < 2 || fs.root >= clusters + 2 {
            return Err(err::INVALID);
        }
        d.size = d.size.min((total * bps).div_ceil(SECTOR as u64));
        // FSInfo: where to start looking for free clusters (its count is checked when it is
        // first needed: it may be stale).
        if let Some(at) = fs.fsinfo {
            let mut s = [0u8; 512];
            if d.get(at, &mut s).is_ok() && u32_of(&s, 0) == 0x4161_5252 && u32_of(&s, 484) == 0x6141_7272 {
                let next = u32_of(&s, 492);
                if next >= 2 && next < clusters + 2 {
                    fs.next = next;
                }
            } else {
                fs.fsinfo = None;
            }
        }
        // The label: the root's volume entry, else the boot sector's (as blkid).
        let boot_label = trimmed(&b[71..82]);
        let root = fs.root_entry();
        let (_, bytes) = fs.folder(d, &root)?;
        fs.label = bytes
            .chunks_exact(32)
            .take_while(|e| e[0] != 0)
            .find(|e| e[0] != 0xe5 && e[11] & 0x3f == ATTR_VOLUME)
            .map(|e| trimmed(&e[..11]))
            .unwrap_or(boot_label);
        if fs.label == "NO NAME" {
            fs.label.clear();
        }
        Ok(fs)
    }

    pub fn root_entry(&self) -> Entry {
        Entry {
            name: String::new(),
            at: None,
            first: self.root,
            size: 0,
            valid: 0,
            contiguous: false,
            folder: true,
            read_only: false,
            mtime: 0,
            mtime_ns: 0,
            unix: None,
        }
    }

    fn valid(&self, c: u32) -> bool {
        c >= 2 && c < self.clusters + 2
    }

    fn fat_of(&self, c: u32) -> u64 {
        self.fat_start + self.active.unwrap_or(0) as u64 * self.fat_bytes + c as u64 * 4
    }

    /// The FAT's entry of cluster `c`.
    pub fn next_of<D: Device>(&self, d: &mut Disk<D>, c: u32) -> Result<u32, i64> {
        if !self.valid(c) {
            return Err(err::IO);
        }
        Ok(d.u32_at(self.fat_of(c))? & 0x0fff_ffff)
    }

    /// Cluster `c`'s entry becomes `v`, in every FAT in use; its high 4 bits stay.
    fn set<D: Device>(&mut self, d: &mut Disk<D>, c: u32, v: u32) -> Result<(), i64> {
        let fats: Vec<u32> = match self.active {
            Some(a) => vec![a],
            None => (0..self.fats).collect(),
        };
        for f in fats {
            let at = self.fat_start + f as u64 * self.fat_bytes + c as u64 * 4;
            let old = d.u32_at(at)?;
            d.put(at, &((old & 0xf000_0000) | (v & 0x0fff_ffff)).to_le_bytes())?;
        }
        Ok(())
    }

    /// The clusters of the chain from `first` (none for 0), in order.
    pub fn chain<D: Device>(&self, d: &mut Disk<D>, first: u32) -> Result<Vec<u32>, i64> {
        let mut out = Vec::new();
        let mut c = first;
        while c != 0 && c < END {
            if !self.valid(c) || out.len() > self.clusters as usize {
                return Err(err::IO);
            }
            out.push(c);
            c = self.next_of(d, c)?;
            if c == BAD {
                return Err(err::IO);
            }
        }
        Ok(out)
    }

    /// The chain as runs of clusters that follow each other: (first, how many).
    pub fn runs<D: Device>(&self, d: &mut Disk<D>, first: u32) -> Result<Vec<(u32, u32)>, i64> {
        Ok(runs_of(&self.chain(d, first)?))
    }

    /// Where cluster `c` starts, in bytes from the volume's start.
    pub fn offset(&self, c: u32) -> u64 {
        self.data_start + (c as u64 - 2) * self.cluster_bytes
    }

    /// A folder's clusters and bytes.
    pub fn folder<D: Device>(&self, d: &mut Disk<D>, dir: &Entry) -> Result<(Vec<u32>, Vec<u8>), i64> {
        let chain = self.chain(d, dir.first)?;
        let mut bytes = vec![0u8; chain.len() * self.cluster_bytes as usize];
        for (i, &c) in chain.iter().enumerate() {
            let cb = self.cluster_bytes as usize;
            d.get(self.offset(c), &mut bytes[i * cb..(i + 1) * cb])?;
        }
        Ok((chain, bytes))
    }

    /// What a folder has: its entries but `.`, `..`, the volume's label and what was removed, each
    /// with its long name if its long entries are good, else its short name.
    pub fn list<D: Device>(&self, d: &mut Disk<D>, dir: &Entry) -> Result<Vec<Entry>, i64> {
        let (_, bytes) = self.folder(d, dir)?;
        Ok(parse(&bytes, dir.first))
    }

    /// The short names in a folder.
    fn shorts(bytes: &[u8]) -> Vec<[u8; 11]> {
        bytes
            .chunks_exact(32)
            .take_while(|e| e[0] != 0)
            .filter(|e| e[0] != 0xe5 && e[11] != ATTR_LONG)
            .map(|e| e[..11].try_into().unwrap())
            .collect()
    }

    // --- Changing it -----------------------------------------------------------------------------

    /// Before the first change: the dirty state set, and the free clusters counted.
    pub fn begin<D: Device>(&mut self, d: &mut Disk<D>) -> Result<(), i64> {
        if self.free.is_none() {
            let mut free = 0;
            let fat = self.fat_start + self.active.unwrap_or(0) as u64 * self.fat_bytes;
            let mut chunk = vec![0u8; 64 * 1024];
            let mut c: u64 = 0;
            let end = self.clusters as u64 + 2;
            while c < end {
                let n = ((end - c) as usize).min(chunk.len() / 4);
                d.get(fat + c * 4, &mut chunk[..n * 4])?;
                for (i, e) in chunk[..n * 4].chunks_exact(4).enumerate() {
                    if c + i as u64 >= 2 && u32::from_le_bytes(e.try_into().unwrap()) & 0x0fff_ffff == 0 {
                        free += 1;
                    }
                }
                c += n as u64;
            }
            self.free = Some(free);
            self.fsinfo_changed = true;
        }
        if !self.dirty {
            let mut b = [0u8; 1];
            d.get(STATE, &mut b)?;
            d.put(STATE, &[b[0] | 1])?;
            self.dirty = true;
        }
        Ok(())
    }

    /// After a change: the FSInfo sector, if what it says changed.
    pub fn end<D: Device>(&mut self, d: &mut Disk<D>) -> Result<(), i64> {
        if self.fsinfo_changed
            && let (Some(at), Some(free)) = (self.fsinfo, self.free)
        {
            d.put(at + 488, &free.to_le_bytes())?;
            d.put(at + 492, &self.next.to_le_bytes())?;
            self.fsinfo_changed = false;
        }
        Ok(())
    }

    /// Unmounted cleanly: the dirty state cleared (as Linux's fat_set_state at umount).
    pub fn clean<D: Device>(&mut self, d: &mut Disk<D>) -> Result<(), i64> {
        self.end(d)?;
        let mut b = [0u8; 1];
        d.get(STATE, &mut b)?;
        if b[0] & 1 != 0 {
            d.put(STATE, &[b[0] & !1])?;
        }
        self.dirty = false;
        Ok(())
    }

    /// An operation failed half way, and what it changed was not written: what this keeps in
    /// memory about the volume is read again when needed.
    pub fn forget(&mut self) {
        self.free = None;
        self.dirty = false;
        self.fsinfo_changed = false;
    }

    /// Free clusters, if they were counted.
    pub fn free_clusters(&self) -> Option<u32> {
        self.free
    }

    /// `count` free clusters, linked as a chain (the last one its end), the first ones after
    /// `near` if it can.
    fn allocate<D: Device>(&mut self, d: &mut Disk<D>, near: u32, count: u32) -> Result<Vec<u32>, i64> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if self.free.is_some_and(|f| f < count) {
            return Err(err::NO_SPACE);
        }
        let mut got = Vec::with_capacity(count as usize);
        let start = if self.valid(near.wrapping_add(1)) { near + 1 } else { self.next };
        let mut c = start;
        let mut looked = 0u64;
        while got.len() < count as usize {
            if looked > self.clusters as u64 {
                return Err(err::NO_SPACE);
            }
            if !self.valid(c) {
                c = 2;
            }
            if self.next_of(d, c)? == 0 {
                got.push(c);
            }
            c += 1;
            looked += 1;
        }
        for i in 0..got.len() {
            let v = if i + 1 < got.len() { got[i + 1] } else { 0x0fff_ffff };
            self.set(d, got[i], v)?;
        }
        if let Some(f) = self.free.as_mut() {
            *f -= count;
        }
        self.next = if self.valid(c) { c } else { 2 };
        self.fsinfo_changed = true;
        Ok(got)
    }

    /// The chain from `first` goes back to being free.
    fn release<D: Device>(&mut self, d: &mut Disk<D>, first: u32) -> Result<(), i64> {
        let chain = self.chain(d, first)?;
        for &c in &chain {
            self.set(d, c, 0)?;
        }
        if let Some(f) = self.free.as_mut() {
            *f += chain.len() as u32;
        }
        self.fsinfo_changed = true;
        Ok(())
    }

    /// Byte offset of entry `index` of the folder whose clusters are `chain`.
    fn slot(&self, chain: &[u32], index: u32) -> Result<u64, i64> {
        let at = index as u64 * 32;
        let c = *chain.get((at / self.cluster_bytes) as usize).ok_or(err::IO)?;
        Ok(self.offset(c) + at % self.cluster_bytes)
    }

    /// The short entry of `e` says its first cluster, size, date and attributes again.
    pub fn store<D: Device>(&mut self, d: &mut Disk<D>, e: &Entry, now: Option<i64>) -> Result<(), i64> {
        let Some(at) = e.at else { return Ok(()) };
        let chain = self.chain(d, at.dir)?;
        let off = self.slot(&chain, at.end)?;
        let mut s = [0u8; 32];
        d.get(off, &mut s)?;
        s[20..22].copy_from_slice(&((e.first >> 16) as u16).to_le_bytes());
        s[26..28].copy_from_slice(&(e.first as u16).to_le_bytes());
        if !e.folder {
            s[28..32].copy_from_slice(&(e.size as u32).to_le_bytes());
        }
        s[11] = if e.read_only { s[11] | ATTR_READ_ONLY } else { s[11] & !ATTR_READ_ONLY };
        if let Some(now) = now {
            let (date, time) = dos_of(now);
            s[22..24].copy_from_slice(&time.to_le_bytes());
            s[24..26].copy_from_slice(&date.to_le_bytes());
            s[18..20].copy_from_slice(&date.to_le_bytes());
            if !e.folder {
                s[11] |= ATTR_ARCHIVE;
            }
        }
        d.put(off, &s)
    }

    /// A new entry `name` in folder `dir`: its long entries if it needs them, and its short one
    /// (unique in the folder). A folder made has its own cluster with `.` and `..`.
    #[allow(clippy::too_many_arguments)]
    pub fn insert<D: Device>(
        &mut self,
        d: &mut Disk<D>,
        dir: &Entry,
        name: &str,
        folder: bool,
        first: u32,
        size: u64,
        attr: u8,
        when: (u16, u16, u8, u16, u16),
    ) -> Result<Entry, i64> {
        let (mut chain, bytes) = self.folder(d, dir)?;
        let exact = names::exact_short(name);
        let short = match exact {
            Some(s) if !Self::shorts(&bytes).contains(&s) => s,
            _ => {
                let (base, ext, lost) = names::basis(name);
                let taken = Self::shorts(&bytes);
                let plain = names::plain(&base, &ext);
                if !lost && !taken.contains(&plain) {
                    plain
                } else {
                    (1..1_000_000)
                        .map(|n| names::with_number(&base, &ext, n))
                        .find(|s| !taken.contains(s))
                        .ok_or(err::NO_SPACE)?
                }
            }
        };
        let long = if exact == Some(short) { Vec::new() } else { names::utf16_of(name) };
        let slots = long.len().div_ceil(13) as u32 + 1;
        // A run of free entries, or more clusters for the folder.
        let total = (bytes.len() / 32) as u32;
        let mut start = None;
        let mut run = 0;
        for i in 0..total {
            let b = bytes[i as usize * 32];
            if b == 0 || b == 0xe5 {
                run += 1;
                if run == slots {
                    start = Some(i + 1 - slots);
                    break;
                }
            } else {
                run = 0;
            }
        }
        let start = match start {
            Some(s) => s,
            None => {
                let free_tail = run;
                let need = (slots - free_tail) as u64 * 32;
                let more = need.div_ceil(self.cluster_bytes) as u32;
                if (total as u64 + more as u64 * self.cluster_bytes / 32) > MOST_ENTRIES {
                    return Err(err::NO_SPACE);
                }
                let last = *chain.last().ok_or(err::IO)?;
                let got = self.allocate(d, last, more)?;
                self.set(d, last, got[0])?;
                for &c in &got {
                    for k in 0..self.cluster_bytes / SECTOR as u64 {
                        d.put(self.offset(c) + k * SECTOR as u64, &[0u8; SECTOR])?;
                    }
                }
                chain.extend(got);
                total - free_tail
            }
        };
        let sum = names::checksum(&short);
        let n = slots - 1;
        for k in 0..n {
            // Entry `k` of the run holds part n - k of the name (the last part first).
            let part = n - k;
            let mut e = [0u8; 32];
            e[0] = part as u8 | if k == 0 { 0x40 } else { 0 };
            e[11] = ATTR_LONG;
            e[13] = sum;
            let from = (part as usize - 1) * 13;
            for j in 0..13 {
                let unit = match long.get(from + j) {
                    Some(&u) => u,
                    None if from + j == long.len() => 0,
                    None => 0xffff,
                };
                let at = match j {
                    0..=4 => 1 + j * 2,
                    5..=10 => 14 + (j - 5) * 2,
                    _ => 28 + (j - 11) * 2,
                };
                e[at..at + 2].copy_from_slice(&unit.to_le_bytes());
            }
            d.put(self.slot(&chain, start + k)?, &e)?;
        }
        let mut e = [0u8; 32];
        e[..11].copy_from_slice(&short);
        e[11] = attr | if folder { ATTR_DIRECTORY } else { 0 };
        let (cdate, ctime, tenths, wdate, wtime) = when;
        e[13] = tenths;
        e[14..16].copy_from_slice(&ctime.to_le_bytes());
        e[16..18].copy_from_slice(&cdate.to_le_bytes());
        e[18..20].copy_from_slice(&wdate.to_le_bytes());
        e[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
        e[22..24].copy_from_slice(&wtime.to_le_bytes());
        e[24..26].copy_from_slice(&wdate.to_le_bytes());
        e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
        if !folder {
            e[28..32].copy_from_slice(&(size as u32).to_le_bytes());
        }
        let end = start + slots - 1;
        d.put(self.slot(&chain, end)?, &e)?;
        Ok(Entry {
            name: String::from(name),
            at: Some(Place { dir: dir.first, start, end }),
            first,
            size: if folder { 0 } else { size },
            valid: size,
            contiguous: false,
            folder,
            read_only: attr & ATTR_READ_ONLY != 0,
            mtime: unix_of(wdate, wtime),
            mtime_ns: 0,
            unix: None,
        })
    }

    /// The entries of `e` are removed from its folder (marked 0xE5); its clusters stay.
    pub fn unlink<D: Device>(&mut self, d: &mut Disk<D>, e: &Entry) -> Result<(), i64> {
        let Some(at) = e.at else { return Err(err::BUSY) };
        let chain = self.chain(d, at.dir)?;
        for i in at.start..=at.end {
            d.put(self.slot(&chain, i)?, &[0xe5])?;
        }
        Ok(())
    }

    /// The short entry of `e` as it is on the disk (to copy it when it is renamed).
    pub fn raw<D: Device>(&self, d: &mut Disk<D>, e: &Entry) -> Result<[u8; 32], i64> {
        let at = e.at.ok_or(err::BUSY)?;
        let chain = self.chain(d, at.dir)?;
        let mut s = [0u8; 32];
        d.get(self.slot(&chain, at.end)?, &mut s)?;
        Ok(s)
    }

    /// A new folder's cluster: zeros, then `.` (itself) and `..` (its parent; 0 for the root).
    pub fn make_folder<D: Device>(&mut self, d: &mut Disk<D>, parent: u32, now: i64) -> Result<u32, i64> {
        let c = self.allocate(d, parent, 1)?[0];
        for k in 0..self.cluster_bytes / SECTOR as u64 {
            d.put(self.offset(c) + k * SECTOR as u64, &[0u8; SECTOR])?;
        }
        let up = if parent == self.root { 0 } else { parent };
        let (date, time) = dos_of(now);
        for (i, (name, first)) in [(&b".          "[..], c), (&b"..         "[..], up)].into_iter().enumerate() {
            let mut e = [0u8; 32];
            e[..11].copy_from_slice(name);
            e[11] = ATTR_DIRECTORY;
            e[14..16].copy_from_slice(&time.to_le_bytes());
            e[16..18].copy_from_slice(&date.to_le_bytes());
            e[18..20].copy_from_slice(&date.to_le_bytes());
            e[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
            e[22..24].copy_from_slice(&time.to_le_bytes());
            e[24..26].copy_from_slice(&date.to_le_bytes());
            e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
            d.put(self.offset(c) + i as u64 * 32, &e)?;
        }
        Ok(c)
    }

    /// A folder moved to another parent: its `..` says the new one.
    pub fn new_parent<D: Device>(&mut self, d: &mut Disk<D>, folder: u32, parent: u32) -> Result<(), i64> {
        let up = if parent == self.root { 0 } else { parent };
        let at = self.offset(folder) + 32;
        let mut e = [0u8; 32];
        d.get(at, &mut e)?;
        if &e[..11] != b"..         " {
            return Ok(());
        }
        e[20..22].copy_from_slice(&((up >> 16) as u16).to_le_bytes());
        e[26..28].copy_from_slice(&(up as u16).to_le_bytes());
        d.put(at, &e)
    }

    /// Frees a file's or a folder's clusters.
    pub fn free_chain<D: Device>(&mut self, d: &mut Disk<D>, first: u32) -> Result<(), i64> {
        if first == 0 { Ok(()) } else { self.release(d, first) }
    }

    /// The clusters of `e` grow to `count` (the new ones after its last), given its runs: the
    /// runs then have them too. A file without clusters gets its first.
    pub fn grow<D: Device>(
        &mut self,
        d: &mut Disk<D>,
        e: &mut Entry,
        runs: &mut Vec<(u32, u32)>,
        count: u64,
    ) -> Result<(), i64> {
        let have: u64 = runs.iter().map(|r| r.1 as u64).sum();
        if count <= have {
            return Ok(());
        }
        let last = runs.last().map(|r| r.0 + r.1 - 1);
        let got = self.allocate(d, last.unwrap_or(self.next.saturating_sub(1)), (count - have) as u32)?;
        match last {
            Some(l) => self.set(d, l, got[0])?,
            None => e.first = got[0],
        }
        let mut all: Vec<(u32, u32)> = core::mem::take(runs);
        for c in got {
            match all.last_mut() {
                Some(r) if r.0 + r.1 == c => r.1 += 1,
                _ => all.push((c, 1)),
            }
        }
        *runs = all;
        Ok(())
    }

    /// The clusters of `e` shrink to `count`: the rest are free.
    pub fn shrink<D: Device>(
        &mut self,
        d: &mut Disk<D>,
        e: &mut Entry,
        runs: &mut Vec<(u32, u32)>,
        count: u64,
    ) -> Result<(), i64> {
        let chain: Vec<u32> = runs.iter().flat_map(|&(c, n)| c..c + n).collect();
        if count as usize >= chain.len() {
            return Ok(());
        }
        if count == 0 {
            self.release(d, e.first)?;
            e.first = 0;
        } else {
            let keep = chain[count as usize - 1];
            let rest = chain[count as usize];
            self.set(d, keep, 0x0fff_ffff)?;
            self.release(d, rest)?;
        }
        *runs = runs_of(&chain[..count as usize]);
        Ok(())
    }

    pub fn clusters_count(&self) -> u32 {
        self.clusters
    }
}

fn trimmed(b: &[u8]) -> String {
    let end = b.iter().rposition(|&c| c != b' ' && c != 0).map_or(0, |i| i + 1);
    b[..end].iter().map(|&c| c as char).collect()
}

/// Clusters in order, as runs that follow each other.
pub fn runs_of(chain: &[u32]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &c in chain {
        match out.last_mut() {
            Some(r) if r.0 + r.1 == c => r.1 += 1,
            _ => out.push((c, 1)),
        }
    }
    out
}

/// The entries of a folder's bytes (whose first cluster is `dir`).
pub fn parse(bytes: &[u8], dir: u32) -> Vec<Entry> {
    let mut out = Vec::new();
    // The long name being read: its units, the next part expected, its checksum, where it began.
    let mut long: Vec<[u16; 13]> = Vec::new();
    let mut expect = 0u8;
    let mut sum = 0u8;
    let mut began = 0u32;
    for (i, e) in bytes.chunks_exact(32).enumerate() {
        let i = i as u32;
        if e[0] == 0 {
            break;
        }
        if e[0] == 0xe5 {
            expect = 0;
            continue;
        }
        if e[11] & 0x3f == ATTR_LONG {
            let ord = e[0];
            let part = ord & 0x1f;
            if ord & 0x40 != 0 {
                long = vec![[0xffff; 13]; part as usize];
                expect = part;
                sum = e[13];
                began = i;
            }
            if part == 0 || part != expect || e[13] != sum {
                expect = 0;
                continue;
            }
            let mut units = [0u16; 13];
            for (j, u) in units.iter_mut().enumerate() {
                let at = match j {
                    0..=4 => 1 + j * 2,
                    5..=10 => 14 + (j - 5) * 2,
                    _ => 28 + (j - 11) * 2,
                };
                *u = u16::from_le_bytes([e[at], e[at + 1]]);
            }
            long[part as usize - 1] = units;
            expect = part - 1;
            if expect == 0 {
                expect = 0xff; // complete: the short entry comes next
            }
            continue;
        }
        let short: [u8; 11] = e[..11].try_into().unwrap();
        let complete = expect == 0xff && names::checksum(&short) == sum;
        let start = if complete { began } else { i };
        expect = 0;
        if e[11] & ATTR_VOLUME != 0 || &short[..2] == b". " || &short[..3] == b".. " {
            continue;
        }
        let name = if complete {
            let units: Vec<u16> = long.iter().flatten().copied().take_while(|&u| u != 0 && u != 0xffff).collect();
            names::string_of(&units)
        } else {
            names::short_shown(&short, e[12])
        };
        let first = (u16_of(e, 20) as u32) << 16 | u16_of(e, 26) as u32;
        let folder = e[11] & ATTR_DIRECTORY != 0;
        let size = if folder { 0 } else { u32_of(e, 28) as u64 };
        out.push(Entry {
            name,
            at: Some(Place { dir, start, end: i }),
            first,
            size,
            valid: size,
            contiguous: false,
            folder,
            read_only: e[11] & ATTR_READ_ONLY != 0,
            mtime: unix_of(u16_of(e, 24), u16_of(e, 22)),
            mtime_ns: 0,
            unix: None,
        });
    }
    out
}
