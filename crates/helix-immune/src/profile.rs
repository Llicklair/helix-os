//! Self: an n-gram language model over system calls.
//!
//! Forrest et al. (1996) defined a program's self as the set of its short syscall
//! sequences. This keeps the same sequences plus their counts, which gives every
//! syscall a *probability* given its context (Witten-Bell smoothing). Surprise,
//! `-log2 p`, measures in bits how far a process strays from its profile: a sequence
//! never seen is very surprising, a rare one somewhat less.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;

use serde::{Deserialize, Serialize};

use crate::syscalls::Abi;

/// Longest n-gram: six 10-bit syscalls fit in a `u64`.
pub const MAX_ORDER: usize = 6;
/// "Before the first syscall" marker, so the model learns how processes start.
pub const START: u16 = 1023;
/// Syscall numbers out of range are folded into this one.
pub const OUT_OF_RANGE: u16 = 1022;
/// Possible syscalls: 0..=OUT_OF_RANGE (START only ever appears in contexts).
const ALPHABET: u32 = OUT_OF_RANGE as u32 + 1;
const BITS: usize = 10;

pub(crate) fn normalize(nr: u16) -> u16 {
    nr.min(OUT_OF_RANGE)
}

/// Packs a sequence (length 1..=MAX_ORDER) into a `u64`, with its length in the top
/// bits so n-grams of different lengths never collide.
pub(crate) fn pack(seq: &[u16]) -> u64 {
    debug_assert!(!seq.is_empty() && seq.len() <= MAX_ORDER);
    let mut k = (seq.len() as u64) << 60;
    for (i, &s) in seq.iter().enumerate() {
        k |= u64::from(s & 0x3ff) << (BITS * i);
    }
    k
}

/// Key of the full-length n-gram `ctx + nr`.
pub(crate) fn full_key(ctx: &[u16], nr: u16) -> u64 {
    let mut g = [0u16; MAX_ORDER];
    g[..ctx.len()].copy_from_slice(ctx);
    g[ctx.len()] = normalize(nr);
    pack(&g[..=ctx.len()])
}

/// A process's last `order - 1` syscalls: the context of the next one.
#[derive(Clone, Debug)]
pub struct History {
    last: [u16; MAX_ORDER - 1],
    len: usize,
}

impl History {
    pub fn new(order: usize) -> Self {
        Self { last: [START; MAX_ORDER - 1], len: order - 1 }
    }

    /// The context, oldest first.
    pub fn context(&self) -> &[u16] {
        &self.last[..self.len]
    }

    pub fn push(&mut self, nr: u16) {
        if self.len > 0 {
            self.last.copy_within(1..self.len, 0);
            self.last[self.len - 1] = nr;
        }
    }
}

/// N-gram model of one program (or of all of them together).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Model {
    order: usize,
    /// Syscalls seen in total (unigram count).
    total: u64,
    /// Distinct syscalls seen.
    vocabulary: u32,
    /// Traces (processes) learned.
    traces: u64,
    /// Count of every n-gram of length 1..=order.
    grams: BTreeMap<u64, u32>,
    /// For every context of length 1..order: (times seen, distinct continuations).
    contexts: BTreeMap<u64, (u32, u32)>,
}

impl Model {
    pub fn new(order: usize) -> Self {
        assert!((1..=MAX_ORDER).contains(&order), "order outside 1..={MAX_ORDER}");
        Self { order, total: 0, vocabulary: 0, traces: 0, grams: BTreeMap::new(), contexts: BTreeMap::new() }
    }

    pub fn order(&self) -> usize {
        self.order
    }

    /// Syscalls learned: how much experience backs the model.
    pub fn syscalls(&self) -> u64 {
        self.total
    }

    pub fn traces(&self) -> u64 {
        self.traces
    }

    /// Distinct full-length n-grams: Forrest's "self".
    pub fn own_sequences(&self) -> usize {
        let len = self.order as u64;
        self.grams.keys().filter(|&&k| k >> 60 == len).count()
    }

