//! Hito N21 (docs/nucleo.md): what the rescue decides, with what it read. The program (main.rs,
//! `--rescue`) reads the devices the kernel gives the rescue; here, only bytes and choices, so that
//! it builds and is tested on the host:
//! - what each slot has (its version, tries, whether it came up well before, its kernel as the
//!   loader checked it, and its image against the seal its kernel carries), said for a person;
//! - which slot to write: one that does not match; if both do, or neither, the older version's;
//! - which keys to trust: those of a slot whose kernel is trusted and whose table is its seal's;
//! - whether an update disk can go in: as helix-update checks it (update.rs), and no older than
//!   the newest version on the disk.

use crate::Fail;
use crate::sealed::Verdict;
use crate::update::{self, Header, Keys};

/// Where the sealed disk has the person's public keys (main.rs reads them there too).
pub const UPDATE_KEY: &str = "/etc/helix/keys/update.pem";
pub const DB_CERT: &str = "/etc/helix/keys/db.crt";

/// A slot, as the rescue found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub letter: char,
    pub version: u64,
    pub tries: u8,
    /// The version that last came up well in it (0: none since it was written).
    pub well: u64,
    /// The loader's check of its kernel: None not checked (Secure Boot off), Some(signed by db).
    pub signed: Option<bool>,
    /// What its kernel carries: None no mark (no kernel, or one from before N21), Some(None) built
    /// without a seal.
    pub seal: Option<Option<[u8; 32]>>,
    /// Its image against that seal; None if it was not checked.
    pub verdict: Option<Verdict>,
}

impl Slot {
    /// Whether the slot's seal counts: its kernel signed, or Secure Boot off (nothing is signed).
    pub fn trusted(&self) -> bool {
        self.signed != Some(false)
    }

    /// Whether the slot is whole: a version, its kernel as the loader would start it, and its image
    /// matching its seal.
    pub fn whole(&self) -> bool {
        self.version > 0 && self.trusted() && matches!(self.verdict, Some(Verdict::Good { .. }))
    }

    /// What the rescue says of it, a line each.
    pub fn said(&self) -> Vec<String> {
        let l = self.letter;
        if self.version == 0 {
            return vec![format!("slot {l}: no version")];
        }
        let before =
            if self.well == self.version { ", which came up well before" } else { ", which never came up well" };
        let mut out = vec![format!("slot {l}: version {}{before}; {} tries left", self.version, self.tries)];
        out.push(match self.signed {
            None => format!("slot {l}: its kernel was not checked (Secure Boot off)"),
            Some(true) => format!("slot {l}: its kernel is signed by a key of the firmware's db"),
            Some(false) => {
                format!("slot {l}: its kernel is not signed by a key of the firmware's db: the loader refuses it")
            }
        });
        out.push(match (&self.seal, &self.verdict) {
            (None, _) => format!("slot {l}: its kernel carries no seal to check its image against"),
            (Some(None), _) => format!("slot {l}: its kernel was built without a seal: its image is not checked"),
            (_, None) => format!("slot {l}: its image was not checked"),
            (_, Some(Verdict::Good { inodes, bytes })) => {
                format!("slot {l}: its image matches its seal ({inodes} files and folders, {bytes} bytes)")
            }
            (_, Some(Verdict::NotTheSeal)) => {
                format!("slot {l}: its image does not match its seal: its inode table changed, or it is another system")
            }
            (_, Some(Verdict::Changed { path, .. })) => {
                format!("slot {l}: its image does not match its seal: {path} changed")
            }
            (_, Some(Verdict::NotAnImage(why))) => format!("slot {l}: its image is not a sealed system: {why}"),
        });
        out
    }
}

/// Which slot the rescue writes: one that is not whole; if both are, or neither, the one with the
/// older version (a slot with none first).
pub fn target(slots: &[Slot; 2]) -> usize {
    match (slots[0].whole(), slots[1].whole()) {
        (false, true) => 0,
        (true, false) => 1,
        _ => usize::from(slots[1].version < slots[0].version),
    }
}

/// An update disk, judged by its header (the first update::HEADER bytes): its version, if it can go
/// in as `keys` ask and is no older than `newest`; why not, otherwise. The rest (each piece's
/// SHA-256, the kernel's signature) helix-update checks before it writes, as always.
pub fn judge(head: &[u8], keys: &Keys, newest: u64) -> Result<u64, Fail> {
    let h = Header::decode(head)?;
    update::check_signature(&h, keys)?;
    if h.release < newest {
        return Err(format!("version {} is older than {newest}, the newest on this disk", h.release));
    }
    Ok(h.release)
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_sign::rsa::testing;

    fn slot(letter: char, version: u64, verdict: Option<Verdict>) -> Slot {
        Slot { letter, version, tries: 0, well: version, signed: Some(true), seal: Some(Some([1; 32])), verdict }
    }

    fn good() -> Option<Verdict> {
        Some(Verdict::Good { inodes: 4, bytes: 100 })
    }

    fn changed() -> Option<Verdict> {
        Some(Verdict::Changed { path: "/usr/bin/x".into(), inode: 9 })
    }

    #[test]
    fn it_writes_the_slot_that_is_not_whole_or_the_older() {
        assert_eq!(target(&[slot('A', 1, good()), slot('B', 2, changed())]), 1);
        assert_eq!(target(&[slot('A', 1, changed()), slot('B', 2, good())]), 0);
        assert_eq!(target(&[slot('A', 3, changed()), slot('B', 2, changed())]), 1, "both broken: the older");
        assert_eq!(target(&[slot('A', 1, good()), slot('B', 2, good())]), 0, "both whole: the older");
        let mut refused = slot('A', 3, good());
        refused.signed = Some(false);
        assert_eq!(target(&[refused, slot('B', 2, good())]), 0, "a kernel the loader refuses is not whole");
        assert_eq!(target(&[slot('A', 1, good()), slot('B', 0, None)]), 1, "an empty slot");
    }

    #[test]
    fn it_says_what_each_slot_has() {
        let said = slot('B', 2, changed()).said().join("\n");
        assert!(said.contains("version 2, which came up well before"), "{said}");
        assert!(said.contains("signed by a key of the firmware's db"), "{said}");
        assert!(said.contains("/usr/bin/x changed"), "{said}");
    }

    #[test]
    fn an_update_is_judged_by_its_header() {
        let h = Header::new(3, (100, [1; 32]), (8192, [2; 32]));
        let signed = h.clone().signed(testing::sign(&crate::sha256::hash(h.text().as_bytes())).to_vec()).encode();
        let keys = Keys { update: Some(testing::key()), boot: vec![] };
        assert_eq!(judge(&signed, &keys, 3), Ok(3), "the newest's own version goes in");
        assert!(judge(&signed, &keys, 4).unwrap_err().contains("older than 4"));
        assert!(judge(&h.encode(), &keys, 1).unwrap_err().contains("not signed"));
        assert_eq!(judge(&h.encode(), &Keys::default(), 1), Ok(3), "a system without keys: SHA-256s only");
        assert!(judge(&[0; 4096], &keys, 1).is_err());
    }
}
