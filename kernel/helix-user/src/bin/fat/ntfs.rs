//! E3 (docs/ampliacion.md): an NTFS volume, read only, for the `fat` server (volume.rs serves it
//! as it serves FAT32, exFAT and ext4). From the format as Windows writes it and as ntfs-3g and
//! Linux's ntfs3 read it:
//! - the boot sector, and the MFT, wherever its own $DATA says it is (in pieces, too, with an
//!   attribute list);
//! - each file record with its update sequence (fixups);
//! - attributes resident or not, their run lists (holes too), and attribute lists, which spread a
//!   file's attributes over several records (a very fragmented file);
//! - $STANDARD_INFORMATION (dates, the read-only attribute), $FILE_NAME and the unnamed $DATA:
//!   resident, in clusters, sparse, past its initialized size (zeros), or compressed (LZNT1, in
//!   units of 16 clusters);
//! - folders as their $I30 index: its root and its INDX blocks, a B-tree walked in order.
//!
//! What it does not show: the metafiles (records below 16: $MFT, $Volume, $Extend...), DOS names
//! (a file with a long and a short name is listed once), reparse points that are links (symbolic
//! links and junctions), and Interix's special files, as ntfs-3g reads them (a file with the system
//! attribute that is empty, a FIFO, or begins with `IntxLNK\1`, a symbolic link, or
//! `IntxCHR`/`IntxBLK`, a device): libntfs-3g makes its symbolic links so. What it lists and cannot read: encrypted files (EFS) and
//! files whose data is somewhere else (Windows' compact files, cloud placeholders): EIO.
//!
//! Names are compared as they are (ntfs-3g and ntfs3 by default): case counts. Pure logic.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::disk::{Device, Disk, SECTOR, err};
use crate::volume::{Entry, Place};

/// Attribute types.
const STANDARD_INFORMATION: u32 = 0x10;
const ATTRIBUTE_LIST: u32 = 0x20;
const FILE_NAME: u32 = 0x30;
const VOLUME_NAME: u32 = 0x60;
const DATA: u32 = 0x80;
const INDEX_ROOT: u32 = 0x90;
const INDEX_ALLOCATION: u32 = 0xa0;
const REPARSE_POINT: u32 = 0xc0;
const END: u32 = 0xffff_ffff;
/// The root folder's record, and the first one that is not a metafile.
const ROOT: u64 = 5;
const FIRST_USER: u64 = 16;
/// File attributes ($STANDARD_INFORMATION's).
const READ_ONLY: u32 = 0x1;
const SYSTEM: u32 = 0x4;
const REPARSE: u32 = 0x400;
/// An attribute's flags.
const COMPRESSED: u16 = 0x1;
const ENCRYPTED: u16 = 0x4000;
/// Reparse tags that are links: not shown, as ext4's (E2).
const TAG_SYMLINK: u32 = 0xa000_000c;
const TAG_MOUNT_POINT: u32 = 0xa000_0003;
/// The index entries' flags.
const HAS_SUBNODE: u32 = 1;
const LAST: u32 = 2;
/// Windows' time (100 ns since 1601) at 1970.
const EPOCH_1601: i64 = 116_444_736_000_000_000;
/// LZNT1's chunk, and the most a compression unit may be.
const CHUNK: usize = 4096;
const MAX_UNIT: u64 = 1 << 20;

/// Whether a boot sector is NTFS's.
pub fn is_ntfs(boot: &[u8]) -> bool {
    boot.len() >= SECTOR && &boot[3..11] == b"NTFS    " && boot[510] == 0x55 && boot[511] == 0xaa
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// A piece of a run list: `len` clusters from `vcn` of the stream, at cluster `lcn` of the volume
/// (None: a hole, zeros).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub vcn: u64,
    pub lcn: Option<u64>,
    pub len: u64,
}