    /// Learns a whole trace (one process, start to end).
    pub fn learn(&mut self, trace: &[u16]) {
        let mut h = History::new(self.order);
        for &nr in trace {
            let nr = normalize(nr);
            self.count(h.context(), nr);
            h.push(nr);
        }
        self.traces += 1;
    }

    fn count(&mut self, ctx: &[u16], nr: u16) {
        let uni = self.grams.entry(pack(&[nr])).or_insert(0);
        if *uni == 0 {
            self.vocabulary += 1;
        }
        *uni += 1;
        self.total += 1;
        let mut g = [0u16; MAX_ORDER];
        for k in 1..self.order {
            let h = &ctx[ctx.len() - k..];
            g[..k].copy_from_slice(h);
            g[k] = nr;
            let n = self.grams.entry(pack(&g[..=k])).or_insert(0);
            let new = *n == 0;
            *n += 1;
            let c = self.contexts.entry(pack(h)).or_insert((0, 0));
            c.0 += 1;
            if new {
                c.1 += 1;
            }
        }
    }

    /// Probability of `nr` after `ctx` (Witten-Bell interpolation from unigram up to
    /// the full order). Never zero: the unseen is improbable, not impossible.
    pub fn probability(&self, ctx: &[u16], nr: u16) -> f64 {
        let nr = normalize(nr);
        // Base: add-one unigram, with the unseen mass shared among every syscall
        // that was never seen, so the distribution sums to 1.
        let c1 = self.grams.get(&pack(&[nr])).copied().unwrap_or(0);
        let denom = self.total as f64 + f64::from(self.vocabulary) + 1.0;
        let mut p =
            if c1 > 0 { (f64::from(c1) + 1.0) / denom } else { 1.0 / (denom * f64::from(ALPHABET - self.vocabulary)) };
        let mut g = [0u16; MAX_ORDER];
        for k in 1..self.order {
            let h = &ctx[ctx.len() - k..];
            // If a short context was never seen, the longer ones ending in it weren't either.
            let Some(&(seen, distinct)) = self.contexts.get(&pack(h)) else {
                break;
            };
            g[..k].copy_from_slice(h);
            g[k] = nr;
            let c = self.grams.get(&pack(&g[..=k])).copied().unwrap_or(0);
            let (seen, distinct) = (f64::from(seen), f64::from(distinct));
            p = (f64::from(c) + distinct * p) / (seen + distinct);
        }
        p
    }

    /// Surprise in bits: `-log2 p`.
    pub fn surprise(&self, ctx: &[u16], nr: u16) -> f64 {
        -libm::log2(self.probability(ctx, nr))
    }

    /// Was the full sequence `ctx + nr` ever seen? (Forrest's test)
    pub fn knows(&self, ctx: &[u16], nr: u16) -> bool {
        self.grams.contains_key(&full_key(ctx, nr))
    }
}

/// A machine's self: one model per program, a general fallback model for programs
/// without enough experience, and the lineages (who launches whom) seen so far.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub abi: Abi,
    order: usize,
    general: Model,
    programs: BTreeMap<String, Model>,
    lineages: BTreeSet<(String, String)>,
    /// Syscalls learned from which a program is judged by its own model.
    pub min_experience: u64,
}

impl Profile {
    pub fn new(abi: Abi, order: usize) -> Self {
        Self {
            abi,
            order,
            general: Model::new(order),
            programs: BTreeMap::new(),
            lineages: BTreeSet::new(),
            min_experience: 2_000,
        }
    }

    pub fn order(&self) -> usize {
        self.order
    }

    pub fn learn(&mut self, program: &str, trace: &[u16]) {
        self.general.learn(trace);
        self.programs.entry(String::from(program)).or_insert_with(|| Model::new(self.order)).learn(trace);
    }

    pub fn learn_lineage(&mut self, parent: &str, child: &str) {
        self.lineages.insert((String::from(parent), String::from(child)));
    }

    pub fn knows_lineage(&self, parent: &str, child: &str) -> bool {
        self.lineages.iter().any(|(p, c)| p == parent && c == child)
    }

