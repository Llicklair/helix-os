// The GUID Partition Table (UEFI 2.10, chapter 5, "GUID Partition Table (GPT) Disk Layout"), read
// and written with Hélix's own code (docs/ampliacion.md, I1): the protective MBR (5.2.3), the
// header (5.3.2) and its entries (5.3.3), each with its CRC32. Shared, as block-protocol.rs is:
// the virtio-blk driver reads it when it probes its disk, helix-install writes it, and both are
// tested on the host. No heap and nothing from outside: functions over byte slices.
//
// A GUID is kept as the disk keeps it: its first three fields little endian, the last eight bytes
// as they are written.

/// The sector size this code knows (disks of 4096-byte sectors are not I1's).
pub const SECTOR: usize = 512;
/// The entries a table has, and the bytes of each (what every common tool writes).
pub const ENTRIES: usize = 128;
pub const ENTRY_SIZE: usize = 128;
/// The sectors of the entries: 128 of 128 bytes.
pub const ENTRY_SECTORS: u64 = (ENTRIES * ENTRY_SIZE / SECTOR) as u64;
/// What a probe reads: the protective MBR, the header and the entries.
pub const PROBE_SECTORS: u64 = 2 + ENTRY_SECTORS;
/// The first sector a partition may use, after the primary table.
pub const FIRST_USABLE: u64 = 2 + ENTRY_SECTORS;
/// The header's size as revision 1.0 has it.
pub const HEADER_SIZE: u32 = 92;
pub const SIGNATURE: [u8; 8] = *b"EFI PART";
pub const REVISION: u32 = 0x0001_0000;

pub type Guid = [u8; 16];

/// A GUID written as the specification prints it (`aaaaaaaa-bbbb-cccc-dddd-dddddddddddd`), as
/// the disk keeps it.
pub const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> Guid {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

/// An entry nobody uses.
pub const UNUSED: Guid = [0; 16];
/// The EFI System Partition (UEFI 2.10, table 5.7).
pub const ESP: Guid = guid(0xC12A_7328, 0xF81F, 0x11D2, [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
/// Hélix's own types, random GUIDs made once on 2026-11-14 (docs/ampliacion.md, I1): the sealed
/// system, and the data volume.
pub const HELIX_SYSTEM: Guid = guid(0xF87C_865D, 0xE8D9, 0x42E5, [0x9E, 0xCA, 0x8C, 0xD4, 0x0E, 0xD4, 0xF0, 0x02]);
pub const HELIX_DATA: Guid = guid(0x03DF_A575, 0xB7A5, 0x4FE3, [0x9F, 0x04, 0xD7, 0xD1, 0x9E, 0x24, 0x19, 0x60]);

/// helixfs's mark, at the start of its superblock (block 0, or block 1 in versions 2 and 3).
pub const HELIXFS: [u8; 8] = *b"HELIXFS\0";

// --- CRC32, from its definition --------------------------------------------------------------

/// CRC-32 of IEEE 802.3, the one UEFI uses: polynomial 0x04C11DB7, its bits reflected
/// (0xEDB88320), starting at all ones and inverted at the end. The table is worked out from the
/// polynomial when this is built.
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

/// Goes on with a CRC32 over `data`, from the state `crc` (start with 0xFFFF_FFFF, and invert
/// at the end: `crc32` does both).
pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc = CRC_TABLE[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    crc
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xFFFF_FFFF, data) ^ 0xFFFF_FFFF
}

// --- Bytes -------------------------------------------------------------------------------------

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut w = [0u8; 8];
    w.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(w)
}

fn guid_at(b: &[u8], at: usize) -> Guid {
    let mut g = [0u8; 16];
    g.copy_from_slice(&b[at..at + 16]);
    g
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

// --- The protective MBR (5.2.3) ------------------------------------------------------------------

/// The protective MBR of a disk of `sectors` sectors: one partition record, of type 0xEE, from
/// sector 1 to the end (or to 2^32 - 1), and the signature 0x55 0xAA. The boot code is zeros.
pub fn protective_mbr(sectors: u64, out: &mut [u8]) {
    out[..SECTOR].fill(0);
    let record = 446;
    out[record] = 0x00; // not bootable
    out[record + 1..record + 4].copy_from_slice(&[0x00, 0x02, 0x00]); // CHS of sector 1
    out[record + 4] = 0xEE;
    out[record + 5..record + 8].copy_from_slice(&[0xFF, 0xFF, 0xFF]); // CHS: past what CHS can say
    put32(out, record + 8, 1);
    put32(out, record + 12, (sectors - 1).min(0xFFFF_FFFF) as u32);
    out[510] = 0x55;
    out[511] = 0xAA;
}

/// Whether `sector` is a protective MBR: the signature, and a record of type 0xEE that starts at
/// sector 1.
pub fn is_protective_mbr(sector: &[u8]) -> bool {
    sector.len() >= SECTOR
        && sector[510] == 0x55
        && sector[511] == 0xAA
        && (0..4).any(|i| sector[446 + i * 16 + 4] == 0xEE && u32_at(sector, 446 + i * 16 + 8) == 1)
}

// --- The header (5.3.2) --------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Header {
    pub my_lba: u64,
    pub alternate_lba: u64,
    pub first_usable: u64,
    pub last_usable: u64,
    pub disk_guid: Guid,
    pub entries_lba: u64,
    pub entry_count: u32,
    pub entry_size: u32,
    pub entries_crc: u32,
}

/// The header in `sector`, if it is one: its signature, revision 1.0, a size the sector holds and
/// its own CRC32 (over its size, with the CRC field as zero).
pub fn read_header(sector: &[u8]) -> Option<Header> {
    if sector.len() < SECTOR || sector[..8] != SIGNATURE || u32_at(sector, 8) != REVISION {
        return None;
    }
    let size = u32_at(sector, 12) as usize;
    if !(HEADER_SIZE as usize..=SECTOR).contains(&size) {
        return None;
    }
    let crc = u32_at(sector, 16);
    let mut state = crc32_update(0xFFFF_FFFF, &sector[..16]);
    state = crc32_update(state, &[0; 4]);
    state = crc32_update(state, &sector[20..size]);
    if state ^ 0xFFFF_FFFF != crc {
        return None;
    }
    Some(Header {
        my_lba: u64_at(sector, 24),
        alternate_lba: u64_at(sector, 32),
        first_usable: u64_at(sector, 40),
        last_usable: u64_at(sector, 48),
        disk_guid: guid_at(sector, 56),
        entries_lba: u64_at(sector, 72),
        entry_count: u32_at(sector, 80),
        entry_size: u32_at(sector, 84),
        entries_crc: u32_at(sector, 88),
    })
}

/// `h` as a sector, with its CRC32; the rest of the sector is zeros.
pub fn write_header(h: &Header, out: &mut [u8]) {
    out[..SECTOR].fill(0);
    out[..8].copy_from_slice(&SIGNATURE);
    put32(out, 8, REVISION);
    put32(out, 12, HEADER_SIZE);
    put64(out, 24, h.my_lba);
    put64(out, 32, h.alternate_lba);
    put64(out, 40, h.first_usable);
    put64(out, 48, h.last_usable);
    out[56..72].copy_from_slice(&h.disk_guid);
    put64(out, 72, h.entries_lba);
    put32(out, 80, h.entry_count);
    put32(out, 84, h.entry_size);
    put32(out, 88, h.entries_crc);
    let crc = crc32(&out[..HEADER_SIZE as usize]);
    put32(out, 16, crc);
}

// --- The entries (5.3.3) -------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Entry {
    pub kind: Guid,
    pub unique: Guid,
    /// Its first and last sector (the last one in it).
    pub first: u64,
    pub last: u64,
    pub attributes: u64,
    /// Its name, UTF-16, zeros after it.
    pub name: [u16; 36],
}