/// A run list, from `vcn` on: each piece a header (the length's bytes, low nibble; the offset's,
/// high), its length, and its offset from the last piece's cluster (signed; none for a hole).
pub fn run_list(b: &[u8], vcn: u64) -> Result<Vec<Run>, i64> {
    let (mut out, mut vcn, mut lcn, mut i) = (Vec::new(), vcn, 0i64, 0);
    while i < b.len() && b[i] != 0 {
        let (ls, os) = ((b[i] & 0xf) as usize, (b[i] >> 4) as usize);
        i += 1;
        if ls == 0 || ls > 8 || os > 8 || i + ls + os > b.len() {
            return Err(err::IO);
        }
        let mut len = 0u64;
        for k in (0..ls).rev() {
            len = len << 8 | b[i + k] as u64;
        }
        let at = if os == 0 {
            None
        } else {
            let mut delta = (b[i + ls + os - 1] as i8) as i64;
            for k in (0..os - 1).rev() {
                delta = delta << 8 | b[i + ls + k] as i64;
            }
            lcn = lcn.checked_add(delta).filter(|&l| l >= 0).ok_or(err::IO)?;
            Some(lcn as u64)
        };
        if len == 0 {
            return Err(err::IO);
        }
        out.push(Run { vcn, lcn: at, len });
        vcn = vcn.checked_add(len).ok_or(err::IO)?;
        i += ls + os;
    }
    Ok(out)
}

/// A record's update sequence put back: the last two bytes of each 512 are the sequence number on
/// the disk, and what they were is in the array (`usa_at`, `usa_count`). EIO if one does not match
/// (a record written halfway).
pub fn fixup(rec: &mut [u8]) -> Result<(), i64> {
    let (at, count) = (u16_at(rec, 4) as usize, u16_at(rec, 6) as usize);
    if count == 0 || at + 2 * count > rec.len() || (count - 1) * SECTOR > rec.len() {
        return Err(err::IO);
    }
    let usn = [rec[at], rec[at + 1]];
    for i in 1..count {
        let end = i * SECTOR - 2;
        if rec[end..end + 2] != usn {
            return Err(err::IO);
        }
        rec[end] = rec[at + 2 * i];
        rec[end + 1] = rec[at + 2 * i + 1];
    }
    Ok(())
}

/// A Windows time as Unix's: (seconds, nanoseconds).
pub fn unix_of(filetime: u64) -> (i64, u32) {
    let t = filetime as i64 - EPOCH_1601;
    (t.div_euclid(10_000_000), (t.rem_euclid(10_000_000) * 100) as u32)
}

/// LZNT1 (the compression of NTFS): each chunk a header (its size less 3, low 12 bits; bit 15 if
/// compressed), then 4 KiB as they are, or groups of a flag byte and eight literals or
/// back-references, whose split between length and distance depends on how far into the chunk
/// they are. A chunk that makes less than 4 KiB is followed by zeros, as Windows reads it.
pub fn lznt1(src: &[u8], out: &mut Vec<u8>, most: usize) -> Result<(), i64> {
    let mut i = 0;
    while i + 2 <= src.len() && out.len() < most {
        let header = u16_at(src, i);
        if header == 0 {
            break;
        }
        let end = i + 3 + (header & 0xfff) as usize;
        if end > src.len() {
            return Err(err::IO);
        }
        let data = &src[i + 2..end];
        let start = out.len();
        if header & 0x8000 == 0 {
            out.extend_from_slice(data);
        } else {
            let mut p = 0;
            while p < data.len() {
                let flags = data[p];
                p += 1;
                for bit in 0..8 {
                    if p >= data.len() {
                        break;
                    }
                    if flags & (1 << bit) == 0 {
                        out.push(data[p]);
                        p += 1;
                        continue;
                    }
                    if p + 2 > data.len() {
                        return Err(err::IO);
                    }
                    let token = u16_at(data, p) as usize;
                    p += 2;
                    let here = out.len() - start;
                    if here == 0 {
                        return Err(err::IO);
                    }
                    let (mut length_bits, mut n) = (12, here - 1);
                    while n >= 0x10 {
                        length_bits -= 1;
                        n >>= 1;
                    }
                    let length = (token & ((1 << length_bits) - 1)) + 3;
                    let distance = (token >> length_bits) + 1;
                    if distance > here || here + length > CHUNK {
                        return Err(err::IO);
                    }
                    for _ in 0..length {
                        out.push(out[out.len() - distance]);
                    }
                }
            }
        }
        if out.len() - start < CHUNK {
            out.resize(start + CHUNK, 0);
        }
        i = end;
    }
    out.truncate(most);
    Ok(())
}

