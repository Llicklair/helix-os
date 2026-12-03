//! Self: an n-gram language model over system calls.
//!
//! Forrest et al. (1996) defined a program's self as the set of its short syscall
//! sequences. This keeps the same sequences plus their counts, which gives every
//! syscall a *probability* given its context (Witten-Bell smoothing). Surprise,
//! `-log2 p`, measures in bits how far a process strays from its profile: a sequence
//! never seen is very surprising, a rare one somewhat less.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::OnceCell;

#[cfg(feature = "serde")]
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
/// `probability_fixed` is p · 2^PROBABILITY_BITS.
const PROBABILITY_BITS: u32 = 120;

/// floor(a · b / n), exactly, for b <= n < 2^64 and a <= 2^120: a = q·n + r, so
/// a·b/n = q·b + r·b/n, where q·b <= a and r·b < 2^128.
fn mul_div(a: u128, b: u128, n: u128) -> u128 {
    debug_assert!(b <= n && n < 1 << 64 && a <= 1 << PROBABILITY_BITS);
    (a / n) * b + (a % n) * b / n
}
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

/// The key of a packed sequence of length `len` followed by `nr`: the same as packing
/// the joined sequence, without building it (scoring does this for every n-gram).
fn then(key: u64, len: usize, nr: u16) -> u64 {
    ((len as u64 + 1) << 60) | (key & ((1 << 60) - 1)) | (u64::from(nr & 0x3ff) << (BITS * len))
}

/// Key of the full-length n-gram `ctx + nr`.
pub(crate) fn full_key(ctx: &[u16], nr: u16) -> u64 {
    let body = ctx.iter().enumerate().fold(0, |k, (i, &s)| k | (u64::from(s & 0x3ff) << (BITS * i)));
    then(body, ctx.len(), normalize(nr))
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

/// What scoring needs to know about one packed sequence: its count as an n-gram and,
/// as a context, how often it was seen and how many distinct syscalls followed it.
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    gram: u32,
    seen: u32,
    distinct: u32,
}

/// A read-only hash table over a model's counts, built the first time the model scores
/// after learning. Scoring a syscall takes about a dozen lookups, and each one in a
/// `BTreeMap` walks several nodes; here it is one probe or a few. Same numbers, found
/// faster: the `BTreeMap`s stay what is learned and saved.
#[derive(Clone, Debug, Default)]
struct Index {
    /// Open addressing with linear probing; 0 marks an empty slot (a packed sequence is
    /// never 0, since its length is in the top bits).
    keys: Vec<u64>,
    counts: Vec<Counts>,
    mask: usize,
}

impl Index {
    fn build(grams: &BTreeMap<u64, u32>, contexts: &BTreeMap<u64, (u32, u32)>) -> Self {
        let size = ((grams.len() + contexts.len()) * 2).next_power_of_two().max(16);
        let mut ix = Self { keys: vec![0; size], counts: vec![Counts::default(); size], mask: size - 1 };
        for (&k, &n) in grams {
            ix.slot(k).gram = n;
        }
        for (&k, &(seen, distinct)) in contexts {
            let c = ix.slot(k);
            (c.seen, c.distinct) = (seen, distinct);
        }
        ix
    }

    fn home(&self, key: u64) -> usize {
        // Fibonacci hashing: the packed syscalls sit in the low bits, so mix them up.
        (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize & self.mask
    }

    fn slot(&mut self, key: u64) -> &mut Counts {
        let mut i = self.home(key);
        while self.keys[i] != 0 && self.keys[i] != key {
            i = (i + 1) & self.mask;
        }
        self.keys[i] = key;
        &mut self.counts[i]
    }

    fn get(&self, key: u64) -> Counts {
        let mut i = self.home(key);
        loop {
            match self.keys[i] {
                0 => return Counts::default(),
                k if k == key => return self.counts[i],
                _ => i = (i + 1) & self.mask,
            }
        }
    }
}

/// N-gram model of one program (or of all of them together).
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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
    /// The counts above, for scoring; rebuilt after any learning.
    #[cfg_attr(feature = "serde", serde(skip))]
    index: OnceCell<Index>,
}

