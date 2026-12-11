//! helix-install (docs/ampliacion.md, I1): what it writes, with Hélix's own code and nothing from
//! outside. The program (main.rs) talks to Hélix; this library only makes bytes, so it builds and
//! is tested on the host too:
//! - `gpt`: the GUID Partition Table (kernel/gpt.rs, the same file the disk driver reads it with);
//! - `layout`: where each partition of an installed disk goes;
//! - `fat`: the boot partition, FAT32, from Microsoft's specification;
//! - `helixfs`: the data volume, helixfs version 3, as kernel/helixfs.py makes it;
//! - `pbkdf2`: the password's entry, PBKDF2 with HMAC-SHA256, as kernel/accounts.py makes it;
//! - `install`: all of it, in its order, onto a disk;
//! - `check`: an installed disk read back, with code of its own.

#[path = "../../gpt.rs"]
pub mod gpt;
#[path = "../../helix-user/src/sha256.rs"]
pub mod sha256;
/// N19: the two slots' state (kernel/slots-protocol.rs, the loader's, the kernel's and
/// helix-update's too).
#[path = "../../slots-protocol.rs"]
pub mod slots;

pub mod check;
pub mod fat;
pub mod helixfs;
pub mod install;
pub mod layout;
pub mod pbkdf2;
/// N19: an update's disk, and helix-update's checks and writing.
pub mod update;

/// What a failure says, for a person (and the program's `I1 error` line).
pub type Fail = String;

/// A small pseudo-random sequence (xorshift64*), for the GUIDs, the salt and the FAT's serial
/// number when no better source is given: on Hélix, main.rs reads /dev/urandom instead. Only the
/// tests and `--seed` use it.
pub struct Seeded(pub u64);