/// An attribute of a file, read out of its record.
#[derive(Clone, Debug)]
struct Attribute {
    kind: u32,
    name: Vec<u16>,
    flags: u16,
    /// A resident one's value.
    value: Option<Vec<u8>>,
    /// A non-resident one's: its runs, from `lowest` on (an attribute in pieces over several
    /// records has one per piece), and, in the first piece, its sizes and its compression unit.
    runs: Vec<Run>,
    lowest: u64,
    size: u64,
    initialized: u64,
    unit: u8,
}

/// A stream of a file, all its pieces together.
#[derive(Debug)]
struct Stream {
    value: Option<Vec<u8>>,
    runs: Vec<Run>,
    size: u64,
    initialized: u64,
    /// Compressed: its unit, in clusters.
    unit: Option<u64>,
    encrypted: bool,
}

/// What a file's record says of it.
struct Info {
    folder: bool,
    size: u64,
    valid: u64,
    attributes: u32,
    mtime: (i64, u32),
    /// The tag of its reparse point, if it has one.
    tag: Option<u32>,
    /// An Interix special file: a FIFO, a symbolic link or a device.
    interix: bool,
}

pub struct Ntfs {
    pub cluster: u64,
    record: u64,
    /// Where the MFT is: its own $DATA's runs.
    mft: Vec<Run>,
    pub label: String,
    pub serial: u64,
    pub root: Entry,
}

impl Ntfs {
    /// The volume whose boot sector is `boot`.
    pub fn mount<D: Device>(disk: &mut Disk<D>, boot: &[u8]) -> Result<Ntfs, i64> {
        if !is_ntfs(boot) {
            return Err(err::INVALID);
        }
        let sector = u16_at(boot, 0x0b) as u64;
        let per = boot[0x0d];
        let per = if per > 0x80 { 1u64.checked_shl(256 - per as u32).unwrap_or(0) } else { per as u64 };
        let cluster = sector * per;
        if !(256..=4096).contains(&sector) || !cluster.is_power_of_two() || !(512..=2 << 20).contains(&cluster) {
            return Err(err::INVALID);
        }
        let size_of = |v: u8| if (v as i8) > 0 { v as u64 * cluster } else { 1u64 << (-(v as i8)) as u32 };
        let record = size_of(boot[0x40]);
        if !(SECTOR as u64..=65536).contains(&record) || !record.is_power_of_two() {
            return Err(err::INVALID);
        }
        let mft_at = u64_at(boot, 0x30);
        let mut x = Ntfs {
            cluster,
            record,
            mft: vec![Run { vcn: 0, lcn: Some(mft_at), len: record.div_ceil(cluster) }],
            label: String::new(),
            serial: u64_at(boot, 0x48),
            root: Entry {
                name: String::new(),
                at: None,
                first: ROOT as u32,
                size: 0,
                valid: 0,
                contiguous: false,
                folder: true,
                read_only: false,
                mtime: 0,
                mtime_ns: 0,
                unix: None,
            },
        };
        // The MFT's own record says where the MFT is: first its base, then (a large MFT in
        // pieces) the records its attribute list names, found with what is known by then.
        let base = x.attributes_of(disk, 0, &mut Vec::new(), false)?;
        x.mft = Self::stream(&base, DATA).filter(|s| s.value.is_none()).ok_or(err::INVALID)?.runs;
        let all = x.attributes(disk, 0)?;
        x.mft = Self::stream(&all, DATA).filter(|s| s.value.is_none()).ok_or(err::INVALID)?.runs;
        // The label ($Volume's $VOLUME_NAME).
        let volume = x.attributes(disk, 3)?;
        if let Some(name) = volume.iter().find(|a| a.kind == VOLUME_NAME).and_then(|a| a.value.as_ref()) {
            x.label = utf16(units(name));
        }
        x.root = x.entry_of(disk, ROOT, String::new(), false)?.ok_or(err::INVALID)?;
        if !x.root.folder {
            return Err(err::INVALID);
        }
        Ok(x)
    }

