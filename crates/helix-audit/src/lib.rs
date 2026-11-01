//! Tamper-evident audit log (whitepaper: "Registro de auditoría inalterable").
//!
//! Every entry carries the SHA-256 of the previous one, so editing, deleting or
//! reordering an entry breaks the chain at that point. What a chain alone cannot
//! show is the *tail* being cut off; for that, [`verify`] returns the head hash,
//! which can be written down elsewhere (an anchor) and compared later.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::string::String;
use core::fmt::Write;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// `prev` of the first entry.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    /// Milliseconds since the Unix epoch.
    pub time_ms: u64,
    /// Short machine-readable kind, e.g. `escalation`, `policy`, `revert`.
    pub kind: String,
    /// Human-readable detail.
    pub detail: String,
    pub prev: String,
    pub hash: String,
}

fn digest(seq: u64, time_ms: u64, kind: &str, detail: &str, prev: &str) -> String {
    let mut h = Sha256::new();
    h.update(seq.to_le_bytes());
    h.update(time_ms.to_le_bytes());
    // Lengths first, so ("ab", "c") and ("a", "bc") never hash alike.
    for field in [kind, detail, prev] {
        h.update((field.len() as u64).to_le_bytes());
        h.update(field.as_bytes());
    }
    let mut out = String::with_capacity(64);
    for b in h.finalize() {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Appends to a chain.
#[derive(Clone, Debug)]
pub struct Chain {
    next_seq: u64,
    head: String,
}

impl Default for Chain {
    fn default() -> Self {
        Self { next_seq: 0, head: String::from(GENESIS) }
    }
}

impl Chain {
    /// Carries on after the last entry of an existing (already verified) log.
    pub fn after(last: &Entry) -> Self {
        Self { next_seq: last.seq + 1, head: last.hash.clone() }
    }

    pub fn append(&mut self, time_ms: u64, kind: &str, detail: &str) -> Entry {
        let hash = digest(self.next_seq, time_ms, kind, detail, &self.head);
        let e = Entry {
            seq: self.next_seq,
            time_ms,
            kind: String::from(kind),
            detail: String::from(detail),
            prev: core::mem::replace(&mut self.head, hash.clone()),
            hash,
        };
        self.next_seq += 1;
        e
    }

    pub fn head(&self) -> &str {
        &self.head
    }
}

/// Where and why a chain is broken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Break {
    /// Position in the log (0-based) of the first bad entry.
    pub at: usize,
    pub why: &'static str,
}

/// A sound chain: how many entries and the head hash (the anchor to keep).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sound {
    pub entries: usize,
    pub head: String,
}

pub fn verify<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Result<Sound, Break> {
    let mut expected_prev = String::from(GENESIS);
    let mut n = 0;
    for (at, e) in entries.into_iter().enumerate() {
        if e.seq != at as u64 {
            return Err(Break { at, why: "sequence number out of place (an entry was removed or moved)" });
        }
        if e.prev != expected_prev {
            return Err(Break { at, why: "link to the previous entry does not match" });
        }
        if digest(e.seq, e.time_ms, &e.kind, &e.detail, &e.prev) != e.hash {
            return Err(Break { at, why: "content does not match its hash (the entry was edited)" });
        }
        expected_prev = e.hash.clone();
        n += 1;
    }
    Ok(Sound { entries: n, head: expected_prev })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(n: usize) -> Vec<Entry> {
        let mut c = Chain::default();
        (0..n).map(|i| c.append(1_000 + i as u64, "escalation", &format!("pid {i} → watch"))).collect()
    }

    #[test]
    fn a_fresh_chain_verifies_and_reports_its_head() {
        let l = log(5);
        assert_eq!(verify(&l), Ok(Sound { entries: 5, head: l[4].hash.clone() }));
        assert_eq!(verify(&[]), Ok(Sound { entries: 0, head: GENESIS.into() }));
    }

    #[test]
    fn editing_an_entry_is_caught_there() {
        let mut l = log(5);
        l[2].detail = "pid 2 → normal".into();
        assert_eq!(verify(&l).unwrap_err().at, 2);
        assert!(verify(&l).unwrap_err().why.contains("edited"));
    }

    #[test]
    fn rehashing_an_edited_entry_is_caught_at_the_next_one() {
        let mut l = log(5);
        l[2].detail = "pid 2 → normal".into();
        l[2].hash = digest(l[2].seq, l[2].time_ms, &l[2].kind, &l[2].detail, &l[2].prev);
        let b = verify(&l).unwrap_err();
        assert_eq!((b.at, b.why), (3, "link to the previous entry does not match"));
    }

    #[test]
    fn lying_about_the_link_is_caught() {
        let mut l = log(5);
        l[3].prev = l[1].hash.clone();
        assert_eq!(verify(&l).unwrap_err().at, 3);
    }

    #[test]
    fn deleting_or_reordering_is_caught() {
        let mut l = log(5);
        l.remove(1);
        assert_eq!(verify(&l).unwrap_err().at, 1);
        let mut l = log(5);
        l.swap(1, 2);
        assert_eq!(verify(&l).unwrap_err().at, 1);
    }

    #[test]
    fn cutting_the_tail_only_shows_against_an_anchor() {
        let l = log(5);
        let anchor = verify(&l).unwrap().head;
        let cut = verify(&l[..3]).unwrap();
        assert_ne!(cut.head, anchor, "the chain verifies, but its head no longer matches the anchor");
    }

    #[test]
    fn resuming_continues_the_same_chain() {
        let mut l = log(3);
        let mut c = Chain::after(l.last().unwrap());
        l.push(c.append(9, "revert", "pid 1 by marcos"));
        assert!(verify(&l).is_ok());
    }

    #[test]
    fn field_boundaries_are_part_of_the_hash() {
        assert_ne!(digest(0, 0, "ab", "c", GENESIS), digest(0, 0, "a", "bc", GENESIS));
    }

    #[test]
    fn entries_round_trip_through_json() {
        let l = log(2);
        let text = serde_json::to_string(&l[1]).unwrap();
        let back: Entry = serde_json::from_str(&text).unwrap();
        assert_eq!(back, l[1]);
    }
}
