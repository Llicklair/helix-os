//! An installed disk read back with code of its own (docs/ampliacion.md, I1): `helix-install
//! --check`, and the host's check of what the installer wrote. It reads:
//! - the protective MBR, both GPT headers and both copies of the entries, with their CRC32s;
//! - the four partitions, by their types, inside what the table says can be used, apart: the ESP,
//!   the system's two slots (docs/nucleo.md, N19: the first is A) and the data volume;
//! - the slots' state, in the ESP's sector 2, and slot A's kernel where it says;
//! - the ESP as FAT32: its boot sector, and its files from the root down (long names too);
//! - the system: the helixfs image (its superblock's size), and its SHA-256;
//! - the data volume: its good superblock of version 3, and its inode table against its SHA-256.

use crate::install::Disk;
use crate::sha256::{Sha256, hash};
use crate::{Fail, gpt, helixfs};

/// What the check found.
#[derive(Debug, Default)]
pub struct Found {
    pub sectors: u64,
    pub esp: (u64, u64),
    pub system: (u64, u64),
    /// N19: slot B, and the slots' state.
    pub system_b: (u64, u64),
    pub slots: Option<crate::slots::State>,
    pub data: (u64, u64),
    /// Every file of the ESP: its path and its size.
    pub esp_files: Vec<(String, u64)>,
    /// The loader's SHA-256 (\EFI\BOOT\BOOTX64.EFI).
    pub loader_sha256: [u8; 32],
    pub image_bytes: u64,
    pub image_sha256: [u8; 32],
    pub data_blocks: u64,
    pub data_inodes: u64,
}

fn read(disk: &mut dyn Disk, offset: u64, len: usize) -> Result<Vec<u8>, Fail> {
    let mut out = vec![0u8; len];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(crate::install::CHUNK);
        disk.read_at(offset + done as u64, &mut out[done..done + n])?;
        done += n;
    }
    Ok(out)
}