    /// Bytes of the volume (through the cache: the MFT's records and the indexes).
    fn meta<D: Device>(disk: &mut Disk<D>, at: u64, out: &mut [u8]) -> Result<(), i64> {
        disk.get(at, out)
    }

    /// Bytes of a non-resident stream from byte `at`, as its runs say: holes and what is past the
    /// runs are zeros. `bulk`: file data, read past the cache.
    fn read_runs<D: Device>(
        &self,
        disk: &mut Disk<D>,
        runs: &[Run],
        at: u64,
        out: &mut [u8],
        bulk: bool,
    ) -> Result<(), i64> {
        let mut done = 0;
        while done < out.len() {
            let pos = at + done as u64;
            let vcn = pos / self.cluster;
            let run = runs.iter().find(|r| (r.vcn..r.vcn + r.len).contains(&vcn));
            let (take, lcn) = match run {
                Some(r) => {
                    let left = (r.vcn + r.len) * self.cluster - pos;
                    ((out.len() - done).min(left as usize), r.lcn)
                }
                None => {
                    // Past the runs, up to the next one: zeros.
                    let next = runs.iter().filter(|r| r.vcn > vcn).map(|r| r.vcn * self.cluster).min();
                    ((out.len() - done).min(next.map_or(usize::MAX, |n| (n - pos) as usize)), None)
                }
            };
            let take = take.min(256 * SECTOR);
            match lcn {
                None => out[done..done + take].fill(0),
                Some(lcn) => {
                    let disk_at = (lcn + (vcn - run.unwrap().vcn)) * self.cluster + pos % self.cluster;
                    if bulk {
                        let first = disk_at / SECTOR as u64;
                        let last = (disk_at + take as u64).div_ceil(SECTOR as u64);
                        let mut buf = vec![0u8; ((last - first) as usize) * SECTOR];
                        disk.read_data(first, &mut buf)?;
                        let from = (disk_at - first * SECTOR as u64) as usize;
                        out[done..done + take].copy_from_slice(&buf[from..from + take]);
                    } else {
                        Self::meta(disk, disk_at, &mut out[done..done + take])?;
                    }
                }
            }
            done += take;
        }
        Ok(())
    }

    /// File record `n`, its update sequence put back. None if it is not in use.
    fn record<D: Device>(&self, disk: &mut Disk<D>, n: u64) -> Result<Option<Vec<u8>>, i64> {
        let mut rec = vec![0u8; self.record as usize];
        let at = n.checked_mul(self.record).ok_or(err::IO)?;
        let mft = self.mft.clone();
        self.read_runs(disk, &mft, at, &mut rec, false)?;
        if &rec[..4] != b"FILE" {
            return if rec.iter().all(|&b| b == 0) { Ok(None) } else { Err(err::IO) };
        }
        fixup(&mut rec)?;
        Ok((u16_at(&rec, 0x16) & 1 != 0).then_some(rec))
    }

