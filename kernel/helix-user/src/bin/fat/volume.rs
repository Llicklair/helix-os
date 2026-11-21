//! A FAT32 or exFAT volume (docs/ampliacion.md, D8): where it is on the stick (the whole stick, or
//! the first partition of its MBR or its GPT that has one), and what the `fat` server asks of it,
//! whichever it is: finding names, listing folders, reading, and on FAT32 writing, making, removing
//! and renaming. What a file or folder looks like to programs (owner, mode, links) is the server's;
//! here, sizes and dates as Linux's vfat and exfat give them. Pure logic.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::disk::{Device, Disk, SECTOR, err};
use crate::exfat::{self, Exfat};
use crate::fat32::{self, Fat32};
use crate::names;

/// Where an entry is in its folder: the folder's first cluster, and the index of its first and
/// last 32-byte entries (FAT: its long name's first, and its short entry; exFAT: its set).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place {
    pub dir: u32,
    pub start: u32,
    pub end: u32,
}

/// A file or a folder.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    /// None: the root.
    pub at: Option<Place>,
    pub first: u32,
    /// A file's bytes (exFAT: also a folder's, its DataLength).
    pub size: u64,
    /// exFAT's ValidDataLength: what is past it reads as zeros. FAT: the size.
    pub valid: u64,
    /// exFAT: its clusters are one run (NoFatChain).
    pub contiguous: bool,
    pub folder: bool,
    /// The read-only attribute.
    pub read_only: bool,
    pub mtime: i64,
    pub mtime_ns: u32,
}

/// Days since 1970-01-01 of a date of the proleptic Gregorian calendar (H. Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The date of a day since 1970-01-01: (year, month, day).
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

/// Its mode, as Linux shows a FAT or exFAT entry mounted with fmask=0177 and dmask=0077: folders
/// 0700, files 0600, and without write with the read-only attribute (folders keep it, as vfat
/// without `rodir`).
pub fn mode_of(e: &Entry) -> u32 {
    if e.folder {
        0o040700
    } else if e.read_only {
        0o100400
    } else {
        0o100600
    }
}

pub enum Fs {
    Fat32(Fat32),
    Exfat(Exfat),
}

pub struct Volume<D: Device> {
    pub disk: Disk<D>,
    pub fs: Fs,
    /// The stick says it cannot be written, or the file system is exFAT.
    pub read_only: bool,
}

/// The first sector of a volume on `dev`, and its boot sector: the stick's sector 0 itself, or the
/// first partition of its MBR, or of its GPT, with FAT32 or exFAT.
fn find<D: Device>(dev: &mut D) -> Result<(u64, Vec<u8>), i64> {
    let mut b = vec![0u8; SECTOR];
    dev.read(0, &mut b)?;
    let any = |s: &[u8]| fat32::is_fat32(s) || exfat::is_exfat(s);
    if any(&b) {
        return Ok((0, b));
    }
    if b[510] != 0x55 || b[511] != 0xaa {
        return Err(err::INVALID);
    }
    let mut starts = Vec::new();
    for i in 0..4 {
        let e = &b[446 + i * 16..462 + i * 16];
        let start = u32::from_le_bytes(e[8..12].try_into().unwrap()) as u64;
        match e[4] {
            0 => {}
            0xee => {
                // A GPT: its header at sector 1, its entries where it says.
                let mut h = vec![0u8; SECTOR];
                dev.read(1, &mut h)?;
                if &h[..8] == b"EFI PART" {
                    let lba = u64::from_le_bytes(h[72..80].try_into().unwrap());
                    let count = u32::from_le_bytes(h[80..84].try_into().unwrap()).min(128) as usize;
                    let size = u32::from_le_bytes(h[84..88].try_into().unwrap()) as usize;
                    if (128..=512).contains(&size) && lba > 0 && lba < dev.sectors() {
                        let mut t = vec![0u8; (count * size).div_ceil(SECTOR) * SECTOR];
                        dev.read(lba, &mut t)?;
                        for k in 0..count {
                            let e = &t[k * size..k * size + 128];
                            if e[..16].iter().any(|&x| x != 0) {
                                starts.push(u64::from_le_bytes(e[32..40].try_into().unwrap()));
                            }
                        }
                    }
                }
            }
            _ if start > 0 => starts.push(start),
            _ => {}
        }
    }
    for start in starts {
        if start >= dev.sectors() {
            continue;
        }
        let mut s = vec![0u8; SECTOR];
        dev.read(start, &mut s)?;
        if any(&s) {
            return Ok((start, s));
        }
    }
    Err(err::INVALID)
}