/// Reads disk `disk` of `bytes` bytes.
pub fn check(disk: &mut dyn Disk, bytes: u64) -> Result<Found, Fail> {
    let sectors = bytes / gpt::SECTOR as u64;
    let first = read(disk, 0, gpt::PROBE_SECTORS as usize * gpt::SECTOR)?;
    if !gpt::is_protective_mbr(&first[..512]) {
        return Err("sector 0 is not a protective MBR".into());
    }
    let (h, entries) =
        gpt::read_table(&first, sectors).ok_or("no good primary GPT (its header or its entries' CRC32)")?;
    if h.alternate_lba != sectors - 1 || h.last_usable != gpt::last_usable(sectors) {
        return Err(format!(
            "the primary header puts the backup at {} and the last usable at {}",
            h.alternate_lba, h.last_usable
        ));
    }
    let tail_at = (sectors - 1 - gpt::ENTRY_SECTORS) * gpt::SECTOR as u64;
    let tail = read(disk, tail_at, (gpt::ENTRY_SECTORS as usize + 1) * gpt::SECTOR)?;
    let backup = gpt::read_header(&tail[tail.len() - gpt::SECTOR..]).ok_or("no good backup GPT header")?;
    let backup_entries = &tail[..entries.len()];
    if backup.my_lba != sectors - 1
        || backup.alternate_lba != 1
        || backup.entries_lba != sectors - 1 - gpt::ENTRY_SECTORS
        || backup.disk_guid != h.disk_guid
        || backup.entries_crc != h.entries_crc
        || gpt::crc32(backup_entries) != backup.entries_crc
        || backup_entries != entries
    {
        return Err("the backup table is not the primary's copy".into());
    }
    let used: Vec<gpt::Entry> =
        entries.chunks_exact(gpt::ENTRY_SIZE).map(gpt::read_entry).filter(|e| e.kind != gpt::UNUSED).collect();
    let find = |kind| used.iter().find(|e| e.kind == kind).map(|e| (e.first, e.sectors()));
    let systems: Vec<(u64, u64)> =
        used.iter().filter(|e| e.kind == gpt::HELIX_SYSTEM).map(|e| (e.first, e.sectors())).collect();
    let (Some(esp), Some(data), [system, system_b]) = (find(gpt::ESP), find(gpt::HELIX_DATA), systems.as_slice())
    else {
        return Err(format!(
            "the table has {} partitions, not the ESP, the system's two slots and the data volume",
            used.len()
        ));
    };
    let (system, system_b) = (*system, *system_b);
    if used.len() != 4 {
        return Err(format!("the table has {} partitions, not 4", used.len()));
    }
    let mut parts = [esp, system, system_b, data];
    parts.sort();
    for (a, b) in parts.iter().zip(parts.iter().skip(1)) {
        if a.0 + a.1 > b.0 {
            return Err("two partitions overlap".into());
        }
    }
    if parts[0].0 < h.first_usable || parts[3].0 + parts[3].1 - 1 > h.last_usable {
        return Err("a partition outside what the table says can be used".into());
    }
    let mut found = Found { sectors, esp, system, system_b, data, ..Found::default() };
    // N19: the slots' state, in the ESP's sector 2.
    found.slots = crate::slots::State::decode(&read(
        disk,
        (esp.0 + crate::slots::STATE_SECTOR) * gpt::SECTOR as u64,
        crate::slots::STATE_BYTES,
    )?);

    // The ESP.
    let fat = Fat::open(disk, esp.0 * gpt::SECTOR as u64, esp.1)?;
    fat.walk(disk, fat.root, "", &mut found.esp_files, 0)?;
    let loader = fat.file(disk, "EFI/BOOT/BOOTX64.EFI")?.ok_or("no \\EFI\\BOOT\\BOOTX64.EFI on the ESP")?;
    found.loader_sha256 = hash(&loader);

    // The system: its image, as long as its superblock says.
    let at = system.0 * gpt::SECTOR as u64;
    found.image_bytes = crate::install::image_bytes(&read(disk, at, 8192)?)?;
    if found.image_bytes > system.1 * gpt::SECTOR as u64 {
        return Err("the system's image is larger than its partition".into());
    }
    let mut sha = Sha256::new();
    let mut done = 0;
    while done < found.image_bytes {
        let n = (found.image_bytes - done).min(crate::install::CHUNK as u64) as usize;
        sha.update(&read(disk, at + done, n)?);
        done += n as u64;
    }
    found.image_sha256 = sha.finish();

    // The data volume: version 3, its good superblock, its table.
    let at = data.0 * gpt::SECTOR as u64;
    let sb = read(disk, at, helixfs::BLOCK as usize)?;
    let word = |i: usize| u64::from_le_bytes(sb[i..i + 8].try_into().unwrap());
    if &sb[..8] != helixfs::MAGIC
        || u32::from_le_bytes(sb[8..12].try_into().unwrap()) != 3
        || hash(&sb[..144]) != sb[144..176]
    {
        return Err("the data volume has no good superblock of helixfs version 3".into());
    }
    let (blocks, inodes, table_first) = (word(16), word(24), word(32));
    if blocks * helixfs::BLOCK > data.1 * gpt::SECTOR as u64 {
        return Err("the data volume is larger than its partition".into());
    }
    let table = read(disk, at + table_first * helixfs::BLOCK, (inodes as usize * helixfs::INODE).div_ceil(512) * 512)?;
    if hash(&table[..inodes as usize * helixfs::INODE]) != sb[56..88] {
        return Err("the data volume's inode table does not match its superblock".into());
    }
    (found.data_blocks, found.data_inodes) = (blocks, inodes);
    Ok(found)
}

/// A FAT32 volume, as its boot sector says it.
struct Fat {
    base: u64,
    fat_at: u64,
    data_at: u64,
    clusters: u32,
    root: u32,
    cluster_bytes: u64,
}