    /// The attributes of one record, into `out`; with `list`, the attribute list's records (other
    /// than this one) are named back, to be read too.
    fn attributes_of<D: Device>(
        &self,
        disk: &mut Disk<D>,
        n: u64,
        list: &mut Vec<u64>,
        follow: bool,
    ) -> Result<Vec<Attribute>, i64> {
        let rec = self.record(disk, n)?.ok_or(err::NOT_FOUND)?;
        let mut out = Vec::new();
        let mut at = u16_at(&rec, 0x14) as usize;
        while at + 16 <= rec.len() {
            let kind = u32_at(&rec, at);
            if kind == END {
                break;
            }
            let len = u32_at(&rec, at + 4) as usize;
            if len < 16 || at + len > rec.len() {
                return Err(err::IO);
            }
            let a = &rec[at..at + len];
            let (name_len, name_at) = (a[9] as usize, u16_at(a, 10) as usize);
            if name_at + 2 * name_len > len {
                return Err(err::IO);
            }
            let name = units(&a[name_at..name_at + 2 * name_len]).collect();
            let flags = u16_at(a, 0x0c);
            let attribute = if a[8] == 0 {
                let (vlen, vat) = (u32_at(a, 0x10) as usize, u16_at(a, 0x14) as usize);
                if vat + vlen > len {
                    return Err(err::IO);
                }
                let value = a[vat..vat + vlen].to_vec();
                Attribute {
                    kind,
                    name,
                    flags,
                    value: Some(value),
                    runs: Vec::new(),
                    lowest: 0,
                    size: vlen as u64,
                    initialized: vlen as u64,
                    unit: 0,
                }
            } else {
                if len < 0x40 {
                    return Err(err::IO);
                }
                let lowest = u64_at(a, 0x10);
                let runs_at = u16_at(a, 0x20) as usize;
                let runs = run_list(a.get(runs_at..).ok_or(err::IO)?, lowest)?;
                Attribute {
                    kind,
                    name,
                    flags,
                    value: None,
                    runs,
                    lowest,
                    size: u64_at(a, 0x30),
                    initialized: u64_at(a, 0x38),
                    unit: a[0x22],
                }
            };
            if follow && kind == ATTRIBUTE_LIST {
                let bytes = match &attribute.value {
                    Some(v) => v.clone(),
                    None => {
                        let mut b = vec![0u8; attribute.size.min(1 << 20) as usize];
                        self.read_runs(disk, &attribute.runs, 0, &mut b, false)?;
                        b
                    }
                };
                let mut i = 0;
                while i + 0x1a <= bytes.len() {
                    let entry_len = u16_at(&bytes, i + 4) as usize;
                    if entry_len < 0x1a {
                        return Err(err::IO);
                    }
                    let other = u64_at(&bytes, i + 0x10) & 0xffff_ffff_ffff;
                    if other != n && !list.contains(&other) {
                        list.push(other);
                    }
                    i += entry_len;
                }
            }
            out.push(attribute);
            at += len;
        }
        Ok(out)
    }

    /// Every attribute of file `n`: its record's, and those of the records its attribute list
    /// names.
    fn attributes<D: Device>(&self, disk: &mut Disk<D>, n: u64) -> Result<Vec<Attribute>, i64> {
        let mut others = Vec::new();
        let mut all = self.attributes_of(disk, n, &mut others, true)?;
        for other in others {
            all.extend(self.attributes_of(disk, other, &mut Vec::new(), false)?);
        }
        Ok(all)
    }