impl Entry {
    pub const fn unused() -> Entry {
        Entry { kind: UNUSED, unique: UNUSED, first: 0, last: 0, attributes: 0, name: [0; 36] }
    }

    /// Its sectors.
    pub fn sectors(&self) -> u64 {
        self.last + 1 - self.first
    }
}

/// `text` as an entry's name: UTF-16, cut at 36 units.
pub fn name(text: &str) -> [u16; 36] {
    let mut out = [0u16; 36];
    for (slot, unit) in out.iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
    out
}

pub fn read_entry(b: &[u8]) -> Entry {
    let mut name = [0u16; 36];
    for (i, unit) in name.iter_mut().enumerate() {
        *unit = u16::from_le_bytes([b[56 + i * 2], b[57 + i * 2]]);
    }
    Entry {
        kind: guid_at(b, 0),
        unique: guid_at(b, 16),
        first: u64_at(b, 32),
        last: u64_at(b, 40),
        attributes: u64_at(b, 48),
        name,
    }
}

pub fn write_entry(e: &Entry, out: &mut [u8]) {
    out[..ENTRY_SIZE].fill(0);
    out[..16].copy_from_slice(&e.kind);
    out[16..32].copy_from_slice(&e.unique);
    put64(out, 32, e.first);
    put64(out, 40, e.last);
    put64(out, 48, e.attributes);
    for (i, unit) in e.name.iter().enumerate() {
        out[56 + i * 2..58 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
}

// --- A whole table -------------------------------------------------------------------------------

/// The two copies of a table for a disk of `sectors` sectors, with `parts` (at most ENTRIES) in
/// its first entries and the rest unused:
/// - `primary`, sectors 0 to 33: the protective MBR, the header and the entries;
/// - `backup`, the last 33 sectors: the entries again, then the backup header, in the last.
pub fn write_table(sectors: u64, disk: Guid, parts: &[Entry], primary: &mut [u8], backup: &mut [u8]) {
    let entries_bytes = ENTRIES * ENTRY_SIZE;
    let mut entries = [0u8; ENTRIES * ENTRY_SIZE];
    for (i, e) in parts.iter().take(ENTRIES).enumerate() {
        write_entry(e, &mut entries[i * ENTRY_SIZE..(i + 1) * ENTRY_SIZE]);
    }
    let entries_crc = crc32(&entries);
    let last = sectors - 1;
    let header = Header {
        my_lba: 1,
        alternate_lba: last,
        first_usable: FIRST_USABLE,
        last_usable: last - 1 - ENTRY_SECTORS,
        disk_guid: disk,
        entries_lba: 2,
        entry_count: ENTRIES as u32,
        entry_size: ENTRY_SIZE as u32,
        entries_crc,
    };
    protective_mbr(sectors, &mut primary[..SECTOR]);
    write_header(&header, &mut primary[SECTOR..2 * SECTOR]);
    primary[2 * SECTOR..2 * SECTOR + entries_bytes].copy_from_slice(&entries);
    let copy = Header { my_lba: last, alternate_lba: 1, entries_lba: last - ENTRY_SECTORS, ..header };
    backup[..entries_bytes].copy_from_slice(&entries);
    write_header(&copy, &mut backup[entries_bytes..entries_bytes + SECTOR]);
}

/// The last sector a partition may use on a disk of `sectors` sectors.
pub fn last_usable(sectors: u64) -> u64 {
    sectors - 2 - ENTRY_SECTORS
}

/// The table's header (at sector 1) and its entries, read from `first` (the disk's first
/// PROBE_SECTORS sectors) of a disk of `sectors` sectors, if it is a good one: its header, the
/// entries right after it (128 of 128 bytes at most, all in `first`), their CRC32, and a disk
/// they fit in. The backup copy is not read.
pub fn read_table(first: &[u8], sectors: u64) -> Option<(Header, &[u8])> {
    if first.len() < PROBE_SECTORS as usize * SECTOR {
        return None;
    }
    let h = read_header(&first[SECTOR..2 * SECTOR])?;
    let size = h.entry_count as usize * h.entry_size as usize;
    let fits = h.my_lba == 1
        && h.entries_lba == 2
        && h.entry_size as usize == ENTRY_SIZE
        && size <= ENTRIES * ENTRY_SIZE
        && h.first_usable >= FIRST_USABLE
        && h.last_usable < sectors
        && h.first_usable <= h.last_usable;
    if !fits {
        return None;
    }
    let entries = &first[2 * SECTOR..2 * SECTOR + size];
    (crc32(entries) == h.entries_crc).then_some((h, entries))
}

/// What is at the start of a disk, as a probe says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Found {
    /// Its first PROBE_SECTORS sectors are all zeros: no MBR, no table, no helixfs.
    pub empty: bool,
    /// A good GPT (the primary).
    pub gpt: bool,
    /// helixfs's mark in block 0 or 1: a whole disk of helixfs.
    pub helixfs: bool,
    /// The first partition of Hélix's system type, and of its data type, inside what the table
    /// says can be used: (first sector, sectors).
    pub system: Option<(u64, u64)>,
    pub data: Option<(u64, u64)>,
    /// N19: a second partition of Hélix's system type (slot B; `system` is slot A), and the boot
    /// partition (the EFI system partition's type), where the slots' state and kernels are.
    pub system2: Option<(u64, u64)>,
    pub esp: Option<(u64, u64)>,
}

/// What `first` (the disk's first PROBE_SECTORS sectors, or all of a smaller disk) says of a disk
/// of `sectors` sectors.
pub fn probe(first: &[u8], sectors: u64) -> Found {
    let mut found = Found {
        empty: first.iter().all(|&b| b == 0),
        helixfs: first.get(..8) == Some(&HELIXFS[..]) || first.get(4096..4104) == Some(&HELIXFS[..]),
        ..Found::default()
    };
    let Some((h, entries)) = read_table(first, sectors) else { return found };
    found.gpt = true;
    for e in entries.chunks_exact(ENTRY_SIZE).map(read_entry) {
        let inside = e.first >= h.first_usable && e.last >= e.first && e.last <= h.last_usable;
        if !inside {
            continue;
        }
        if e.kind == HELIX_SYSTEM && found.system.is_some() && found.system2.is_none() {
            found.system2 = Some((e.first, e.sectors()));
        }
        if e.kind == HELIX_SYSTEM && found.system.is_none() {
            found.system = Some((e.first, e.sectors()));
        }
        if e.kind == ESP && found.esp.is_none() {
            found.esp = Some((e.first, e.sectors()));
        }
        if e.kind == HELIX_DATA && found.data.is_none() {
            found.data = Some((e.first, e.sectors()));
        }
    }
    found
}
