//! exFAT, read (docs/ampliacion.md, D8), from Microsoft's exFAT File System Specification: the
//! boot sector, the FAT (only for what is not one run of clusters: NoFatChain), the up-case table
//! (compressed or not) to find names without telling case apart, and the entry sets of the folders
//! (a File entry, its Stream Extension and its File Name entries), checked against their
//! checksum. Dates as Linux's exfat gives them: with their hundredths, and to UTC by the offset
//! they carry, or as they are without one (no `time_offset`, `sys_tz` 0). Pure logic over `Disk`.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::disk::{Device, Disk, err};
use crate::names;
use crate::volume::{Entry, Place, days_from_civil};

const ENTRY_FILE: u8 = 0x85;
const ENTRY_STREAM: u8 = 0xc0;
const ENTRY_NAME: u8 = 0xc1;
const ENTRY_LABEL: u8 = 0x83;
const ENTRY_UPCASE: u8 = 0x82;
const ATTR_READ_ONLY: u16 = 0x01;
const ATTR_DIRECTORY: u16 = 0x10;
const FLAG_NO_FAT_CHAIN: u8 = 0x02;
const END: u32 = 0xffff_fff8;

pub struct Exfat {
    pub cluster_bytes: u64,
    fat_start: u64,
    heap_start: u64,
    clusters: u32,
    pub root: u32,
    pub serial: u32,
    pub label: String,
    /// The up-case table, expanded: upcase[u] for each UTF-16 unit it says.
    upcase: Vec<u16>,
}

pub fn is_exfat(b: &[u8]) -> bool {
    &b[3..11] == b"EXFAT   " && b[510] == 0x55 && b[511] == 0xaa
}