impl<D: Device> Volume<D> {
    /// The volume on `dev` (`read_only` if the stick says it cannot be written).
    pub fn mount(mut dev: D, read_only: bool) -> Result<Volume<D>, i64> {
        let (base, boot) = find(&mut dev)?;
        let mut disk = Disk::new(dev, base);
        let fs = if exfat::is_exfat(&boot) {
            Fs::Exfat(Exfat::mount(&mut disk, &boot)?)
        } else {
            Fs::Fat32(Fat32::mount(&mut disk, &boot)?)
        };
        let read_only = read_only || matches!(fs, Fs::Exfat(_));
        Ok(Volume { disk, fs, read_only })
    }

    pub fn kind(&self) -> &'static str {
        match self.fs {
            Fs::Fat32(_) => "FAT32",
            Fs::Exfat(_) => "exFAT",
        }
    }

    pub fn label(&self) -> String {
        match &self.fs {
            Fs::Fat32(f) => f.label.clone(),
            Fs::Exfat(x) => x.label.clone(),
        }
    }

    /// Its serial number as blkid and udisks write it: ABCD-1234.
    pub fn serial(&self) -> String {
        let s = match &self.fs {
            Fs::Fat32(f) => f.serial,
            Fs::Exfat(x) => x.serial,
        };
        format!("{:04X}-{:04X}", s >> 16, s & 0xffff)
    }

    pub fn cluster_bytes(&self) -> u64 {
        match &self.fs {
            Fs::Fat32(f) => f.cluster_bytes,
            Fs::Exfat(x) => x.cluster_bytes,
        }
    }

    pub fn root(&self) -> Entry {
        match &self.fs {
            Fs::Fat32(f) => f.root_entry(),
            Fs::Exfat(x) => x.root_entry(),
        }
    }

    pub fn list(&mut self, dir: &Entry) -> Result<Vec<Entry>, i64> {
        if !dir.folder {
            return Err(err::NOT_DIRECTORY);
        }
        match &self.fs {
            Fs::Fat32(f) => f.list(&mut self.disk, dir),
            Fs::Exfat(x) => x.list(&mut self.disk, dir),
        }
    }

    /// Whether two names are the same name here.
    fn same(&self, a: &str, b: &str) -> bool {
        match &self.fs {
            Fs::Fat32(_) => names::same(a, b),
            Fs::Exfat(x) => x.same(a, b),
        }
    }

    /// The entry named `name` in folder `dir` (case does not count).
    pub fn find(&mut self, dir: &Entry, name: &str) -> Result<Entry, i64> {
        let list = self.list(dir)?;
        list.into_iter().find(|e| self.same(&e.name, name)).ok_or(err::NOT_FOUND)
    }

    /// A path's parts from the root: (its folder, itself); the root is its own folder.
    pub fn lookup(&mut self, parts: &[&str]) -> Result<(Entry, Entry), i64> {
        let mut parent = self.root();
        let mut here = self.root();
        for part in parts {
            if !here.folder {
                return Err(err::NOT_DIRECTORY);
            }
            let next = self.find(&here, part)?;
            parent = here;
            here = next;
        }
        Ok((parent, here))
    }

    /// A file's or folder's clusters, as runs.
    pub fn runs(&mut self, e: &Entry) -> Result<Vec<(u32, u32)>, i64> {
        match &self.fs {
            Fs::Fat32(f) => f.runs(&mut self.disk, e.first),
            Fs::Exfat(x) if e.at.is_none() => x.runs(&mut self.disk, e.first, false, 0),
            Fs::Exfat(_) if e.size == 0 => Ok(Vec::new()),
            Fs::Exfat(x) => x.runs(&mut self.disk, e.first, e.contiguous, e.size),
        }
    }

    /// Its size as Linux gives it: a file's bytes, a folder's clusters.
    pub fn size_of(&mut self, e: &Entry) -> Result<u64, i64> {
        if !e.folder {
            return Ok(e.size);
        }
        match &self.fs {
            Fs::Exfat(x) if e.at.is_none() => x.root_size(&mut self.disk),
            Fs::Exfat(_) => Ok(e.size),
            Fs::Fat32(_) => {
                let runs = self.runs(e)?;
                Ok(runs.iter().map(|r| r.1 as u64).sum::<u64>() * self.cluster_bytes())
            }
        }
    }

    /// Its links: 1 for a file; 2 and its subfolders for a folder.
    pub fn links_of(&mut self, e: &Entry) -> Result<u32, i64> {
        if !e.folder {
            return Ok(1);
        }
        Ok(2 + self.list(e)?.iter().filter(|c| c.folder).count() as u32)
    }

    /// Where file byte `pos` is on the volume, and how many bytes follow it there.
    fn place_of(&self, runs: &[(u32, u32)], pos: u64) -> Option<(u64, u64)> {
        let cb = self.cluster_bytes();
        let mut skip = pos;
        for &(c, n) in runs {
            let run = n as u64 * cb;
            if skip < run {
                let at = match &self.fs {
                    Fs::Fat32(f) => f.offset(c),
                    Fs::Exfat(x) => x.offset(c),
                };
                return Some((at + skip, run - skip));
            }
            skip -= run;
        }
        None
    }

    /// Bytes of a file from `pos` (its `runs`): how many, up to its size; past exFAT's valid
    /// length, zeros.
    pub fn read(&mut self, e: &Entry, runs: &[(u32, u32)], pos: u64, out: &mut [u8]) -> Result<usize, i64> {
        if e.folder {
            return Err(err::IS_DIRECTORY);
        }
        if pos >= e.size {
            return Ok(0);
        }
        let n = ((e.size - pos) as usize).min(out.len());
        let valid = e.valid.min(e.size);
        let mut done = 0;
        while done < n {
            let at = pos + done as u64;
            if at >= valid {
                out[done..n].fill(0);
                break;
            }
            let (disk, here) = self.place_of(runs, at).ok_or(err::IO)?;
            let take = (n - done).min(here as usize).min((valid - at) as usize).min(256 * SECTOR);
            let first = disk / SECTOR as u64;
            let last = (disk + take as u64).div_ceil(SECTOR as u64);
            let mut buf = vec![0u8; ((last - first) as usize) * SECTOR];
            self.disk.read_data(first, &mut buf)?;
            let from = (disk - first * SECTOR as u64) as usize;
            out[done..done + take].copy_from_slice(&buf[from..from + take]);
            done += take;
        }
        Ok(n)
    }

    /// The FAT32 volume and its disk, to change them (EROFS if it cannot be written).
    fn parts(&mut self) -> Result<(&mut Fat32, &mut Disk<D>), i64> {
        if self.read_only {
            return Err(err::READ_ONLY);
        }
        match &mut self.fs {
            Fs::Fat32(f) => Ok((f, &mut self.disk)),
            Fs::Exfat(_) => Err(err::READ_ONLY),
        }
    }

    /// Bytes at a byte offset of the volume, as file data: whole sectors at once, and the sector
    /// at each end read first.
    fn put_data(&mut self, at: u64, data: &[u8]) -> Result<(), i64> {
        let s = SECTOR as u64;
        let first = at / s;
        let last = (at + data.len() as u64).div_ceil(s);
        let mut buf = vec![0u8; ((last - first) * s) as usize];
        let from = (at - first * s) as usize;
        if from != 0 {
            self.disk.read_data(first, &mut buf[..SECTOR])?;
        }
        if (at + data.len() as u64) % s != 0 && (last - 1 > first || from == 0) {
            let k = buf.len() - SECTOR;
            self.disk.read_data(last - 1, &mut buf[k..])?;
        }
        buf[from..from + data.len()].copy_from_slice(data);
        self.disk.write_data(first, &buf)
    }

    /// `data` written into a file's clusters (`runs`) from `pos`, in pieces of at most 128 KiB.
    fn put_file(&mut self, runs: &[(u32, u32)], pos: u64, data: &[u8]) -> Result<(), i64> {
        let mut done = 0;
        while done < data.len() {
            let (disk, here) = self.place_of(runs, pos + done as u64).ok_or(err::IO)?;
            let take = (data.len() - done).min(here as usize).min(256 * SECTOR);
            self.put_data(disk, &data[done..done + take])?;
            done += take;
        }
        Ok(())
    }

    /// Writes `data` at `pos` of file `e` (its `runs`): more clusters if it needs them, and zeros
    /// between its end and `pos`, as Linux's fat_cont_expand. How many bytes.
    pub fn write(
        &mut self,
        e: &mut Entry,
        runs: &mut Vec<(u32, u32)>,
        pos: u64,
        data: &[u8],
        now: i64,
    ) -> Result<usize, i64> {
        let end = pos.checked_add(data.len() as u64).ok_or(err::TOO_BIG)?;
        if end > u32::MAX as u64 {
            return Err(err::TOO_BIG);
        }
        if data.is_empty() {
            return Ok(0);
        }
        let cb = self.cluster_bytes();
        let (fat, disk) = self.parts()?;
        fat.begin(disk)?;
        fat.grow(disk, e, runs, end.div_ceil(cb))?;
        if pos > e.size {
            let gap = vec![0u8; (pos - e.size) as usize];
            self.put_file(runs, e.size, &gap)?;
        }
        self.put_file(runs, pos, data)?;
        e.size = e.size.max(end);
        e.valid = e.size;
        let (fat, disk) = self.parts()?;
        fat.store(disk, e, Some(now))?;
        Ok(data.len())
    }

    /// File `e` is `size` bytes long from now on: its clusters freed past it, or more of them
    /// with zeros.
    pub fn truncate(&mut self, e: &mut Entry, runs: &mut Vec<(u32, u32)>, size: u64, now: i64) -> Result<(), i64> {
        if e.folder {
            return Err(err::IS_DIRECTORY);
        }
        if size > u32::MAX as u64 {
            return Err(err::TOO_BIG);
        }
        let cb = self.cluster_bytes();
        let (fat, disk) = self.parts()?;
        fat.begin(disk)?;
        if size < e.size {
            fat.shrink(disk, e, runs, size.div_ceil(cb))?;
        } else if size > e.size {
            fat.grow(disk, e, runs, size.div_ceil(cb))?;
            let gap = vec![0u8; (size - e.size) as usize];
            self.put_file(runs, e.size, &gap)?;
        }
        e.size = size;
        e.valid = size;
        let (fat, disk) = self.parts()?;
        fat.store(disk, e, Some(now))?;
        Ok(())
    }

    /// A folder's date changes (something was made, removed or renamed in it); not the root's,
    /// which has none.
    fn touch(&mut self, dir: &Entry, now: i64) -> Result<(), i64> {
        if dir.at.is_none() {
            return Ok(());
        }
        let (fat, disk) = self.parts()?;
        fat.store(disk, dir, Some(now))
    }

    /// A new file or folder named `name` in `dir`.
    pub fn create(&mut self, dir: &Entry, name: &str, folder: bool, now: i64) -> Result<Entry, i64> {
        let name = names::long_name(name)?;
        self.parts()?;
        if self.find(dir, &name).is_ok() {
            return Err(err::EXISTS);
        }
        let (fat, disk) = self.parts()?;
        fat.begin(disk)?;
        let first = if folder { fat.make_folder(disk, dir.first, now)? } else { 0 };
        let (date, time) = fat32::dos_of(now);
        let tenths = ((now.rem_euclid(2)) * 100) as u8;
        let attr = if folder { 0 } else { 0x20 };
        let e = fat.insert(disk, dir, &name, folder, first, 0, attr, (date, time, tenths, date, time))?;
        self.touch(dir, now)?;
        Ok(e)
    }

    /// Entry `e` leaves folder `dir`; its clusters too if `free` (else the caller frees them when
    /// nothing has it open: `free_clusters`).
    pub fn remove(&mut self, dir: &Entry, e: &Entry, free: bool, now: i64) -> Result<(), i64> {
        let (fat, disk) = self.parts()?;
        fat.begin(disk)?;
        fat.unlink(disk, e)?;
        if free {
            fat.free_chain(disk, e.first)?;
        }
        self.touch(dir, now)
    }

    /// The clusters of a file removed while it was open, freed now.
    pub fn free_clusters(&mut self, first: u32) -> Result<(), i64> {
        let (fat, disk) = self.parts()?;
        fat.begin(disk)?;
        fat.free_chain(disk, first)
    }

    /// `e`, in folder `from`, becomes `name` in folder `to`, with its clusters, attributes and
    /// dates; a folder that changes parent has its `..` changed. What `to` had with that name is
    /// removed first (a file over a file, an empty folder over a folder), and given back: its
    /// clusters are not freed here. (The new entry, what it replaced.)
    pub fn rename(
        &mut self,
        from: &Entry,
        e: &Entry,
        to: &Entry,
        name: &str,
        now: i64,
    ) -> Result<(Entry, Option<Entry>), i64> {
        let name = names::long_name(name)?;
        self.parts()?;
        let mut replaced = None;
        if let Ok(there) = self.find(to, &name) {
            if there.at == e.at {
                if there.name == name {
                    return Ok((e.clone(), None)); // the same name: nothing to do
                }
            } else {
                match (e.folder, there.folder) {
                    (true, false) => return Err(err::NOT_DIRECTORY),
                    (false, true) => return Err(err::IS_DIRECTORY),
                    (true, true) if !self.list(&there)?.is_empty() => return Err(err::NOT_EMPTY),
                    _ => {}
                }
                replaced = Some(there);
            }
        }
        let (fat, disk) = self.parts()?;
        fat.begin(disk)?;
        let raw = fat.raw(disk, e)?;
        if let Some(r) = &replaced {
            fat.unlink(disk, r)?;
        }
        let u16_of = |at: usize| u16::from_le_bytes([raw[at], raw[at + 1]]);
        let when = (u16_of(16), u16_of(14), raw[13], u16_of(24), u16_of(22));
        // `insert` puts the folder bit back itself.
        let mut new = fat.insert(disk, to, &name, e.folder, e.first, e.size, raw[11] & !0x10, when)?;
        // Within one folder, `insert` may have used entries after e's: e's place is still good.
        fat.unlink(disk, e)?;
        if e.folder && from.first != to.first {
            fat.new_parent(disk, e.first, to.first)?;
        }
        new.mtime = e.mtime;
        self.touch(from, now)?;
        if from.first != to.first {
            self.touch(to, now)?;
        }
        Ok((new, replaced))
    }

    /// The end of an operation: what changed is written; if it failed, what it changed and did
    /// not write is forgotten.
    pub fn finish(&mut self, ok: bool) -> Result<(), i64> {
        if !ok {
            self.disk.forget();
            if let Fs::Fat32(f) = &mut self.fs {
                f.forget();
            }
            return Ok(());
        }
        if let Fs::Fat32(f) = &mut self.fs {
            f.end(&mut self.disk)?;
        }
        self.disk.commit()
    }

    /// Written and clean: the dirty state cleared, and on the stick itself.
    pub fn unmount(&mut self) -> Result<(), i64> {
        if let Fs::Fat32(f) = &mut self.fs
            && !self.read_only
        {
            f.clean(&mut self.disk)?;
        }
        self.disk.commit()?;
        self.disk.flush()
    }
}
