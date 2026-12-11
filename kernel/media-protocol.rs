// How a USB stick's driver, its file server and the kernel talk (docs/ampliacion.md, D8), besides
// the block protocol (block-protocol.rs) the driver serves the stick's file server with and the
// file protocol (fs-protocol.rs) the server answers the kernel with. helix-user's `xhci` and `fat`
// and the kernel's media.rs include this one file. Messages are 64 bytes at most.
//
// - The driver to the kernel, on its notices channel: ATTACHED when a stick is ready (its number,
//   a new one each time one is plugged in), DETACHED when it is pulled out, EJECTED once an EJECT
//   is done.
// - The kernel to the driver, on its block requests channel: EJECT (the cache flushed and the
//   medium stopped: START STOP UNIT).
// - The file server to the driver, on the same channel: ATTACH, for the stick it mounts; the
//   driver answers with READY and its window (block-protocol.rs), or DONE with an error if that
//   stick is not there any more.

pub mod kind {
    /// The driver to the kernel: a stick is ready (`Attached`).
    pub const ATTACHED: u8 = 0x41;
    /// The driver to the kernel: stick `number` was pulled out.
    pub const DETACHED: u8 = 0x42;
    /// The driver to the kernel: stick `number` is ejected.
    pub const EJECTED: u8 = 0x43;
    /// The file server to the driver: READY for stick `number`, please.
    pub const ATTACH: u8 = 0x44;
    /// The kernel to the driver: eject stick `number`.
    pub const EJECT: u8 = 0x45;
}

/// What ATTACHED says of a stick: its number, its size in 512-byte sectors, its own block size,
/// whether it cannot be written (MODE SENSE's write protect) and whether its medium is removable
/// (INQUIRY's RMB), its USB vendor and product, and INQUIRY's vendor (8 bytes) and product (16).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Attached {
    pub number: u32,
    pub sectors: u64,
    pub block: u32,
    pub read_only: bool,
    pub removable: bool,
    pub vendor: u16,
    pub product: u16,
    pub inquiry: [u8; 24],
}

fn word(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

fn half(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

pub fn attached(a: &Attached) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[0] = kind::ATTACHED;
    b[1] = a.read_only as u8 | (a.removable as u8) << 1;
    b[2..4].copy_from_slice(&a.vendor.to_le_bytes());
    b[4..8].copy_from_slice(&a.number.to_le_bytes());
    b[8..16].copy_from_slice(&a.sectors.to_le_bytes());
    b[16..20].copy_from_slice(&a.block.to_le_bytes());
    b[20..22].copy_from_slice(&a.product.to_le_bytes());
    b[24..48].copy_from_slice(&a.inquiry);
    b
}

pub fn read_attached(b: &[u8]) -> Option<Attached> {
    (b.len() >= 48 && b[0] == kind::ATTACHED).then(|| Attached {
        number: half(b, 4),
        sectors: word(b, 8),
        block: half(b, 16),
        read_only: b[1] & 1 != 0,
        removable: b[1] & 2 != 0,
        vendor: u16::from_le_bytes([b[2], b[3]]),
        product: u16::from_le_bytes([b[20], b[21]]),
        inquiry: b[24..48].try_into().unwrap(),
    })
}

/// DETACHED, EJECTED, ATTACH or EJECT, of stick `number`.
pub fn about(kind: u8, number: u32) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[0] = kind;
    b[4..8].copy_from_slice(&number.to_le_bytes());
    b
}

/// (kind, number) of DETACHED, EJECTED, ATTACH or EJECT.
pub fn read_about(b: &[u8]) -> Option<(u8, u32)> {
    (b.len() >= 8 && matches!(b[0], kind::DETACHED | kind::EJECTED | kind::ATTACH | kind::EJECT)).then(|| (b[0], half(b, 4)))
}

/// Where the file server finds its page of parameters, which the kernel writes and the server
/// may only read: the owner, the stick's number and the clock (`param`).
pub const PARAMS_AT: u64 = 0x0000_3c00_0000_0000;

/// The words of the parameters page (u64 each, at 8 * the index).
pub mod param {
    /// The stick's owner's uid and gid: the person in front when it came.
    pub const UID: usize = 0;
    pub const GID: usize = 1;
    /// The stick's number (ATTACH).
    pub const NUMBER: usize = 2;
    /// CLOCK_REALTIME, in nanoseconds since 1970, as of the kernel's last request: FAT keeps dates.
    pub const NOW_NS: usize = 3;
    /// 1 if the stick cannot be written.
    pub const READ_ONLY: usize = 4;
}

/// What the server's MEDIUM answer says, in the slot's data: the file system (1 FAT32, 2 exFAT;
/// since E2, 3 to 5 ext2, ext3 and ext4, and since E3, 6 NTFS, always read only), whether it is
/// mounted read-only, its label (UTF-8) and its serial number as blkid writes it ("ABCD-1234";
/// ext4's, its UUID; NTFS's, 16 hexadecimal digits).
pub const MEDIUM_FAT32: u8 = 1;
pub const MEDIUM_EXFAT: u8 = 2;
pub const MEDIUM_EXT2: u8 = 3;
pub const MEDIUM_EXT3: u8 = 4;
pub const MEDIUM_EXT4: u8 = 5;
pub const MEDIUM_NTFS: u8 = 6;

/// A MEDIUM kind's name, as blkid says it.
pub fn medium_name(kind: u8) -> &'static str {
    match kind {
        MEDIUM_FAT32 => "FAT32",
        MEDIUM_EXFAT => "exFAT",
        MEDIUM_EXT2 => "ext2",
        MEDIUM_EXT3 => "ext3",
        MEDIUM_EXT4 => "ext4",
        MEDIUM_NTFS => "NTFS",
        _ => "unknown",
    }
}

/// A MEDIUM kind, from its name.
pub fn medium_kind(name: &str) -> u8 {
    [MEDIUM_FAT32, MEDIUM_EXFAT, MEDIUM_EXT2, MEDIUM_EXT3, MEDIUM_EXT4, MEDIUM_NTFS]
        .into_iter()
        .find(|&k| medium_name(k) == name)
        .unwrap_or(0)
}

pub struct Medium {
    pub kind: u8,
    pub read_only: bool,
    pub label: [u8; 64],
    pub label_len: usize,
    /// "ABCD-1234", or a UUID's 36 characters.
    pub serial: [u8; 36],
    pub serial_len: usize,
}

pub const MEDIUM: usize = 112;

impl Medium {
    pub fn encode(&self, out: &mut [u8]) -> usize {
        out[..MEDIUM].fill(0);
        out[0] = self.kind;
        out[1] = self.read_only as u8;
        out[2] = self.label_len.min(64) as u8;
        out[3] = self.serial_len.min(36) as u8;
        out[8..72].copy_from_slice(&self.label);
        out[72..108].copy_from_slice(&self.serial);
        MEDIUM
    }

    pub fn decode(b: &[u8]) -> Medium {
        Medium {
            kind: b[0],
            read_only: b[1] != 0,
            label: b[8..72].try_into().unwrap(),
            label_len: (b[2] as usize).min(64),
            serial: b[72..108].try_into().unwrap(),
            serial_len: (b[3] as usize).min(36),
        }
    }
}
