//! Immune memory: behavioral signatures of already confirmed threats.
//!
//! A signature is the set of *novel* sequences (not in self) produced by a process
//! confirmed as a threat. If another process repeats enough of them it is recognized
//! at once, without waiting to accumulate evidence.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// Sequences kept per signature at most (the first ones of the attack).
pub const GRAMS_PER_SIGNATURE: usize = 64;

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Signature {
    pub name: String,
    /// Full-length n-grams, packed as in [`crate::profile`].
    pub grams: BTreeSet<u64>,
    /// Distinct matches needed to recognize it.
    pub min_matches: u32,
}

impl Signature {
    pub fn new(name: String, grams: impl IntoIterator<Item = u64>) -> Option<Self> {
        let grams: BTreeSet<u64> = grams.into_iter().take(GRAMS_PER_SIGNATURE).collect();
        if grams.is_empty() {
            return None;
        }
        // With few sequences, all of them; with many, four distinct ones are already
        // very unlikely by chance (none of them is in self).
        let min_matches = grams.len().min(4) as u32;
        Some(Self { name, grams, min_matches })
    }
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Memory {
    signatures: Vec<Signature>,
    /// Index n-gram -> signatures containing it. Rebuilt on load.
    #[cfg_attr(feature = "serde", serde(skip))]
    index: BTreeMap<u64, Vec<usize>>,
}

impl Memory {
    pub fn remember(&mut self, signature: Signature) {
        let id = self.signatures.len();
        for &g in &signature.grams {
            self.index.entry(g).or_default().push(id);
        }
        self.signatures.push(signature);
    }

    /// After deserializing: the index is not stored.
    pub fn reindex(&mut self) {
        let signatures = core::mem::take(&mut self.signatures);
        self.index.clear();
        for s in signatures {
            self.remember(s);
        }
    }

    pub fn signatures(&self) -> &[Signature] {
        &self.signatures
    }

    pub fn signature(&self, id: usize) -> &Signature {
        &self.signatures[id]
    }

    /// Signatures containing the sequence `gram`.
    pub fn containing(&self, gram: u64) -> &[usize] {
        self.index.get(&gram).map(Vec::as_slice).unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_survives_save_and_load() {
        let mut m = Memory::default();
        m.remember(Signature::new("reverse shell".into(), [10, 20, 30]).unwrap());
        m.remember(Signature::new("miner".into(), [30, 40]).unwrap());
        let json = serde_json::to_string(&m).unwrap();
        let mut loaded: Memory = serde_json::from_str(&json).unwrap();
        assert!(loaded.containing(30).is_empty(), "no index before reindexing");
        loaded.reindex();
        assert_eq!(loaded.containing(30), &[0, 1]);
        assert_eq!(loaded.containing(10), &[0]);
        assert_eq!(loaded.signature(1).min_matches, 2);
    }

    #[test]
    fn an_empty_signature_does_not_exist() {
        assert!(Signature::new("nothing".into(), []).is_none());
    }
}