impl Model {
    pub fn new(order: usize) -> Self {
        assert!((1..=MAX_ORDER).contains(&order), "order outside 1..={MAX_ORDER}");
        Self {
            order,
            total: 0,
            vocabulary: 0,
            traces: 0,
            grams: BTreeMap::new(),
            contexts: BTreeMap::new(),
            index: OnceCell::new(),
        }
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| Index::build(&self.grams, &self.contexts))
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
        self.index.take();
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
        let ix = self.index();
        let nr = normalize(nr);
        // Base: add-one unigram, with the unseen mass shared among every syscall
        // that was never seen, so the distribution sums to 1.
        let c1 = ix.get(pack(&[nr])).gram;
        let denom = self.total as f64 + f64::from(self.vocabulary) + 1.0;
        let mut p =
            if c1 > 0 { (f64::from(c1) + 1.0) / denom } else { 1.0 / (denom * f64::from(ALPHABET - self.vocabulary)) };
        for k in 1..self.order {
            let h = pack(&ctx[ctx.len() - k..]);
            // If a short context was never seen, the longer ones ending in it weren't either.
            let Counts { seen, distinct, .. } = ix.get(h);
            if seen == 0 {
                break;
            }
            let c = ix.get(then(h, k, nr)).gram;
            let (seen, distinct) = (f64::from(seen), f64::from(distinct));
            p = (f64::from(c) + distinct * p) / (seen + distinct);
        }
        p
    }

    /// Surprise in bits: `-log2 p`.
    pub fn surprise(&self, ctx: &[u16], nr: u16) -> f64 {
        -crate::math::log2(self.probability(ctx, nr))
    }

    /// `probability` in integers: p · 2^120. The same Witten-Bell steps, each product and
    /// division exact to the last bit (`mul_div`), so that no floating point is needed (the
    /// Hélix kernel has none). 120 bits keep the smallest probabilities a high-order model
    /// gives (well under 2^-62) with bits to spare.
    pub fn probability_fixed(&self, ctx: &[u16], nr: u16) -> u128 {
        const ONE: u128 = 1 << PROBABILITY_BITS;
        let ix = self.index();
        let nr = normalize(nr);
        let c1 = ix.get(pack(&[nr])).gram;
        let denom = self.total as u128 + u128::from(self.vocabulary) + 1;
        let mut p = if c1 > 0 {
            mul_div(ONE, u128::from(c1) + 1, denom)
        } else {
            ONE / (denom * u128::from(ALPHABET - self.vocabulary))
        };
        for k in 1..self.order {
            let h = pack(&ctx[ctx.len() - k..]);
            let Counts { seen, distinct, .. } = ix.get(h);
            if seen == 0 {
                break;
            }
            let c = ix.get(then(h, k, nr)).gram;
            let n = u128::from(seen) + u128::from(distinct);
            p = mul_div(ONE, u128::from(c), n) + mul_div(p, u128::from(distinct), n);
        }
        p.max(1)
    }

    /// `surprise` in integers: bits · 2^16 (`fixed`).
    pub fn surprise_fixed(&self, ctx: &[u16], nr: u16) -> u32 {
        (PROBABILITY_BITS << 16) - crate::math::log2_q16(self.probability_fixed(ctx, nr))
    }

    /// Was the full sequence `ctx + nr` ever seen? (Forrest's test)
    pub fn knows(&self, ctx: &[u16], nr: u16) -> bool {
        self.index().get(full_key(ctx, nr)).gram > 0
    }
}

/// A machine's self: one model per program, a general fallback model for programs
/// without enough experience, and the lineages (who launches whom) seen so far.
impl Model {
    /// The model as bytes (codec.rs): its counts, the index left out (it is rebuilt).
    pub(crate) fn encode(&self, w: &mut crate::codec::Writer) {
        w.u8(self.order as u8);
        w.u64(self.total);
        w.u32(self.vocabulary);
        w.u64(self.traces);
        w.u32(self.grams.len() as u32);
        for (&k, &n) in &self.grams {
            w.u64(k);
            w.u32(n);
        }
        w.u32(self.contexts.len() as u32);
        for (&k, &(seen, distinct)) in &self.contexts {
            w.u64(k);
            w.u32(seen);
            w.u32(distinct);
        }
    }

