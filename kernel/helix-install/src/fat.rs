//! The boot partition (docs/ampliacion.md, I1): FAT32, from Microsoft's specification ("FAT: General
//! Overview of On-Disk Format", version 1.03), with Hélix's own code.
//!
//! - 512-byte sectors and one sector a cluster; 32 reserved sectors; two FATs, each the size the
//!   specification's sum gives (section 3.5); the root folder at cluster 2; FSInfo in sector 1, and
//!   copies of the boot sector and of FSInfo in sectors 6 and 7.
//! - Each file and each folder in clusters one after another. Names in 8.3, upper case; a name that
//!   is not one also has its long name (VFAT entries of 13 UTF-16 units, each with the sum of its
//!   short name), whose short one is made as the specification says (the basis name and "~N").
//! - Fixed dates (helixfs's, 2026-11-02). No label ("NO NAME"), a serial number given.
//!
//! What it makes is a list of (byte offset in the partition, bytes) to write: the reserved
//! sectors, both FATs, and the clusters in use. The free clusters are not written: the FAT says
//! they are free.

use crate::Fail;

pub const SECTOR: usize = 512;
pub const RESERVED: u32 = 32;
pub const FATS: u32 = 2;
/// The least clusters of a FAT32 volume, and past the most it may have.
pub const FAT32_LEAST: u32 = 65_525;
const FAT32_PAST: u32 = 0x0FFF_FFF5;
/// A FAT entry that ends a chain, and the first two (the media in the low byte).
pub const END: u32 = 0x0FFF_FFFF;
const MEDIA: u8 = 0xF8;
const ENTRY: usize = 32;
const DIRECTORY: u8 = 0x10;
const ARCHIVE: u8 = 0x20;
const LONG_NAME: u8 = 0x0F;
/// 2026-11-02 00:00:00, as FAT keeps dates (years since 1980, month, day) and times.
pub const DATE: u16 = ((2026 - 1980) << 9) | (11 << 5) | 2;
pub const TIME: u16 = 0;

/// What a volume is, once made: its regions to write, and its numbers.
pub struct Volume {
    pub regions: Vec<(u64, Vec<u8>)>,
    pub fat_sectors: u32,
    pub clusters: u32,
    pub used: u32,
    /// Hito N19: where each file starts, in sectors from the start of the volume (its clusters one
    /// after another), by the path it was given: a slot's kernel is written there in place.
    pub files: Vec<(String, u64)>,
}

/// A folder of the tree: its entries, in the order given.
#[derive(Default)]
struct Folder<'a> {
    entries: Vec<(String, Node<'a>)>,
    /// Its first cluster, once allocated.
    cluster: u32,
}

