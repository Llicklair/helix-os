// Hito N19 (docs/nucleo.md): the two slots of an installed disk, as the loader (helix-boot), the
// kernel, the installer and helix-update keep them. All four include this one file.
//
// The state is sector STATE_SECTOR of the boot partition: FAT32 keeps 32 sectors for itself and
// uses 0, 1, 6 and 7 of them (helix-install/src/fat.rs), so the loader reads and writes it through
// the firmware's block interface, and the kernel through the disk's driver, without the FAT.
// Each slot's kernel is a file of the boot partition (\HELIX\A\KERNEL, \HELIX\B\KERNEL) made whole
// at installing, in one run of sectors the state names: a new kernel is written in place.
//
// Hito N21: every boot counts. Each slot has its own tries; the loader spends one on every boot of
// it, and the kernel gives the slot its TRIES again once it comes up well. A slot with none left
// gives way to the other; with neither, the loader starts the rescue. This is the state's second
// format: the loader on the disk reads only its own (the loader is never updated: a disk installed
// before N21 is installed again).

/// The sector of the boot partition that holds the state.
pub const STATE_SECTOR: u64 = 2;
pub const STATE_BYTES: usize = 512;
pub const MAGIC: [u8; 8] = *b"HXSLOTS2";
/// The tries a slot has: after helix-update writes it, and each time it comes up well.
pub const TRIES: u8 = 3;
/// No slot.
pub const NONE: u8 = 0xff;
/// The room each slot's kernel file has, in 512-byte sectors (16 MiB).
pub const KERNEL_SECTORS: u64 = 32 * 1024;

/// What the loader did last, besides booting the slot it was told to.
pub mod last {
    pub const NOTHING: u8 = 0;
    /// The slot it was told to boot had no try left: it went to the other one.
    pub const ROLLED_BACK: u8 = 1;
    /// Hito N20: with Secure Boot on, the kernel of the slot it was told to boot was not signed by
    /// a key of the firmware's db: it went to the other one.
    pub const REFUSED: u8 = 2;
    /// Hito N21: neither slot had a try left, or a kernel it could start: it started the rescue.
    pub const RESCUE: u8 = 3;
}

/// A slot's kernel, in the boot partition: its first sector, its room, and its length in bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Kernel {
    pub first: u64,
    pub sectors: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct State {
    /// The slot the loader boots next: 0 is A, 1 is B.
    pub boot: u8,
    /// The slot that last came up well (NONE: none yet).
    pub good: u8,
    /// Each slot's tries left (N21): one spent on each boot of it, TRIES again when it comes up well.
    pub tries: [u8; 2],
    /// What the loader did last (`last`), and from which slot.
    pub last: u8,
    pub from: u8,
    /// The version each slot has (0: none).
    pub versions: [u64; 2],
    pub kernels: [Kernel; 2],
    /// N21: the version that last came up well in each slot (0: none since it was written). A slot
    /// that runs out of tries with it is one that no longer boots well, not one that never did.
    pub well: [u64; 2],
    /// N21: the slot the rescue wrote last (NONE: none since), for the version there to say so.
    pub rescued: u8,
}

impl State {
    /// A disk just installed with version `version` in slot A: A is the good one, with its tries.
    pub fn installed(version: u64, kernels: [Kernel; 2]) -> State {
        State {
            boot: 0,
            good: 0,
            tries: [TRIES, 0],
            last: last::NOTHING,
            from: NONE,
            versions: [version, 0],
            kernels,
            well: [version, 0],
            rescued: NONE,
        }
    }