    /// The unnamed stream of type `kind` ($DATA), or the $I30 one (an index's), its pieces
    /// together.
    fn stream(all: &[Attribute], kind: u32) -> Option<Stream> {
        let named = matches!(kind, INDEX_ROOT | INDEX_ALLOCATION);
        let mut pieces: Vec<&Attribute> =
            all.iter().filter(|a| a.kind == kind && (a.name.is_empty() != named)).collect();
        pieces.sort_by_key(|a| a.lowest);
        let first = pieces.first()?;
        if let Some(v) = &first.value {
            return Some(Stream {
                value: Some(v.clone()),
                runs: Vec::new(),
                size: v.len() as u64,
                initialized: v.len() as u64,
                unit: None,
                encrypted: first.flags & ENCRYPTED != 0,
            });
        }
        let compressed = first.flags & COMPRESSED != 0 && first.unit != 0;
        Some(Stream {
            value: None,
            runs: pieces.iter().flat_map(|a| a.runs.iter().copied()).collect(),
            size: first.size,
            initialized: first.initialized,
            unit: compressed.then(|| 1u64 << first.unit.min(8)),
            encrypted: first.flags & ENCRYPTED != 0,
        })
    }

    fn info<D: Device>(&self, disk: &mut Disk<D>, n: u64) -> Result<Option<Info>, i64> {
        let Some(rec) = self.record(disk, n)? else { return Ok(None) };
        let folder = u16_at(&rec, 0x16) & 2 != 0;
        // Only base records are files: an extension record names its base.
        if u64_at(&rec, 0x20) & 0xffff_ffff_ffff != 0 {
            return Ok(None);
        }
        let all = self.attributes(disk, n)?;
        let si = all.iter().find(|a| a.kind == STANDARD_INFORMATION).and_then(|a| a.value.as_ref()).ok_or(err::IO)?;
        if si.len() < 0x24 {
            return Err(err::IO);
        }
        let attributes = u32_at(si, 0x20);
        let tag = all
            .iter()
            .find(|a| a.kind == REPARSE_POINT)
            .and_then(|a| a.value.as_ref())
            .filter(|v| v.len() >= 4)
            .map(|v| u32_at(v, 0));
        let (size, valid) = if folder {
            let s = Self::stream(&all, INDEX_ALLOCATION).or_else(|| Self::stream(&all, INDEX_ROOT));
            let size = s.map_or(0, |s| s.size);
            (size, size)
        } else {
            Self::stream(&all, DATA).map_or((0, 0), |s| (s.size, s.initialized.min(s.size)))
        };
        let interix = !folder && attributes & SYSTEM != 0 && {
            let mut head = [0u8; 8];
            if size >= 8 {
                let s = Self::stream(&all, DATA).ok_or(err::IO)?;
                match &s.value {
                    Some(v) => head.copy_from_slice(&v[..8]),
                    None if s.unit.is_none() => self.read_runs(disk, &s.runs, 0, &mut head, false)?,
                    None => {}
                }
            }
            size == 0 || matches!(&head, b"IntxLNK\x01" | b"IntxCHR\0" | b"IntxBLK\0")
        };
        Ok(Some(Info { folder, size, valid, attributes, mtime: unix_of(u64_at(si, 0x08)), tag, interix }))
    }

    /// The entry of file `n`, named `name` (None: what is not shown: not in use, a link).
    fn entry_of<D: Device>(&self, disk: &mut Disk<D>, n: u64, name: String, child: bool) -> Result<Option<Entry>, i64> {
        let Some(i) = self.info(disk, n)? else { return Ok(None) };
        if i.interix || (i.attributes & REPARSE != 0 && matches!(i.tag, Some(TAG_SYMLINK | TAG_MOUNT_POINT))) {
            return Ok(None);
        }
        let n32 = u32::try_from(n).map_err(|_| err::TOO_BIG)?;
        Ok(Some(Entry {
            name,
            at: child.then_some(Place { dir: 0, start: n32, end: n32 }),
            first: n32,
            size: i.size,
            valid: i.valid,
            contiguous: false,
            folder: i.folder,
            read_only: i.attributes & READ_ONLY != 0,
            mtime: i.mtime.0,
            mtime_ns: i.mtime.1,
            unix: None,
        }))
    }

