//! Where each partition of an installed disk goes (docs/ampliacion.md, I1), in 512-byte sectors:
//! the boot partition (ESP) from 1 MiB, 100 MiB; the sealed system's two slots right after it
//! (docs/nucleo.md, N19: A, then B), each the size of the image and a quarter more, in whole MiB,
//! for a later version that is larger; the data volume from the next MiB to the last sector a
//! partition may use.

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
    /// Slot A, where the image is written; and slot B, for the next version (N19).
    pub system: Part,
    pub system_b: Part,
    pub data: Part,
}

/// A slot's sectors for an image of `image_bytes`: a quarter more, in whole MiB.
pub fn slot_sectors(image_bytes: u64) -> u64 {
    (image_bytes + image_bytes / 4).div_ceil(MIB * SECTOR) * MIB
}

/// The layout of a disk of `disk_bytes` bytes for a system image of `image_bytes` (a whole number
/// of 4096-byte blocks), or why it does not fit.
pub fn plan(disk_bytes: u64, image_bytes: u64) -> Result<Layout, Fail> {
    if image_bytes == 0 || image_bytes % 4096 != 0 {
        return Err(format!("the system's image is {image_bytes} bytes, not a whole number of 4096-byte blocks"));
    }
    let sectors = disk_bytes / SECTOR;
    let esp = Part { first: ESP_FIRST, sectors: ESP_SECTORS };
    let slot = slot_sectors(image_bytes);
    let system = Part { first: esp.first + esp.sectors, sectors: slot };
    let system_b = Part { first: system.first + slot, sectors: slot };
    let data_first = (system_b.first + system_b.sectors).div_ceil(MIB) * MIB;
    let need = data_first + DATA_LEAST + 1 + gpt::ENTRY_SECTORS;
    if sectors < need {
        return Err(format!(
            "the disk has {disk_bytes} bytes; it needs at least {} (1 MiB, 100 MiB for the boot partition, two slots of {} for the system's {image_bytes}, 64 MiB for the data and the backup table)",
            need * SECTOR,
            slot * SECTOR
        ));
    }
    // A whole number of helixfs's blocks (4096 bytes): what is left past the last is not used.
    let room = gpt::last_usable(sectors) + 1 - data_first;
    let data = Part { first: data_first, sectors: room / BLOCK_SECTORS * BLOCK_SECTORS };
    Ok(Layout { sectors, esp, system, system_b, data })
}

impl Layout {
    /// The table's four entries: the ESP, the system's slots A and B (both of Hélix's system type,
    /// in that order), and the data volume, with their unique GUIDs.
    pub fn entries(&self, unique: [Guid; 4]) -> [Entry; 4] {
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
            entry(gpt::HELIX_SYSTEM, unique[1], &self.system, "Hélix: sistema A"),
            entry(gpt::HELIX_SYSTEM, unique[2], &self.system_b, "Hélix: sistema B"),
            entry(gpt::HELIX_DATA, unique[3], &self.data, "Hélix: datos"),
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
        // N19: each slot the image and a quarter, in whole MiB; B right after A.
        assert!(l.system.bytes() >= image + image / 4 && l.system.sectors % MIB == 0);
        assert_eq!(l.system_b, Part { first: l.system.first + l.system.sectors, sectors: l.system.sectors });
        assert_eq!(l.data.first % MIB, 0);
        assert!(l.data.first >= l.system_b.first + l.system_b.sectors);
        assert!(l.data.last() <= l.sectors - 34 && l.data.last() + 8 > l.sectors - 34);
        assert_eq!(l.data.sectors % 8, 0);
        assert!(l.data.sectors >= DATA_LEAST);
    }

    #[test]
    fn too_small() {
        assert!(plan(700 << 20, 654_532_608).is_err());
        // N19: two slots of today's image (740 MB) still fit 2 GiB; of one of 800 MB, no longer.
        assert!(plan(2 << 30, 738_713_600).is_ok());
        assert!(plan(2 << 30, 800_002_048).is_err());
        assert!(plan(2 << 30, 4095).is_err());
    }
}
