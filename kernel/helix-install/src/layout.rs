//! Where each partition of an installed disk goes (docs/ampliacion.md, I1), in 512-byte sectors:
//! the boot partition (ESP) from 1 MiB, 100 MiB; the sealed system right after it, exactly the
//! size of its image; the data volume from the next MiB to the last sector a partition may use.

use crate::Fail;
use crate::gpt::{self, Entry, Guid};

pub const SECTOR: u64 = gpt::SECTOR as u64;
/// A MiB, in sectors: where partitions start.
pub const MIB: u64 = (1 << 20) / SECTOR;
pub const ESP_FIRST: u64 = MIB;
pub const ESP_SECTORS: u64 = 100 * MIB;
/// The least room for the data volume.
pub const DATA_LEAST: u64 = 64 * MIB;
/// A block of helixfs, in sectors.
const BLOCK_SECTORS: u64 = 4096 / SECTOR;

/// A part of the disk: its first sector and how many.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Part {
    pub first: u64,
    pub sectors: u64,
}

impl Part {
    pub fn last(&self) -> u64 {
        self.first + self.sectors - 1
    }

    pub fn bytes(&self) -> u64 {
        self.sectors * SECTOR
    }

    pub fn offset(&self) -> u64 {
        self.first * SECTOR
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    /// The disk's size, in sectors.
    pub sectors: u64,
    pub esp: Part,
    pub system: Part,
    pub data: Part,
}

/// The layout of a disk of `disk_bytes` bytes for a system image of `image_bytes` (a whole number
/// of 4096-byte blocks), or why it does not fit.
pub fn plan(disk_bytes: u64, image_bytes: u64) -> Result<Layout, Fail> {
    if image_bytes == 0 || image_bytes % 4096 != 0 {
        return Err(format!("the system's image is {image_bytes} bytes, not a whole number of 4096-byte blocks"));
    }
    let sectors = disk_bytes / SECTOR;
    let esp = Part { first: ESP_FIRST, sectors: ESP_SECTORS };
    let system = Part { first: esp.first + esp.sectors, sectors: image_bytes / SECTOR };
    let data_first = (system.first + system.sectors).div_ceil(MIB) * MIB;
    let need = data_first + DATA_LEAST + 1 + gpt::ENTRY_SECTORS;
    if sectors < need {
        return Err(format!(
            "the disk has {disk_bytes} bytes; it needs at least {} (1 MiB, 100 MiB for the boot partition, the system's {image_bytes}, 64 MiB for the data and the backup table)",
            need * SECTOR
        ));
    }
    // A whole number of helixfs's blocks (4096 bytes): what is left past the last is not used.
    let room = gpt::last_usable(sectors) + 1 - data_first;
    let data = Part { first: data_first, sectors: room / BLOCK_SECTORS * BLOCK_SECTORS };
    Ok(Layout { sectors, esp, system, data })
}

impl Layout {
    /// The table's three entries: the ESP, the system and the data volume, with their unique GUIDs.
    pub fn entries(&self, unique: [Guid; 3]) -> [Entry; 3] {
        let entry = |kind: Guid, unique: Guid, part: &Part, name: &str| Entry {
            kind,
            unique,
            first: part.first,
            last: part.last(),
            attributes: 0,
            name: gpt::name(name),
        };
        [
            entry(gpt::ESP, unique[0], &self.esp, "Arranque (EFI)"),
            entry(gpt::HELIX_SYSTEM, unique[1], &self.system, "Hélix: sistema"),
            entry(gpt::HELIX_DATA, unique[2], &self.data, "Hélix: datos"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_gib() {
        let image = 654_532_608; // the disk.img of 2026-11-14
        let l = plan(2 << 30, image).unwrap();
        assert_eq!(l.esp, Part { first: 2048, sectors: 204_800 });
        assert_eq!(l.system.first, 206_848);
        assert_eq!(l.system.bytes(), image);
        assert_eq!(l.data.first % MIB, 0);
        assert!(l.data.first >= l.system.first + l.system.sectors);
        assert!(l.data.last() <= l.sectors - 34 && l.data.last() + 8 > l.sectors - 34);
        assert_eq!(l.data.sectors % 8, 0);
        assert!(l.data.sectors >= DATA_LEAST);
    }

    #[test]
    fn too_small() {
        assert!(plan(700 << 20, 654_532_608).is_err());
        assert!(plan(2 << 30, 4095).is_err());
    }
}