    /// A folder's entries, in its index's order: its $I30 B-tree, the root's entries and the
    /// INDX blocks under them, walked in order.
    pub fn list<D: Device>(&self, disk: &mut Disk<D>, dir: &Entry) -> Result<Vec<Entry>, i64> {
        let all = self.attributes(disk, dir.first as u64)?;
        let root = Self::stream(&all, INDEX_ROOT).and_then(|s| s.value).ok_or(err::IO)?;
        if root.len() < 0x20 {
            return Err(err::IO);
        }
        let block = u32_at(&root, 8) as u64;
        let allocation = Self::stream(&all, INDEX_ALLOCATION);
        // A VCN of the index counts clusters, or 512 bytes when its blocks are smaller than one.
        let vcn_size = if block >= self.cluster { self.cluster } else { SECTOR as u64 };
        let mut found: Vec<(u64, String)> = Vec::new();
        let mut depth = 0;
        self.walk(disk, &root[0x10..], &allocation, block, vcn_size, &mut found, &mut depth)?;
        let mut out = Vec::new();
        for (n, name) in found {
            if n < FIRST_USER {
                continue;
            }
            if let Some(e) = self.entry_of(disk, n, name, true)? {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// The entries of one node of an index (`node`: its header first), and of the nodes under
    /// them, in order, into `found`: (record, name), without DOS names.
    #[allow(clippy::too_many_arguments)]
    fn walk<D: Device>(
        &self,
        disk: &mut Disk<D>,
        node: &[u8],
        allocation: &Option<Stream>,
        block: u64,
        vcn_size: u64,
        found: &mut Vec<(u64, String)>,
        depth: &mut u32,
    ) -> Result<(), i64> {
        *depth += 1;
        if *depth > 32 || node.len() < 16 {
            return Err(err::IO);
        }
        let (first, end) = (u32_at(node, 0) as usize, (u32_at(node, 4) as usize).min(node.len()));
        let mut at = first;
        while at + 16 <= end {
            let len = u16_at(node, at + 8) as usize;
            let key_len = u16_at(node, at + 10) as usize;
            let flags = u32_at(node, at + 12);
            if len < 16 || at + len > end {
                return Err(err::IO);
            }
            if flags & HAS_SUBNODE != 0 {
                let vcn = u64_at(node, at + len - 8);
                let Some(alloc) = allocation else { return Err(err::IO) };
                let mut b = vec![0u8; block as usize];
                self.read_runs(disk, &alloc.runs, vcn * vcn_size, &mut b, false)?;
                if &b[..4] != b"INDX" {
                    return Err(err::IO);
                }
                fixup(&mut b)?;
                self.walk(disk, &b[0x18..], allocation, block, vcn_size, found, depth)?;
            }
            if flags & LAST != 0 {
                break;
            }
            if key_len >= 0x42 {
                let key = &node[at + 16..at + 16 + key_len];
                let (name_len, space) = (key[0x40] as usize, key[0x41]);
                if 0x42 + 2 * name_len <= key.len() && space != 2 {
                    let name = utf16(units(&key[0x42..0x42 + 2 * name_len]));
                    found.push((u64_at(node, at) & 0xffff_ffff_ffff, name));
                }
            }
            at += len;
        }
        *depth -= 1;
        Ok(())
    }

    /// A file's clusters, as runs of (first cluster, clusters): 0 for a hole; none for a resident
    /// one (what the server keeps of an open file, and its blocks).
    pub fn runs<D: Device>(&self, disk: &mut Disk<D>, e: &Entry) -> Result<Vec<(u32, u32)>, i64> {
        if e.folder {
            return Ok(Vec::new());
        }
        let all = self.attributes(disk, e.first as u64)?;
        let Some(s) = Self::stream(&all, DATA) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for r in s.runs {
            let first = match r.lcn {
                Some(l) => u32::try_from(l).map_err(|_| err::TOO_BIG)?,
                None => 0,
            };
            out.push((first, u32::try_from(r.len).map_err(|_| err::TOO_BIG)?));
        }
        Ok(out)
    }

    /// Bytes of file `e` from `pos`: how many, up to its size. Its record is read again each time
    /// (it is in the cache): resident data is in it, and a compressed file is read a unit at a time.
    pub fn read<D: Device>(&self, disk: &mut Disk<D>, e: &Entry, pos: u64, out: &mut [u8]) -> Result<usize, i64> {
        let all = self.attributes(disk, e.first as u64)?;
        let Some(s) = Self::stream(&all, DATA) else { return Ok(0) };
        if pos >= s.size {
            return Ok(0);
        }
        let n = ((s.size - pos) as usize).min(out.len());
        let out = &mut out[..n];
        if s.encrypted {
            return Err(err::IO);
        }
        if let Some(v) = &s.value {
            out.copy_from_slice(&v[pos as usize..pos as usize + n]);
            return Ok(n);
        }
        // Windows' compact files and cloud placeholders: a reparse point and no data here.
        if all.iter().any(|a| a.kind == REPARSE_POINT) && s.runs.iter().all(|r| r.lcn.is_none()) && s.size > 0 {
            return Err(err::IO);
        }
        match s.unit {
            None => {
                let valid = s.initialized.min(s.size);
                let real = if pos < valid { ((valid - pos) as usize).min(n) } else { 0 };
                self.read_runs(disk, &s.runs, pos, &mut out[..real], true)?;
                out[real..].fill(0);
            }
            Some(unit) => self.read_compressed(disk, &s, unit, pos, out)?,
        }
        Ok(n)
    }

    /// A compressed stream, unit by unit (16 clusters, as a rule): a unit with all its clusters is
    /// stored as it is, one with none is zeros, and one with some is LZNT1 in those.
    fn read_compressed<D: Device>(
        &self,
        disk: &mut Disk<D>,
        s: &Stream,
        unit: u64,
        pos: u64,
        out: &mut [u8],
    ) -> Result<(), i64> {
        let bytes = unit * self.cluster;
        if bytes > MAX_UNIT {
            return Err(err::IO);
        }
        let mut done = 0;
        while done < out.len() {
            let at = pos + done as u64;
            let (u, within) = (at / bytes, (at % bytes) as usize);
            let take = (out.len() - done).min(bytes as usize - within);
            let first = u * unit;
            // The unit's clusters: which are there.
            let mut held: Vec<Run> = Vec::new();
            for r in &s.runs {
                let (from, to) = (r.vcn.max(first), (r.vcn + r.len).min(first + unit));
                if from < to {
                    held.push(Run { vcn: from, lcn: r.lcn.map(|l| l + (from - r.vcn)), len: to - from });
                }
            }
            let stored: u64 = held.iter().filter(|r| r.lcn.is_some()).map(|r| r.len).sum();
            if stored == 0 {
                out[done..done + take].fill(0);
            } else if stored == unit {
                self.read_runs(disk, &s.runs, at, &mut out[done..done + take], true)?;
            } else {
                let mut packed = vec![0u8; (stored * self.cluster) as usize];
                let mut k = 0;
                for r in held.iter().filter(|r| r.lcn.is_some()) {
                    let n = (r.len * self.cluster) as usize;
                    self.read_runs(disk, &s.runs, r.vcn * self.cluster, &mut packed[k..k + n], true)?;
                    k += n;
                }
                let mut plain = Vec::with_capacity(bytes as usize);
                lznt1(&packed, &mut plain, bytes as usize)?;
                plain.resize(bytes as usize, 0);
                out[done..done + take].copy_from_slice(&plain[within..within + take]);
            }
            done += take;
        }
        Ok(())
    }
}

/// Little-endian 16-bit units.
fn units(b: &[u8]) -> impl Iterator<Item = u16> + '_ {
    b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c))
}

/// UTF-16 as a String; what is not a character (a lone surrogate) becomes U+FFFD.
fn utf16(units: impl Iterator<Item = u16>) -> String {
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}