    /// A model that `encode` wrote, of the profile's `order`. The keys come in strictly rising
    /// order, as a map writes them: one way to write each model, and no key twice.
    pub(crate) fn decode(r: &mut crate::codec::Reader, order: usize) -> Result<Model, crate::codec::Error> {
        use crate::codec::Error::Invalid;
        if r.u8()? as usize != order {
            return Err(Invalid);
        }
        let mut m = Model::new(order);
        m.total = r.u64()?;
        m.vocabulary = r.u32()?;
        m.traces = r.u64()?;
        let mut last = None;
        for _ in 0..r.count(12)? {
            let (k, n) = (r.u64()?, r.u32()?);
            if last.is_some_and(|l| l >= k) {
                return Err(Invalid);
            }
            last = Some(k);
            m.grams.insert(k, n);
        }
        let mut last = None;
        for _ in 0..r.count(16)? {
            let (k, seen, distinct) = (r.u64()?, r.u32()?, r.u32()?);
            if last.is_some_and(|l| l >= k) {
                return Err(Invalid);
            }
            last = Some(k);
            m.contexts.insert(k, (seen, distinct));
        }
        Ok(m)
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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

    pub(crate) fn general_mut(&mut self) -> &mut Model {
        &mut self.general
    }

    /// A program's model as read back (codec.rs), in place of any it had.
    pub(crate) fn insert_model(&mut self, program: String, model: Model) {
        self.programs.insert(program, model);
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
    fn extending_a_key_is_packing_the_joined_sequence() {
        let seq = [START, 3, 1021, 0, 59];
        for len in 1..=seq.len() {
            for nr in [0, 7, 1022] {
                let mut joined = seq[..len].to_vec();
                joined.push(nr);
                assert_eq!(then(pack(&seq[..len]), len, nr), pack(&joined));
                assert_eq!(full_key(&seq[..len], nr), pack(&joined));
            }
        }
        assert_eq!(full_key(&[], 5), pack(&[5]), "order 1: no context");
    }

    #[test]
    fn the_index_finds_the_same_counts_as_the_maps() {
        let mut m = Model::new(4);
        m.learn(&[1, 2, 3, 1, 2, 4, 1, 2, 3]);
        m.learn(&[5, 1, 2]);
        let ix = m.index();
        for (&k, &n) in &m.grams {
            assert_eq!(ix.get(k).gram, n);
        }
        for (&k, &(seen, distinct)) in &m.contexts {
            assert_eq!((ix.get(k).seen, ix.get(k).distinct), (seen, distinct));
        }
        assert_eq!(ix.get(pack(&[9, 9])).gram, 0, "an unseen key counts 0");
        let before = m.probability(&[START, 1, 2], 3);
        m.learn(&[1, 2, 3]);
        assert!(m.probability(&[START, 1, 2], 3) > before, "learning rebuilds the index");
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

/// Mejora 5, C2: the integer surprise (the Hélix kernel's) against `f64`'s.
#[cfg(test)]
mod fixed_tests {
    use super::*;

    /// A small, fixed sequence of pseudo-random numbers (xorshift).
    struct Random(u64);
    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn the_integer_surprise_agrees_with_f64() {
        let mut rng = Random(0x4845_4c49_5846_4958);
        let mut worst: f64 = 0.0;
        for order in 1..=MAX_ORDER {
            for model in 0..4 {
                // Traces over a few syscalls (rich contexts) and a wide alphabet (rare ones),
                // short and long, so that some probabilities are tiny.
                let mut m = Model::new(order);
                let alphabet = [8, 40, 400, 1100][model];
                for _ in 0..[5, 50, 300, 30][model] {
                    let len = 1 + (rng.next() % 2000) as usize;
                    let trace: Vec<u16> = (0..len).map(|_| (rng.next() % alphabet) as u16).collect();
                    m.learn(&trace);
                }
                for _ in 0..20_000 {
                    let ctx: Vec<u16> = (0..order - 1)
                        .map(|_| if rng.next() % 9 == 0 { START } else { (rng.next() % alphabet) as u16 })
                        .collect();
                    let nr = (rng.next() % 1200) as u16;
                    let exact = m.surprise(&ctx, nr);
                    let fixed = f64::from(m.surprise_fixed(&ctx, nr)) / 65536.0;
                    worst = worst.max((exact - fixed).abs());
                }
            }
        }
        println!("integer surprise against f64: worst difference {worst:e} bits");
        assert!(worst <= 1.0 / 4096.0, "worst difference {worst:e} bits");
    }
}