impl Fat {
    fn open(disk: &mut dyn Disk, base: u64, sectors: u64) -> Result<Fat, Fail> {
        let b = read(disk, base, 512)?;
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u64;
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as u64;
        let (bytes, per, reserved, fats) = (u16_at(11), b[13] as u64, u16_at(14), b[16] as u64);
        let (total, fat_size, root) = (u32_at(32), u32_at(36), u32_at(44));
        if b[510..512] != [0x55, 0xAA]
            || bytes != 512
            || per == 0
            || u16_at(17) != 0
            || u16_at(22) != 0
            || &b[82..90] != b"FAT32   "
        {
            return Err("the ESP's boot sector is not FAT32's".into());
        }
        if total != sectors {
            return Err(format!("the ESP's FAT says {total} sectors, its partition {sectors}"));
        }
        let first_data = reserved + fats * fat_size;
        let clusters = ((total - first_data) / per) as u32;
        if clusters < crate::fat::FAT32_LEAST {
            return Err(format!("the ESP has {clusters} clusters: FAT16, not FAT32"));
        }
        Ok(Fat {
            base,
            fat_at: base + reserved * 512,
            data_at: base + first_data * 512,
            clusters,
            root: root as u32,
            cluster_bytes: per * 512,
        })
    }

    /// A chain's bytes, from cluster `first`.
    fn chain(&self, disk: &mut dyn Disk, first: u32) -> Result<Vec<u8>, Fail> {
        let mut out = Vec::new();
        let mut c = first;
        let mut steps = 0;
        while (2..self.clusters + 2).contains(&c) {
            out.extend(read(disk, self.data_at + (c as u64 - 2) * self.cluster_bytes, self.cluster_bytes as usize)?);
            let entry = read(disk, self.fat_at + (c as u64 * 4) / 512 * 512, 512)?;
            let at = (c as usize * 4) % 512;
            c = u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) & 0x0FFF_FFFF;
            steps += 1;
            if steps > self.clusters {
                return Err("a FAT chain that loops".into());
            }
        }
        if c < 0x0FFF_FFF8 {
            return Err(format!("a FAT chain that ends in {c:#x}, not an end mark"));
        }
        let _ = self.base;
        Ok(out)
    }

    /// A folder's entries: (name, is a folder, first cluster, size), its long names put together.
    fn entries(&self, disk: &mut dyn Disk, cluster: u32) -> Result<Vec<(String, bool, u32, u32)>, Fail> {
        let bytes = self.chain(disk, cluster)?;
        let mut out = Vec::new();
        let mut long: Vec<(u8, [u16; 13])> = Vec::new();
        let mut sum = 0u8;
        for e in bytes.chunks_exact(32) {
            if e[0] == 0 {
                break;
            }
            if e[0] == 0xE5 {
                long.clear();
                continue;
            }
            if e[11] == 0x0F {
                let mut units = [0u16; 13];
                for (i, at) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30].into_iter().enumerate() {
                    units[i] = u16::from_le_bytes([e[at], e[at + 1]]);
                }
                if e[0] & 0x40 != 0 {
                    long.clear();
                    sum = e[13];
                }
                long.push((e[0] & 0x1F, units));
                continue;
            }
            let short: [u8; 11] = e[..11].try_into().unwrap();
            let name = if !long.is_empty() && crate::fat::checksum(&short) == sum {
                long.sort_by_key(|(n, _)| *n);
                let units: Vec<u16> =
                    long.iter().flat_map(|(_, u)| u.iter().copied()).take_while(|&u| u != 0).collect();
                String::from_utf16_lossy(&units)
            } else {
                let lower = |s: &[u8], on: bool| -> String {
                    let t = String::from_utf8_lossy(s).trim_end().to_string();
                    if on { t.to_ascii_lowercase() } else { t }
                };
                let (base, ext) = (lower(&short[..8], e[12] & 0x08 != 0), lower(&short[8..], e[12] & 0x10 != 0));
                if ext.is_empty() { base } else { format!("{base}.{ext}") }
            };
            long.clear();
            if e[11] & 0x08 != 0 || name == "." || name == ".." {
                continue; // the label, and a folder's own two
            }
            let cluster = (u16::from_le_bytes([e[20], e[21]]) as u32) << 16 | u16::from_le_bytes([e[26], e[27]]) as u32;
            out.push((name, e[11] & 0x10 != 0, cluster, u32::from_le_bytes(e[28..32].try_into().unwrap())));
        }
        Ok(out)
    }

    fn walk(
        &self,
        disk: &mut dyn Disk,
        cluster: u32,
        at: &str,
        files: &mut Vec<(String, u64)>,
        depth: u32,
    ) -> Result<(), Fail> {
        if depth > 8 {
            return Err("folders too deep on the ESP".into());
        }
        for (name, folder, first, size) in self.entries(disk, cluster)? {
            let path = if at.is_empty() { name } else { format!("{at}/{name}") };
            if folder {
                self.walk(disk, first, &path, files, depth + 1)?;
            } else {
                files.push((path, size as u64));
            }
        }
        Ok(())
    }

    /// The bytes of the file at `path` (its names as the folders have them, any case).
    fn file(&self, disk: &mut dyn Disk, path: &str) -> Result<Option<Vec<u8>>, Fail> {
        let mut cluster = self.root;
        let parts: Vec<&str> = path.split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            let entries = self.entries(disk, cluster)?;
            let Some((_, folder, first, size)) = entries.into_iter().find(|(n, ..)| n.eq_ignore_ascii_case(part))
            else {
                return Ok(None);
            };
            if i + 1 == parts.len() {
                if folder {
                    return Ok(None);
                }
                if size == 0 {
                    return Ok(Some(Vec::new()));
                }
                let mut bytes = self.chain(disk, first)?;
                bytes.truncate(size as usize);
                return Ok(Some(bytes));
            }
            if !folder {
                return Ok(None);
            }
            cluster = first;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use crate::install::tests_support::{Image, Memory};
    use crate::install::{Person, Plan, SYSTEM_BOOT, install};

    #[test]
    fn reads_what_it_wrote() {
        let mut image = vec![0u8; 5 * 4096];
        image[..8].copy_from_slice(crate::helixfs::MAGIC);
        image[16..24].copy_from_slice(&5u64.to_le_bytes());
        image[9000] = 1;
        let loader = vec![0x4d; 70_000];
        let plan = Plan {
            disk_bytes: 300 << 20,
            image_bytes: image.len() as u64,
            loader: &loader,
            kernel: b"\x7fELF the kernel",
            release: 1,
            boot_files: vec![(SYSTEM_BOOT.to_string(), b"installed\n".to_vec())],
            person: Some(Person {
                user: "marcos".into(),
                full_name: "Marcos".into(),
                uid: 1002,
                entry: "$e$".into(),
                day: 1,
            }),
            random: [7; 84],
        };
        let mut disk = Memory(vec![0u8; 300 << 20]);
        install(&plan, &mut disk, &mut Image(image.clone()), &mut |_| {}).unwrap();
        let found = super::check(&mut disk, 300 << 20).unwrap();
        assert_eq!(found.image_sha256, crate::sha256::hash(&image));
        assert_eq!(found.loader_sha256, crate::sha256::hash(&loader));
        let names: Vec<&str> = found.esp_files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["EFI/BOOT/BOOTX64.EFI", "HELIX/A/KERNEL", "HELIX/B/KERNEL", "HELIX/PROGRAMS/system.boot"]);
        assert_eq!(found.data_inodes, 6);
        // N19: slot A is the good one, with release 1 and its kernel; B is there, empty.
        let state = found.slots.expect("the slots' state");
        assert_eq!((state.boot, state.good, state.tries, state.versions), (0, 0, [crate::slots::TRIES, 0], [1, 0]));
        assert_eq!(state.kernels[0].bytes, b"\x7fELF the kernel".len() as u64);
        assert_eq!(found.system_b.1, found.system.1);
        let kernel_at = (found.esp.0 + state.kernels[0].first) * 512;
        let kernel = b"\x7fELF the kernel";
        assert_eq!(&disk.0[kernel_at as usize..kernel_at as usize + kernel.len()], kernel);
        // A byte changed in the backup's entries: not the primary's copy any more.
        let at = ((300u64 << 20) - 33 * 512) as usize;
        disk.0[at] ^= 1;
        assert!(super::check(&mut disk, 300 << 20).is_err());
    }
}