    /// Does `program` have its own model with enough experience?
    pub fn knows_program(&self, program: &str) -> bool {
        self.programs.get(program).is_some_and(|m| m.syscalls() >= self.min_experience)
    }

    /// The model `program` is judged by: its own if experienced enough, else the
    /// general one. The flag says which.
    pub fn model_for(&self, program: &str) -> (&Model, bool) {
        match self.programs.get(program) {
            Some(m) if m.syscalls() >= self.min_experience => (m, true),
            _ => (&self.general, false),
        }
    }

    pub fn general(&self) -> &Model {
        &self.general
    }

    pub fn programs(&self) -> impl Iterator<Item = (&str, &Model)> {
        self.programs.iter().map(|(p, m)| (p.as_str(), m))
    }

    pub fn lineages(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lineages.iter().map(|(p, c)| (p.as_str(), c.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_tells_lengths_and_order_apart() {
        assert_ne!(pack(&[0]), pack(&[0, 0]));
        assert_ne!(pack(&[1, 2]), pack(&[2, 1]));
        assert_ne!(pack(&[START, 5]), pack(&[5]));
    }

    #[test]
    fn history_slides_and_starts_at_start() {
        let mut h = History::new(4);
        assert_eq!(h.context(), &[START, START, START]);
        h.push(7);
        h.push(8);
        assert_eq!(h.context(), &[START, 7, 8]);
        h.push(9);
        h.push(10);
        assert_eq!(h.context(), &[8, 9, 10]);
    }

    #[test]
    fn order_one_history_has_no_context() {
        let mut h = History::new(1);
        h.push(3);
        assert!(h.context().is_empty());
    }

    #[test]
    fn probability_is_a_distribution_in_every_context() {
        let mut m = Model::new(3);
        m.learn(&[1, 2, 3, 1, 2, 3, 1, 2, 4]);
        // A seen context, a half-seen one and an unseen one.
        for ctx in [[1, 2], [7, 2], [7, 8], [START, START]] {
            let sum: f64 = (0..=OUT_OF_RANGE).map(|nr| m.probability(&ctx, nr)).sum();
            assert!((sum - 1.0).abs() < 1e-9, "context {ctx:?}: sum {sum}");
        }
    }

    #[test]
    fn the_repeated_surprises_little_and_the_unseen_a_lot() {
        let mut m = Model::new(4);
        for _ in 0..50 {
            m.learn(&[3, 4, 5, 6, 3, 4, 5, 6]);
        }
        let mut h = History::new(4);
        for nr in [3, 4, 5] {
            h.push(nr);
        }
        let own = m.surprise(h.context(), 6);
        let foreign = m.surprise(h.context(), 59);
        assert!(own < 0.5, "own {own}");
        assert!(foreign > 8.0, "foreign {foreign}");
        assert!(m.knows(h.context(), 6));
        assert!(!m.knows(h.context(), 59));
    }

    #[test]
    fn own_sequences_counts_full_length_grams_only() {
        let mut m = Model::new(3);
        m.learn(&[1, 2, 3]);
        // START START 1, START 1 2, 1 2 3
        assert_eq!(m.own_sequences(), 3);
    }

    #[test]
    fn a_program_gets_its_own_model_only_with_experience() {
        let mut p = Profile::new(Abi::X86_64, 3);
        p.min_experience = 10;
        p.learn("nginx", &[1, 2, 3]);
        assert!(!p.knows_program("nginx"));
        assert!(!p.model_for("nginx").1);
        p.learn("nginx", &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(p.knows_program("nginx"));
        assert!(p.model_for("nginx").1);
        assert!(!p.model_for("sh").1);
    }

    #[test]
    fn lineages_are_directed() {
        let mut p = Profile::new(Abi::X86_64, 3);
        p.learn_lineage("python3", "sh");
        assert!(p.knows_lineage("python3", "sh"));
        assert!(!p.knows_lineage("sh", "python3"));
    }
}