impl Seeded {
    pub fn fill(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(8) {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
}

/// A version 4 GUID (RFC 4122, 4.4) from 16 random bytes, as the disk keeps it: the version in the
/// high bits of the third field, the variant in the first byte of the fourth.
pub fn guid_v4(mut bytes: [u8; 16]) -> gpt::Guid {
    bytes[7] = (bytes[7] & 0x0f) | 0x40; // the third field is little endian: its high byte is 7
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes
}

/// `bytes` in lowercase hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// kernel/gpt.rs, which has no tests of its own (the driver includes it with `include!`).
#[cfg(test)]
mod gpt_tests {
    use crate::gpt::{self, Entry};

    /// CRC-32's check value (the CRC of the ASCII digits "123456789", as every catalogue of CRCs
    /// gives it for CRC-32/ISO-HDLC), and of nothing.
    #[test]
    fn crc32_check_value() {
        assert_eq!(gpt::crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(gpt::crc32(b""), 0);
        let mut state = gpt::crc32_update(0xFFFF_FFFF, b"1234");
        state = gpt::crc32_update(state, b"56789");
        assert_eq!(state ^ 0xFFFF_FFFF, 0xCBF4_3926);
    }

    /// The ESP's type as the specification prints it, C12A7328-F81F-11D2-BA4B-00A0C93EC93B, is these
    /// bytes on the disk (its first three fields little endian).
    #[test]
    fn guid_bytes() {
        assert_eq!(
            gpt::ESP,
            [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]
        );
        assert_ne!(gpt::HELIX_SYSTEM, gpt::HELIX_DATA);
        let v4 = crate::guid_v4([0xFF; 16]);
        assert_eq!(v4[7] >> 4, 4);
        assert_eq!(v4[8] >> 6, 2);
    }

    fn table(sectors: u64) -> (Vec<u8>, Vec<u8>, [Entry; 2]) {
        let parts = [
            Entry {
                kind: gpt::HELIX_SYSTEM,
                unique: [1; 16],
                first: 2048,
                last: 4095,
                attributes: 0,
                name: gpt::name("sistema"),
            },
            Entry {
                kind: gpt::HELIX_DATA,
                unique: [2; 16],
                first: 4096,
                last: sectors - 34,
                attributes: 0,
                name: gpt::name("datos"),
            },
        ];
        let mut primary = vec![0u8; 34 * 512];
        let mut backup = vec![0u8; 33 * 512];
        gpt::write_table(sectors, [9; 16], &parts, &mut primary, &mut backup);
        (primary, backup, parts)
    }

    #[test]
    fn table_round_trip() {
        let sectors = 100_000;
        let (primary, backup, parts) = table(sectors);
        assert!(gpt::is_protective_mbr(&primary[..512]));
        assert_eq!(u32::from_le_bytes(primary[446 + 12..446 + 16].try_into().unwrap()), sectors as u32 - 1);
        let (h, entries) = gpt::read_table(&primary, sectors).unwrap();
        assert_eq!((h.my_lba, h.alternate_lba, h.first_usable, h.last_usable), (1, sectors - 1, 34, sectors - 34));
        assert_eq!(gpt::read_entry(&entries[..128]), parts[0]);
        assert_eq!(gpt::read_entry(&entries[128..256]), parts[1]);
        let b = gpt::read_header(&backup[32 * 512..]).unwrap();
        assert_eq!((b.my_lba, b.alternate_lba, b.entries_lba), (sectors - 1, 1, sectors - 33));
        assert_eq!(&backup[..32 * 512], &primary[2 * 512..]);
        let found = gpt::probe(&primary, sectors);
        assert!(found.gpt && !found.empty && !found.helixfs);
        assert_eq!(found.system, Some((2048, 2048)));
        assert_eq!(found.data, Some((4096, sectors - 34 - 4096 + 1)));
    }

    #[test]
    fn broken_tables() {
        let sectors = 100_000;
        let (primary, _, _) = table(sectors);
        // A byte of the header: its CRC32 no longer matches.
        let mut bad = primary.clone();
        bad[512 + 40] ^= 1;
        assert!(gpt::read_table(&bad, sectors).is_none());
        // A byte of the entries: their CRC32 no longer matches.
        let mut bad = primary.clone();
        bad[2 * 512 + 100] ^= 1;
        assert!(gpt::read_table(&bad, sectors).is_none());
        assert!(!gpt::probe(&bad, sectors).gpt);
        // A disk smaller than the table says.
        assert!(gpt::read_table(&primary, sectors - 1000).is_none());
    }

    #[test]
    fn probe_of_other_disks() {
        let zeros = vec![0u8; 34 * 512];
        assert_eq!(gpt::probe(&zeros, 1 << 20), gpt::Found { empty: true, ..Default::default() });
        let mut helixfs = zeros.clone();
        helixfs[..8].copy_from_slice(b"HELIXFS\0");
        assert!(gpt::probe(&helixfs, 1 << 20).helixfs);
        let mut second = zeros.clone();
        second[4096..4104].copy_from_slice(b"HELIXFS\0");
        assert!(gpt::probe(&second, 1 << 20).helixfs);
        let mut mbr = zeros;
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
        let f = gpt::probe(&mbr, 1 << 20);
        assert!(!f.empty && !f.gpt && f.system.is_none());
    }
}

/// kernel/slots-protocol.rs (N19), which the loader and the kernel include with no tests of their
/// own: what the loader does with each state, from installing to going back by itself.
#[cfg(test)]
mod slots_tests {
    use crate::slots::{Kernel, NONE, STATE_BYTES, State, TRIES, crc32, last};

    fn installed() -> State {
        let k = |first| Kernel { first, sectors: 32 * 1024, bytes: 4_000_000 };
        State::installed(1, [k(4096), k(4096 + 32 * 1024)])
    }

    #[test]
    fn it_reads_back_what_it_wrote_and_nothing_else() {
        let s = installed();
        let b = s.encode();
        assert_eq!(b.len(), STATE_BYTES);
        assert_eq!(State::decode(&b), Some(s));
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926, "the same CRC-32 as GPT's");
        let mut changed = b;
        changed[20] ^= 1;
        assert_eq!(State::decode(&changed), None, "a changed byte: no state");
        assert_eq!(State::decode(&[0u8; STATE_BYTES]), None, "an empty sector: no state");
    }

    #[test]
    fn a_new_version_gets_three_tries_then_the_loader_goes_back() {
        let mut s = installed();
        assert_eq!(s.choose(), 0, "the installed one, without counting");
        assert_eq!(s.tries, 0);
        s.written(1, 3, 4_100_000);
        assert_eq!((s.boot, s.good, s.tries), (1, 0, TRIES));
        // Three boots of B, none of which comes up well.
        for left in (0..TRIES).rev() {
            assert_eq!(s.choose(), 1);
            assert_eq!(s.tries, left);
        }
        // The fourth: back to A, and said.
        assert_eq!(s.choose(), 0);
        assert_eq!((s.last, s.from, s.versions[1]), (last::ROLLED_BACK, 1, 3));
        // From then on, A without counting.
        assert_eq!(s.choose(), 0);
        assert_eq!(s.tries, 0);
    }

    #[test]
    fn a_version_that_comes_up_well_stays() {
        let mut s = installed();
        s.written(1, 2, 4_100_000);
        assert_eq!(s.choose(), 1);
        s.came_up_well(1);
        assert_eq!((s.boot, s.good, s.tries), (1, 1, 0));
        for _ in 0..5 {
            assert_eq!(s.choose(), 1, "no counting once it is the good one");
        }
        // The next update goes into A, and B stays the good one meanwhile.
        s.written(State::other(1), 3, 4_200_000);
        assert_eq!((s.boot, s.good), (0, 1));
    }

    #[test]
    fn with_no_good_slot_it_boots_what_it_has() {
        let mut s = installed();
        s.good = NONE;
        s.boot = 1;
        s.tries = 0;
        assert_eq!(s.choose(), 1);
        assert_eq!(s.last, last::NOTHING);
    }
    /// N20: with Secure Boot on, a kernel no key of db signed is not started: the loader goes to the
    /// good slot at once, without spending the tries, and says so.
    #[test]
    fn a_refused_kernel_goes_back_to_the_good_one() {
        let mut s = installed();
        s.written(1, 3, 4_100_000);
        assert_eq!(s.choose(), 1);
        assert!(s.refused());
        assert_eq!((s.boot, s.good, s.tries, s.last, s.from), (0, 0, 0, last::REFUSED, 1));
        assert_eq!(State::decode(&s.encode()), Some(s), "the state says it");
        assert_eq!(s.choose(), 0, "from then on, the good one");
        // The good one refused: nothing to go to.
        let mut good = installed();
        assert_eq!(good.choose(), 0);
        assert!(!good.refused());
        assert_eq!((good.boot, good.last), (0, last::NOTHING));
        let mut none = installed();
        none.good = NONE;
        assert!(!none.refused());
    }
}