fn u16_of(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_of(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_of(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// An exFAT timestamp, its 10-millisecond increment and its UTC offset, as (seconds since 1970 in
/// UTC, nanoseconds), as Linux's exfat_get_entry_time and exfat_adjust_tz.
pub fn unix_of(stamp: u32, centis: u8, offset: u8) -> (i64, u32) {
    let date = (stamp >> 16) as u16;
    let time = stamp as u16;
    let year = 1980 + (date >> 9) as i64;
    let month = ((date >> 5) & 15).clamp(1, 12) as i64;
    let day = (date & 31).max(1) as i64;
    let mut secs = days_from_civil(year, month, day) * 86400
        + (time >> 11) as i64 * 3600
        + ((time >> 5) & 63) as i64 * 60
        + (time & 31) as i64 * 2
        + (centis / 100) as i64;
    let ns = (centis % 100) as u32 * 10_000_000;
    if offset & 0x80 != 0 {
        let off = offset & 0x7f;
        if off <= 0x3f {
            secs -= off as i64 * 15 * 60;
        } else {
            secs += (0x80 - off as i64) * 15 * 60;
        }
    }
    (secs, ns)
}

impl Exfat {
    pub fn mount<D: Device>(d: &mut Disk<D>, b: &[u8]) -> Result<Exfat, i64> {
        let bps_shift = b[108] as u32;
        let spc_shift = b[109] as u32;
        if !(9..=12).contains(&bps_shift) || bps_shift + spc_shift > 25 {
            return Err(err::INVALID);
        }
        let bps = 1u64 << bps_shift;
        let mut fs = Exfat {
            cluster_bytes: bps << spc_shift,
            fat_start: u32_of(b, 80) as u64 * bps,
            heap_start: u32_of(b, 88) as u64 * bps,
            clusters: u32_of(b, 92),
            root: u32_of(b, 96),
            serial: u32_of(b, 100),
            label: String::new(),
            upcase: Vec::new(),
        };
        let length = u64_of(b, 72) * bps;
        d.size = d.size.min(length.div_ceil(512));
        if !fs.valid(fs.root) {
            return Err(err::INVALID);
        }
        // The root: its label and its up-case table.
        let root = fs.root_entry();
        let bytes = fs.folder_bytes(d, &root)?;
        let mut table = None;
        for e in bytes.chunks_exact(32) {
            match e[0] {
                0 => break,
                ENTRY_LABEL => {
                    let n = (e[1] as usize).min(11);
                    let units: Vec<u16> = (0..n).map(|i| u16_of(e, 2 + i * 2)).collect();
                    fs.label = names::string_of(&units);
                }
                ENTRY_UPCASE => table = Some((u32_of(e, 20), u64_of(e, 24))),
                _ => {}
            }
        }
        if let Some((first, length)) = table.filter(|t| t.1 <= 1 << 20) {
            let mut raw = vec![0u8; length as usize];
            fs.read_clusters(d, first, false, 0, &mut raw)?;
            fs.upcase = expand(&raw);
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

    pub fn offset(&self, c: u32) -> u64 {
        self.heap_start + (c as u64 - 2) * self.cluster_bytes
    }

    fn next_of<D: Device>(&self, d: &mut Disk<D>, c: u32) -> Result<u32, i64> {
        if !self.valid(c) {
            return Err(err::IO);
        }
        d.u32_at(self.fat_start + c as u64 * 4)
    }

    /// The clusters from `first` that hold `bytes` bytes: one run if `contiguous`, else the FAT's
    /// chain (all of it, when `bytes` is 0: a folder of the FAT).
    pub fn runs<D: Device>(
        &self,
        d: &mut Disk<D>,
        first: u32,
        contiguous: bool,
        bytes: u64,
    ) -> Result<Vec<(u32, u32)>, i64> {
        if first == 0 {
            return Ok(Vec::new());
        }
        if contiguous {
            let n = bytes.div_ceil(self.cluster_bytes) as u32;
            if !self.valid(first) || (n > 0 && !self.valid(first + n - 1)) {
                return Err(err::IO);
            }
            return Ok(if n == 0 { Vec::new() } else { vec![(first, n)] });
        }
        let mut chain = Vec::new();
        let mut c = first;
        let most = if bytes == 0 { self.clusters as u64 } else { bytes.div_ceil(self.cluster_bytes) };
        while c >= 2 && c < END {
            if !self.valid(c) || chain.len() as u64 > self.clusters as u64 {
                return Err(err::IO);
            }
            chain.push(c);
            if chain.len() as u64 >= most {
                break;
            }
            c = self.next_of(d, c)?;
        }
        Ok(crate::fat32::runs_of(&chain))
    }

    /// Bytes of a chain from `position`, through the cache (metadata: folders, the up-case table).
    fn read_clusters<D: Device>(
        &self,
        d: &mut Disk<D>,
        first: u32,
        contiguous: bool,
        position: u64,
        out: &mut [u8],
    ) -> Result<(), i64> {
        let runs = self.runs(d, first, contiguous, position + out.len() as u64)?;
        let mut skip = position;
        let mut done = 0;
        for (c, n) in runs {
            let run = n as u64 * self.cluster_bytes;
            if skip >= run {
                skip -= run;
                continue;
            }
            let take = ((run - skip) as usize).min(out.len() - done);
            d.get(self.offset(c) + skip, &mut out[done..done + take])?;
            done += take;
            skip = 0;
            if done == out.len() {
                return Ok(());
            }
        }
        if done < out.len() { Err(err::IO) } else { Ok(()) }
    }

    /// A folder's bytes: its whole chain for the root, else its DataLength.
    fn folder_bytes<D: Device>(&self, d: &mut Disk<D>, dir: &Entry) -> Result<Vec<u8>, i64> {
        let length = if dir.at.is_none() {
            self.runs(d, dir.first, false, 0)?.iter().map(|r| r.1 as u64).sum::<u64>() * self.cluster_bytes
        } else {
            dir.size
        };
        if length > 256 << 20 {
            return Err(err::IO);
        }
        let mut bytes = vec![0u8; length as usize];
        self.read_clusters(d, dir.first, dir.contiguous, 0, &mut bytes)?;
        Ok(bytes)
    }

    /// The root's size, as Linux gives it: its clusters.
    pub fn root_size<D: Device>(&self, d: &mut Disk<D>) -> Result<u64, i64> {
        Ok(self.runs(d, self.root, false, 0)?.iter().map(|r| r.1 as u64).sum::<u64>() * self.cluster_bytes)
    }

    /// The files and folders of a folder: each good entry set (a File entry, its Stream Extension,
    /// and its names, with the set's checksum right).
    pub fn list<D: Device>(&self, d: &mut Disk<D>, dir: &Entry) -> Result<Vec<Entry>, i64> {
        let bytes = self.folder_bytes(d, dir)?;
        let count = bytes.len() / 32;
        let entry = |i: usize| &bytes[i * 32..i * 32 + 32];
        let mut out = Vec::new();
        let mut i = 0;
        while i < count {
            let e = entry(i);
            if e[0] == 0 {
                break;
            }
            if e[0] != ENTRY_FILE {
                i += 1;
                continue;
            }
            let secondary = e[1] as usize;
            if secondary < 2 || i + secondary >= count {
                i += 1;
                continue;
            }
            // The set's checksum: every byte of it but the checksum's own two.
            let mut sum: u16 = 0;
            for k in 0..=secondary {
                for (j, &b) in entry(i + k).iter().enumerate() {
                    if k == 0 && (j == 2 || j == 3) {
                        continue;
                    }
                    sum = sum.rotate_right(1).wrapping_add(b as u16);
                }
            }
            let stream = entry(i + 1);
            if sum != u16_of(e, 2) || stream[0] != ENTRY_STREAM {
                i += 1;
                continue;
            }
            let length = stream[3] as usize;
            let mut units = Vec::with_capacity(length);
            for k in 2..=secondary {
                let n = entry(i + k);
                if n[0] != ENTRY_NAME {
                    break;
                }
                for j in 0..15 {
                    if units.len() < length {
                        units.push(u16_of(n, 2 + j * 2));
                    }
                }
            }
            let attr = u16_of(e, 4);
            let (mtime, mtime_ns) = unix_of(u32_of(e, 12), e[21], e[23]);
            let folder = attr & ATTR_DIRECTORY != 0;
            out.push(Entry {
                name: names::string_of(&units),
                at: Some(Place { dir: dir.first, start: i as u32, end: (i + secondary) as u32 }),
                first: u32_of(stream, 20),
                size: u64_of(stream, 24),
                valid: u64_of(stream, 8),
                contiguous: stream[1] & FLAG_NO_FAT_CHAIN != 0,
                folder,
                read_only: attr & ATTR_READ_ONLY != 0,
                mtime,
                mtime_ns,
                unix: None,
            });
            i += secondary + 1;
        }
        Ok(out)
    }

    /// A UTF-16 unit in upper case, by the volume's up-case table.
    fn up(&self, u: u16) -> u16 {
        self.upcase.get(u as usize).copied().unwrap_or(u)
    }

    /// Whether two names are the same on this volume.
    pub fn same(&self, a: &str, b: &str) -> bool {
        if self.upcase.is_empty() {
            return names::same(a, b);
        }
        a.encode_utf16().map(|u| self.up(u)).eq(b.encode_utf16().map(|u| self.up(u)))
    }
}

/// The up-case table as the volume keeps it, expanded: a run of identity mappings is 0xFFFF and
/// its length (exFAT spec, 7.2.5.1).
pub fn expand(raw: &[u8]) -> Vec<u16> {
    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let mut out: Vec<u16> = Vec::with_capacity(65536);
    let mut i = 0;
    while i < units.len() && out.len() < 65536 {
        if units[i] == 0xffff && i + 1 < units.len() {
            let n = units[i + 1] as usize;
            for _ in 0..n {
                if out.len() >= 65536 {
                    break;
                }
                let u = out.len() as u16;
                out.push(u);
            }
            i += 2;
        } else {
            out.push(units[i]);
            i += 1;
        }
    }
    out
}