    pub fn encode(&self) -> [u8; STATE_BYTES] {
        let mut b = [0u8; STATE_BYTES];
        b[..8].copy_from_slice(&MAGIC);
        b[8] = self.boot;
        b[9] = self.good;
        b[10] = self.last;
        b[11] = self.from;
        b[12] = self.rescued;
        b[13] = self.tries[0];
        b[14] = self.tries[1];
        for i in 0..2 {
            put(&mut b, 16 + i * 8, self.versions[i]);
            let k = &self.kernels[i];
            put(&mut b, 32 + i * 24, k.first);
            put(&mut b, 40 + i * 24, k.sectors);
            put(&mut b, 48 + i * 24, k.bytes);
            put(&mut b, 80 + i * 8, self.well[i]);
        }
        let crc = crc32(&b[..STATE_BYTES - 4]);
        b[STATE_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
        b
    }

    /// The state in `b`, if it is one (its mark and its CRC-32 right, its slots 0 or 1).
    pub fn decode(b: &[u8]) -> Option<State> {
        if b.len() < STATE_BYTES || b[..8] != MAGIC {
            return None;
        }
        let crc = u32::from_le_bytes([b[508], b[509], b[510], b[511]]);
        if crc != crc32(&b[..STATE_BYTES - 4]) {
            return None;
        }
        let slot = |v: u8| v <= 1 || v == NONE;
        if b[8] > 1 || !slot(b[9]) || !slot(b[11]) || !slot(b[12]) || b[13] > TRIES || b[14] > TRIES {
            return None;
        }
        let kernel = |i: usize| Kernel {
            first: word(b, 32 + i * 24),
            sectors: word(b, 40 + i * 24),
            bytes: word(b, 48 + i * 24),
        };
        Some(State {
            boot: b[8],
            good: b[9],
            tries: [b[13], b[14]],
            last: b[10],
            from: b[11],
            versions: [word(b, 16), word(b, 24)],
            kernels: [kernel(0), kernel(1)],
            well: [word(b, 80), word(b, 88)],
            rescued: b[12],
        })
    }

    /// What the loader does before it boots: the slot to boot, a try of it spent. A slot with none
    /// left (or no version) gives way to the other, and `last` says so; with neither, None: the
    /// loader starts the rescue, and `last` says that.
    pub fn choose(&mut self) -> Option<u8> {
        let first = self.boot;
        for slot in [first, State::other(first)] {
            let i = slot as usize;
            if self.tries[i] > 0 && self.versions[i] > 0 && self.kernels[i].bytes > 0 {
                self.tries[i] -= 1;
                if slot != first {
                    self.last = last::ROLLED_BACK;
                    self.from = first;
                    self.boot = slot;
                }
                return Some(slot);
            }
        }
        self.last = last::RESCUE;
        self.from = first;
        None
    }

    /// Hito N20: the loader, with Secure Boot on, refused the kernel of the slot `choose` gave (not
    /// signed by a key of the firmware's db): that slot has no try left, and the loader goes to the
    /// other one as `choose` would (N21: or to the rescue, None). `last` says it was refused.
    pub fn refused(&mut self) -> Option<u8> {
        let slot = self.boot;
        self.tries[slot as usize] = 0;
        let next = self.choose();
        if next.is_some() {
            self.last = last::REFUSED;
        }
        self.from = slot;
        next
    }

    /// The kernel, once the system came up well on `slot`: it is the good one, and the one booted,
    /// with its tries again (N21).
    pub fn came_up_well(&mut self, slot: u8) {
        let i = slot as usize;
        self.good = slot;
        self.boot = slot;
        self.tries[i] = TRIES;
        self.well[i] = self.versions[i];
        if self.rescued == slot {
            self.rescued = NONE;
        }
    }

    /// helix-update (or the rescue): version `version`, whose kernel is `bytes` long, written into
    /// `slot`; the next boot is of it, with TRIES tries. The good slot stays as it was.
    pub fn written(&mut self, slot: u8, version: u64, bytes: u64) {
        let i = slot as usize;
        self.versions[i] = version;
        self.kernels[i].bytes = bytes;
        self.tries[i] = TRIES;
        self.well[i] = 0;
        self.boot = slot;
        self.last = last::NOTHING;
        self.from = NONE;
        if self.rescued == slot {
            self.rescued = NONE;
        }
    }

    /// N21: what the loader did last, said for a person.
    pub fn last_said(&self) -> Option<(u8, &'static str)> {
        let from = self.from;
        if from > 1 {
            return None;
        }
        let i = from as usize;
        let said = match self.last {
            last::ROLLED_BACK if self.well[i] != 0 && self.well[i] == self.versions[i] => {
                "came up well before, and no longer does: it used up its tries"
            }
            last::ROLLED_BACK => "did not come up well: it used up its tries",
            last::REFUSED => "has a kernel no key of the firmware's db signed",
            last::RESCUE => "had no try left, nor had the other slot: the rescue started",
            _ => return None,
        };
        Some((from, said))
    }

    /// The other slot.
    pub fn other(slot: u8) -> u8 {
        1 - (slot & 1)
    }
}

/// A slot's letter.
pub fn letter(slot: u8) -> char {
    match slot {
        0 => 'A',
        1 => 'B',
        _ => '-',
    }
}

/// CRC-32 (IEEE 802.3, as GPT's), bit by bit: no table, for the loader as for the rest.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn put(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

fn word(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3], b[at + 4], b[at + 5], b[at + 6], b[at + 7]])
}