enum Node<'a> {
    Folder(Folder<'a>),
    File(&'a [u8], u32),
}

/// The sectors of FAT each of FATS copies needs, as section 3.5 of the specification says for
/// FAT32 (one sector a cluster, no root entries).
pub fn fat_sectors(sectors: u32) -> u32 {
    let tmp1 = sectors - RESERVED;
    let tmp2 = (256 + FATS) / 2;
    tmp1.div_ceil(tmp2)
}

/// Whether `name` is a short name as it is: 1 to 8 characters, maybe a period and 1 to 3 more,
/// all upper case and of those a short name may have.
fn is_short(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || "!#$%&'()-@^_`{}~".contains(c);
    let (base, ext) = match name.rsplit_once('.') {
        Some((b, e)) => (b, Some(e)),
        None => (name, None),
    };
    (1..=8).contains(&base.len())
        && base.chars().all(allowed)
        && ext.is_none_or(|e| (1..=3).contains(&e.len()) && e.chars().all(allowed))
}

/// The 11 bytes of a short name that is one as it is.
fn short_of(name: &str) -> [u8; 11] {
    let mut out = [b' '; 11];
    let (base, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    out[..base.len()].copy_from_slice(base.as_bytes());
    out[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
    out
}

/// The short name of a long one (the specification's basis name, and the first "~N" not taken in
/// its folder): upper case, what a short name may not have as "_", no spaces or leading periods;
/// up to 8 characters before the first period, up to 3 after the last.
fn short_for(name: &str, taken: &[[u8; 11]]) -> [u8; 11] {
    let clean = |c: char| {
        let c = c.to_ascii_uppercase();
        if c.is_ascii_uppercase() || c.is_ascii_digit() || "!#$%&'()-@^_`{}~".contains(c) { c as u8 } else { b'_' }
    };
    let trimmed: String = name.chars().filter(|&c| c != ' ').collect();
    let trimmed = trimmed.trim_start_matches('.');
    let base: Vec<u8> = trimmed.chars().take_while(|&c| c != '.').take(8).map(clean).collect();
    let ext: Vec<u8> = match trimmed.rsplit_once('.') {
        Some((_, e)) => e.chars().take(3).map(clean).collect(),
        None => Vec::new(),
    };
    for n in 1u32.. {
        let tail = format!("~{n}");
        let keep = base.len().min(8 - tail.len());
        let mut out = [b' '; 11];
        out[..keep].copy_from_slice(&base[..keep]);
        out[keep..keep + tail.len()].copy_from_slice(tail.as_bytes());
        out[8..8 + ext.len()].copy_from_slice(&ext);
        if !taken.contains(&out) {
            return out;
        }
    }
    unreachable!()
}

/// The sum a long name's entries carry of their short name (the specification's ChkSum).
pub fn checksum(short: &[u8; 11]) -> u8 {
    short.iter().fold(0u8, |sum, &b| (if sum & 1 != 0 { 0x80u8 } else { 0 }).wrapping_add(sum >> 1).wrapping_add(b))
}

/// The long name entries of `name` (before its short entry, the last part first).
fn long_entries(name: &str, short: &[u8; 11]) -> Vec<[u8; ENTRY]> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let count = units.len().div_ceil(13);
    let sum = checksum(short);
    let mut out = Vec::new();
    for k in (1..=count).rev() {
        let mut e = [0u8; ENTRY];
        e[0] = k as u8 | if k == count { 0x40 } else { 0 };
        e[11] = LONG_NAME;
        e[13] = sum;
        // 13 units: 5 at 1, 6 at 14, 2 at 28; after the name, one 0x0000 and then 0xFFFF.
        let places = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        for (i, &at) in places.iter().enumerate() {
            let n = (k - 1) * 13 + i;
            let unit = match n.cmp(&units.len()) {
                core::cmp::Ordering::Less => units[n],
                core::cmp::Ordering::Equal => 0x0000,
                core::cmp::Ordering::Greater => 0xFFFF,
            };
            e[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
        out.push(e);
    }
    out
}

/// A short entry: name, attributes, first cluster, size.
fn short_entry(short: &[u8; 11], attributes: u8, cluster: u32, size: u32) -> [u8; ENTRY] {
    let mut e = [0u8; ENTRY];
    e[..11].copy_from_slice(short);
    e[11] = attributes;
    e[14..16].copy_from_slice(&TIME.to_le_bytes());
    e[16..18].copy_from_slice(&DATE.to_le_bytes());
    e[18..20].copy_from_slice(&DATE.to_le_bytes());
    e[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
    e[22..24].copy_from_slice(&TIME.to_le_bytes());
    e[24..26].copy_from_slice(&DATE.to_le_bytes());
    e[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
    e[28..32].copy_from_slice(&size.to_le_bytes());
    e
}

/// How many entries `name` takes in its folder.
fn entries_of(name: &str) -> usize {
    if is_short(name) { 1 } else { 1 + name.encode_utf16().count().div_ceil(13) }
}

impl<'a> Folder<'a> {
    fn put(&mut self, path: &[&str], data: &'a [u8]) -> Result<(), Fail> {
        let (name, rest) = path.split_first().ok_or("an empty path")?;
        if name.is_empty() || name.len() > 255 || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) {
            return Err(format!("{name:?}: not a name FAT can keep"));
        }
        let at = self.entries.iter().position(|(n, _)| n.eq_ignore_ascii_case(name));
        if rest.is_empty() {
            if at.is_some() {
                return Err(format!("{name}: twice"));
            }
            self.entries.push((name.to_string(), Node::File(data, 0)));
            return Ok(());
        }
        let i = match at {
            Some(i) => i,
            None => {
                self.entries.push((name.to_string(), Node::Folder(Folder::default())));
                self.entries.len() - 1
            }
        };
        match &mut self.entries[i].1 {
            Node::Folder(f) => f.put(rest, data),
            Node::File(..) => Err(format!("{name}: a file in the way")),
        }
    }

    /// Its size in bytes: "." and ".." (but in the root) and its entries, in whole clusters.
    fn bytes(&self, root: bool) -> usize {
        let n = if root { 0 } else { 2 } + self.entries.iter().map(|(name, _)| entries_of(name)).sum::<usize>();
        (n * ENTRY).div_ceil(SECTOR).max(1) * SECTOR
    }
}

/// Gives every folder and file of `folder` its clusters, one after another from `next`.
fn allocate(folder: &mut Folder, root: bool, next: &mut u32, chains: &mut Vec<(u32, u32)>) {
    let clusters = (folder.bytes(root) / SECTOR) as u32;
    folder.cluster = *next;
    chains.push((*next, clusters));
    *next += clusters;
    for (_, node) in folder.entries.iter_mut() {
        if let Node::Folder(f) = node {
            allocate(f, false, next, chains);
        }
    }
    for (_, node) in folder.entries.iter_mut() {
        if let Node::File(data, cluster) = node
            && !data.is_empty()
        {
            let clusters = data.len().div_ceil(SECTOR) as u32;
            *cluster = *next;
            chains.push((*next, clusters));
            *next += clusters;
        }
    }
}

/// Where each file under `folder` starts: (its path from `prefix`, its first cluster).
fn positions(folder: &Folder, prefix: &str, out: &mut Vec<(String, u32)>) {
    for (name, node) in &folder.entries {
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        match node {
            Node::Folder(f) => positions(f, &path, out),
            Node::File(data, cluster) if !data.is_empty() => out.push((path, *cluster)),
            Node::File(..) => {}
        }
    }
}

/// The content of `folder` (its first cluster `cluster`, its parent's `parent`: 0 for the root),
/// and of all below it, as regions of the data area: (cluster, bytes).
fn contents(folder: &Folder, root: bool, parent: u32, out: &mut Vec<(u32, Vec<u8>)>) {
    let mut bytes = Vec::with_capacity(folder.bytes(root));
    if !root {
        bytes.extend_from_slice(&short_entry(b".          ", DIRECTORY, folder.cluster, 0));
        bytes.extend_from_slice(&short_entry(b"..         ", DIRECTORY, parent, 0));
    }
    let mut taken: Vec<[u8; 11]> = Vec::new();
    for (name, node) in &folder.entries {
        let (attributes, cluster, size) = match node {
            Node::Folder(f) => (DIRECTORY, f.cluster, 0),
            Node::File(data, cluster) => (ARCHIVE, *cluster, data.len() as u32),
        };
        if is_short(name) {
            let short = short_of(name);
            taken.push(short);
            bytes.extend_from_slice(&short_entry(&short, attributes, cluster, size));
        } else {
            let short = short_for(name, &taken);
            taken.push(short);
            for e in long_entries(name, &short) {
                bytes.extend_from_slice(&e);
            }
            bytes.extend_from_slice(&short_entry(&short, attributes, cluster, size));
        }
    }
    bytes.resize(folder.bytes(root), 0);
    out.push((folder.cluster, bytes));
    // ".." of a folder in the root is cluster 0.
    let me = if root { 0 } else { folder.cluster };
    for (_, node) in &folder.entries {
        match node {
            Node::Folder(f) => contents(f, false, me, out),
            Node::File(data, cluster) if !data.is_empty() => {
                let mut padded = data.to_vec();
                padded.resize(data.len().div_ceil(SECTOR) * SECTOR, 0);
                out.push((*cluster, padded));
            }
            Node::File(..) => {}
        }
    }
}

/// A FAT32 volume of `sectors` sectors, `hidden` sectors from the start of its disk, with serial
/// number `serial`, holding `files` (each "FOLDER/FOLDER/NAME" and its bytes).
pub fn build(sectors: u32, hidden: u32, serial: u32, files: &[(&str, &[u8])]) -> Result<Volume, Fail> {
    if sectors <= RESERVED {
        return Err("a FAT volume of no sectors".to_string());
    }
    let fat = fat_sectors(sectors);
    let first_data = RESERVED + FATS * fat;
    let clusters = sectors.checked_sub(first_data).ok_or("no room for the FATs")?;
    if !(FAT32_LEAST..FAT32_PAST).contains(&clusters) {
        return Err(format!("{clusters} clusters: not a FAT32 volume"));
    }
    if (clusters as u64 + 2) * 4 > fat as u64 * SECTOR as u64 {
        return Err("the FAT does not hold every cluster".to_string());
    }
    let mut root = Folder::default();
    for (path, data) in files {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        root.put(&parts, data)?;
    }
    let mut next = 2u32;
    let mut chains = Vec::new();
    allocate(&mut root, true, &mut next, &mut chains);
    let used = next - 2;
    if used > clusters {
        return Err(format!("the files need {used} clusters, and the volume has {clusters}"));
    }
    // The FAT: the media and the end mark, then each chain, its clusters one after another.
    let mut table = vec![0u8; fat as usize * SECTOR];
    let mut put = |cluster: u32, value: u32| {
        let at = cluster as usize * 4;
        table[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    put(0, 0x0FFF_FF00 | MEDIA as u32);
    put(1, END);
    for &(first, count) in &chains {
        for c in first..first + count {
            put(c, if c + 1 == first + count { END } else { c + 1 });
        }
    }
    // The boot sector (section 3.1 and 3.3).
    let mut boot = [0u8; SECTOR];
    boot[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    boot[3..11].copy_from_slice(b"HELIXOS ");
    boot[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
    boot[13] = 1;
    boot[14..16].copy_from_slice(&(RESERVED as u16).to_le_bytes());
    boot[16] = FATS as u8;
    boot[21] = MEDIA;
    boot[24..26].copy_from_slice(&63u16.to_le_bytes());
    boot[26..28].copy_from_slice(&255u16.to_le_bytes());
    boot[28..32].copy_from_slice(&hidden.to_le_bytes());
    boot[32..36].copy_from_slice(&sectors.to_le_bytes());
    boot[36..40].copy_from_slice(&fat.to_le_bytes());
    boot[44..48].copy_from_slice(&2u32.to_le_bytes());
    boot[48..50].copy_from_slice(&1u16.to_le_bytes());
    boot[50..52].copy_from_slice(&6u16.to_le_bytes());
    boot[64] = 0x80;
    boot[66] = 0x29;
    boot[67..71].copy_from_slice(&serial.to_le_bytes());
    boot[71..82].copy_from_slice(b"NO NAME    ");
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[90..93].copy_from_slice(&[0xF4, 0xEB, 0xFD]); // hlt, and back: nothing boots it from here
    boot[510] = 0x55;
    boot[511] = 0xAA;
    // FSInfo (section 5).
    let mut info = [0u8; SECTOR];
    info[..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    info[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    info[488..492].copy_from_slice(&(clusters - used).to_le_bytes());
    info[492..496].copy_from_slice(&next.to_le_bytes());
    info[508..512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());
    let mut reserved = vec![0u8; RESERVED as usize * SECTOR];
    for (sector, bytes) in [(0, &boot), (1, &info), (6, &boot), (7, &info)] {
        reserved[sector * SECTOR..(sector + 1) * SECTOR].copy_from_slice(bytes);
    }
    let mut regions = vec![(0u64, reserved)];
    for copy in 0..FATS {
        regions.push((((RESERVED + copy * fat) as usize * SECTOR) as u64, table.clone()));
    }
    let mut data = Vec::new();
    contents(&root, true, 0, &mut data);
    for (cluster, bytes) in data {
        regions.push(((first_data + cluster - 2) as u64 * SECTOR as u64, bytes));
    }
    let mut clusters_of = Vec::new();
    positions(&root, "", &mut clusters_of);
    let files = clusters_of.into_iter().map(|(path, cluster)| (path, (first_data + cluster - 2) as u64)).collect();
    Ok(Volume { regions, fat_sectors: fat, clusters, used, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names() {
        assert!(is_short("EFI") && is_short("BOOTX64.EFI") && is_short("PROGRAMS"));
        assert!(!is_short("system.boot") && !is_short("BOOT.BOOT") && !is_short("busybox") && !is_short("a.b.c"));
        assert_eq!(&short_of("BOOTX64.EFI"), b"BOOTX64 EFI");
        assert_eq!(&short_for("system.boot", &[]), b"SYSTEM~1BOO");
        assert_eq!(&short_for("system.boot", &[*b"SYSTEM~1BOO"]), b"SYSTEM~2BOO");
        assert_eq!(&short_for("disk.manifest", &[]), b"DISK~1  MAN");
    }

    /// The specification's sum, worked by hand for "SYSTEM~1BOO" on 2026-11-14 (and the same as the
    /// long entries' of mtools for that name, as the host check finds).
    #[test]
    fn sum() {
        let mut s = 0u8;
        for &b in b"SYSTEM~1BOO" {
            s = (s >> 1) + ((s & 1) << 7);
            s = s.wrapping_add(b);
        }
        assert_eq!(checksum(b"SYSTEM~1BOO"), s);
    }

    #[test]
    fn long_name_entries() {
        let short = short_for("system.boot", &[]);
        let e = long_entries("system.boot", &short);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0][0], 0x41);
        assert_eq!(e[0][11], LONG_NAME);
        assert_eq!(&e[0][1..3], &[b's', 0]);
        // 11 units, then 0x0000, then 0xFFFF.
        assert_eq!(&e[0][28..30], &[0, 0]);
        assert_eq!(&e[0][30..32], &[0xFF, 0xFF]);
    }

    #[test]
    fn an_esp() {
        let loader = vec![0x4d; 2_675_200];
        let v = build(
            204_800,
            2048,
            0x1234_5678,
            &[("EFI/BOOT/BOOTX64.EFI", &loader), ("HELIX/PROGRAMS/system.boot", b"x\n")],
        )
        .unwrap();
        assert_eq!(v.fat_sectors, 1588);
        assert!(v.clusters >= FAT32_LEAST);
        // The root, EFI, BOOT, HELIX, PROGRAMS (a cluster each), the loader and system.boot.
        assert_eq!(v.used, 5 + 2_675_200usize.div_ceil(512) as u32 + 1);
        let boot = &v.regions[0].1;
        assert_eq!(&boot[510..512], &[0x55, 0xAA]);
        assert_eq!(&boot[..SECTOR], &boot[6 * SECTOR..7 * SECTOR]);
    }
}
